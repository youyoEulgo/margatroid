use crate::{handler, types::*};
use core_plugin::World;

pub(crate) fn workspace_root_system(world: &mut World) {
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

pub(crate) fn model_routes_system(world: &mut World) {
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

pub(crate) fn dto_route_system(world: &mut World) {
    let requests = world
        .event_reader::<DtoRequest>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        handler::handle_dto_request(world, request);
    }
}
pub(crate) fn abort_control_system(world: &mut World) {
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
    use app_runtime_plugin::{RuntimePlugin, WorldEventExt};
    use async_runtime_plugin::{AsyncRuntimePlugin, Reply};
    use axum_plugin::{AxumHandle, AxumPlugin};
    use inference_core::{ModelConfigFile, ModelRoutes};
    use std::time::Duration;

    fn app() -> core_plugin::App {
        let mut app = core_plugin::App::new();
        let bind = "127.0.0.1:0".parse().unwrap();
        app.add_plugin(RuntimePlugin::default())
            .add_plugin(AsyncRuntimePlugin)
            .add_plugin(AxumPlugin::new(bind));
        app.world_mut().insert_resource(Clients::default());
        app.world_mut().insert_resource(
            config_core::MargatroidConfig::new(bind, config_core::LogLevel::Info, None).unwrap(),
        );
        app
    }

    #[tokio::test]
    async fn dto_registers_root_lookup_and_route_projection() {
        let mut app = app();
        app.world_mut().insert_resource(ModelRoutes::default());
        app.add_plugin(crate::DtoPlugin);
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
        tokio::time::timeout(Duration::from_secs(3), server.wait_stopped())
            .await
            .unwrap()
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
        app.add_plugin(crate::DtoPlugin);
        // Before startup the only queued event is the monitor's first projection.
        tokio::time::timeout(Duration::from_secs(3), async {
            while app.world().event_snapshot().normal_event_count == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let server = app.world().get_resource::<AxumHandle>().unwrap().clone();
        server.request_shutdown();
        let runtime = app
            .world_mut()
            .get_resource_mut::<async_runtime_plugin::AsyncRuntimeHandle>()
            .unwrap();
        runtime.begin_drain();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !runtime.try_join().unwrap() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
}
