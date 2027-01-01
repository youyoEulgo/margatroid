use crate::{handler, types::*};
use sekaio::World;

/// Returns the project root or an HTTP error for a missing or deleting Workspace.
#[sekaio::system(on(WorkspaceRootRequest))]
pub fn workspace_root_system(world: &mut World) {
    use address::WorldAddressExt;
    use axum::http::StatusCode as Status;
    use workspace_core::{Workspace, WorkspaceState};
    for request in world.event_reader::<WorkspaceRootRequest>() {
        let result = world
            .entity_by_address(&request.workspace)
            .ok()
            .and_then(|entity| world.get_component::<Workspace>(entity))
            .ok_or(Status::NOT_FOUND)
            .and_then(|workspace| {
                if workspace.state == WorkspaceState::Deleting {
                    Err(Status::CONFLICT)
                } else {
                    Ok(workspace.project_root.clone())
                }
            });
        let _ = request.reply.send(result);
    }
}

/// Replaces shared routes and refreshes each configured Agent's public model information.
#[sekaio::system(on(ModelRoutesLoaded))]
pub fn model_routes_system(world: &mut World) {
    use inference_core::{AgentInferenceConfig, ModelRoutes};
    let updates = world
        .event_reader::<ModelRoutesLoaded>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for update in updates {
        let configs: Vec<_> = world
            .query_with::<AgentInferenceConfig>()
            .result()
            .into_iter()
            .filter_map(|entity| world.get_component::<AgentInferenceConfig>(entity).cloned())
            .collect();
        if let Some(current) = world.get_resource_mut::<ModelRoutes>() {
            current.replace(update.routes.entries().clone(), &configs);
        }
        let _ = update.reply.send(());
    }
}

/// Cancel the active turn before execution and inference process this batch.
#[sekaio::system(on(AbortTurnControl))]
pub fn abort_control_system(world: &mut World) {
    let requests = world
        .event_reader::<AbortTurnControl>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        handler::handle_abort_control(world, request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_runtime::TestApp;
    use axum_core::AxumHandle;
    use inference_core::{ModelConfigFile, ModelRoutes};
    use sekaio_async_runtime_core::Reply;
    use sekaio_runtime_core::WorldEventExt;
    use std::time::Duration;

    fn app() -> TestApp {
        let mut pre = sekaio::Schedule::new(sekaio_runtime_core::PreUpdate);
        pre.add_system(workspace_root_system)
            .add_system(model_routes_system)
            .add_system(abort_control_system);
        let mut app = TestApp::new(vec![pre]);
        let bind = "127.0.0.1:0".parse().unwrap();
        app.world_mut().insert_resource(AxumHandle::new());
        let clients = Clients::default();
        let bindings = crate::sync_bindings(clients.clone());
        app.world_mut().insert_resource(bindings.workspace_binding);
        app.world_mut().insert_resource(bindings.workspace);
        app.world_mut().insert_resource(bindings.agent);
        app.world_mut().insert_resource(clients);
        app.world_mut()
            .insert_resource(execution_core::ExecutionGateway::new(|_| unreachable!()));
        app.world_mut().insert_resource(
            config_core::MargatroidConfig::new(bind, config_core::LogLevel::Info, None).unwrap(),
        );
        app
    }

    #[tokio::test]
    async fn dto_handles_root_lookup_and_route_projection() {
        let mut app = app();
        app.world_mut().insert_resource(ModelRoutes::default());
        let _router = crate::router(app.world_mut());
        let (reply, mut root) = Reply::channel();
        app.world().send_event(WorkspaceRootRequest {
            workspace: "/missing".into(),
            reply,
        });
        let (reply, mut applied) = Reply::channel();
        app.world().send_event(ModelRoutesLoaded {
            routes: ModelRoutes::default(),
            reply,
        });
        app.tick();
        assert_eq!(
            root.try_recv().unwrap(),
            Err(axum::http::StatusCode::NOT_FOUND)
        );
        applied.try_recv().unwrap();
        let server = app.world().get_resource::<AxumHandle>().unwrap();
        server.request_shutdown();
        tokio::time::timeout(Duration::from_secs(3), server.drain_work())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn pending_model_projection_does_not_hold_shutdown_open() {
        let mut app = app();
        let dir = tempfile::tempdir().unwrap();
        app.world_mut().insert_resource(ModelConfigFile::new(
            dir.path().join("models.toml"),
            || Box::pin(async { Ok(String::new()) }),
            || Box::pin(async { Ok(ModelRoutes::default()) }),
            |_| Box::pin(async { Ok(()) }),
        ));
        let _router = crate::router(app.world_mut());
        // Exercise projection even when the host cannot start a filesystem watcher.
        let view = app
            .world()
            .get_resource::<crate::probes::ModelConfigView>()
            .unwrap()
            .clone();
        let read = tokio::spawn(async move { view.read().await });
        tokio::time::timeout(Duration::from_secs(3), async {
            while app.world().event_snapshot().pending_event_count == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let server = app.world().get_resource::<AxumHandle>().unwrap().clone();
        server.request_shutdown();
        let error = tokio::time::timeout(Duration::from_secs(3), read)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(error.code, "Closed");
        app.begin_drain();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !app.try_join().unwrap() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
}
