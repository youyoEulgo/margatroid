use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
#[derive(Default)]
pub(crate) struct MonitorCompletion {
    done: AtomicBool,
    changed: tokio::sync::Notify,
}
pub(crate) struct MonitorCompletionGuard(pub Arc<MonitorCompletion>);
impl Drop for MonitorCompletionGuard {
    fn drop(&mut self) {
        self.0.done.store(true, Ordering::Release);
        self.0.changed.notify_waiters();
    }
}
impl MonitorCompletion {
    pub fn wait(self: Arc<Self>) -> agent_core::AgentObservationWait {
        Box::pin(async move {
            loop {
                let changed = self.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if self.done.load(Ordering::Acquire) {
                    return Ok(());
                }
                changed.await;
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::types::DtoState;
    use address::WorldAddressExt;
    use agent_core::Agent;
    use futures_util::FutureExt;
    use std::{sync::Arc, time::Duration};

    #[tokio::test]
    async fn cancelled_record_and_ui_monitors_finish_without_another_tick() {
        use crate::{records, types::SyncObservations, ui};
        use app_runtime_plugin::{RuntimePlugin, WorldEventExt};

        let root = tempfile::tempdir().unwrap();
        let storage = storage_core::open_storage(
            &root.path().join("state.sqlite"),
            &root.path().join("setting.toml"),
            "value=1\n",
        )
        .unwrap();
        let mut app = core_plugin::App::new();
        app.add_plugin(RuntimePlugin::default())
            .add_plugin(async_runtime_plugin::AsyncRuntimePlugin)
            .add_plugin(axum_plugin::AxumPlugin::new("127.0.0.1:0".parse().unwrap()));
        let lifetime = app
            .world()
            .get_resource::<axum_plugin::AxumHandle>()
            .unwrap()
            .lifetime();
        let sender = app.world().event_sender();
        let addresses = address::WorldAddressExt::address_index(app.world_mut());
        app.world_mut().insert_resource(DtoState {
            gateway: execution_core::ExecutionGateway::new(|_| unreachable!()),
            addresses,
            agents: Default::default(),
            workspaces: crate::workspace_sync_binding(client_core::Clients::default()),
            roots: None,
            models: None,
            events: sender,
            ingress: config_core::IngressPolicy::Localhost,
            clients: client_core::Clients::default(),
            lifetime,
        });
        app.world_mut().insert_resource(SyncObservations::default());
        app.tick();
        let entity = app.world_mut().spawn();
        app.world_mut().insert_component(
            entity,
            Agent::new(entity, entity, "task".into(), root.path().into()),
        );
        let address = app
            .world_mut()
            .register_address(entity, "/workspace/agent")
            .unwrap();
        app.world_mut().insert_component(entity, address);
        app.world_mut().insert_component(entity, storage.clone());
        assert!(records::refresh_record_watch(app.world_mut(), entity).is_empty());
        let completion = |world: &core_plugin::World| {
            world.get_resource::<SyncObservations>().unwrap().records[&entity]
                .completion.clone()
        };
        let first = completion(app.world());
        assert!(records::refresh_record_watch(app.world_mut(), entity).is_empty());
        assert!(Arc::ptr_eq(&first, &completion(app.world())));
        assert!(first.clone().wait().now_or_never().is_none());
        assert!(
            ui::refresh_ui_watch(app.world_mut(), entity, Some(root.path().join("ui"))).is_empty()
        );
        let mut waits = records::stop_record_watch(app.world_mut(), entity);
        waits.extend(ui::stop_ui_watch(app.world_mut(), entity));
        assert_eq!(waits.len(), 2);
        for wait in waits {
            tokio::time::timeout(Duration::from_secs(3), wait)
                .await
                .unwrap()
                .unwrap();
        }
        assert!(records::stop_record_watch(app.world_mut(), entity).is_empty());
        assert!(ui::stop_ui_watch(app.world_mut(), entity).is_empty());
        assert!(first.wait().now_or_never().unwrap().is_ok());
        let server = app
            .world()
            .get_resource::<axum_plugin::AxumHandle>()
            .unwrap()
            .clone();
        server.request_shutdown();
        tokio::time::timeout(Duration::from_secs(3), server.wait_stopped())
            .await
            .unwrap()
            .unwrap();
        storage_core::close_storage(&storage).unwrap();
    }
}
