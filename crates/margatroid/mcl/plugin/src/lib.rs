mod handler;
mod system;
mod types;

use app_runtime_plugin::{RuntimeHandle, RuntimePlugin};
use async_runtime_plugin::AsyncRuntimeHandle;
use core_plugin::{App, Plugin, Resource};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MclImportConfig {
    pub prompt_root: PathBuf,
    pub tool_root: PathBuf,
    pub sandbox_root: PathBuf,
}

impl Default for MclImportConfig {
    fn default() -> Self {
        Self {
            prompt_root: "resources/prompts".into(),
            tool_root: "resources/tools".into(),
            sandbox_root: "resources/sandboxes".into(),
        }
    }
}

impl Resource for MclImportConfig {}

#[derive(Clone, Debug)]
pub struct MclPlugin {
    pub schedule: String,
    pub imports: MclImportConfig,
}

impl Default for MclPlugin {
    fn default() -> Self {
        Self {
            schedule: RuntimePlugin::UPDATE.into(),
            imports: MclImportConfig::default(),
        }
    }
}

impl MclPlugin {
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs after DTO abort control, which executes in PRE_UPDATE.
    /// Only the runtime's UPDATE and POST_UPDATE schedules preserve that ordering.
    pub fn with_schedule(mut self, schedule: impl Into<String>) -> Self {
        self.schedule = schedule.into();
        self
    }

    pub fn with_import_config(mut self, imports: MclImportConfig) -> Self {
        self.imports = imports;
        self
    }
}

pub(crate) struct InstalledMcl;
impl Resource for InstalledMcl {}

impl Plugin for MclPlugin {
    fn build(self, app: &mut App) {
        assert!(
            app.world().contains_resource::<RuntimeHandle>()
                && app.world().contains_resource::<AsyncRuntimeHandle>(),
            "MclPlugin requires RuntimePlugin and AsyncRuntimePlugin"
        );
        assert!(
            !app.world().contains_resource::<InstalledMcl>(),
            "MclPlugin is already installed"
        );
        assert!(
            app.contains_schedule(&self.schedule),
            "MclPlugin schedule does not exist"
        );
        assert!(
            matches!(
                self.schedule.as_str(),
                RuntimePlugin::UPDATE | RuntimePlugin::POST_UPDATE
            ),
            "MclPlugin requires UPDATE or POST_UPDATE so PRE_UPDATE abort control runs first"
        );
        app.world_mut().insert_resource(self.imports);
        app.world_mut().insert_resource(InstalledMcl);
        app.add_system(
            &self.schedule,
            core_plugin::system(system::mcl_command_system)
                .on::<mcl_core::MclCommand>()
                .on::<types::QueueUnlocked>(),
        );
        app.add_system(
            &self.schedule,
            core_plugin::system(handler::mcl_effect_system)
                .on::<handler::CheckImportAlias>()
                .on::<handler::SetModel>()
                .on::<handler::GetAgentStorage>()
                .on::<handler::SelectSandbox>()
                .on::<handler::StartTurn>()
                .on::<handler::SignalAgent>()
                .on::<handler::GetTurnInference>()
                .on::<handler::FinishTurn>()
                .on::<handler::SubmitInference>()
                .on::<handler::SubmitToolBatch>(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_runtime_plugin::AsyncRuntimePlugin;
    use core_plugin::Entity;
    use mcl_core::*;
    use std::sync::{Arc, Mutex, atomic::Ordering};
    use std::time::Duration;
    use storage_core::{StorageOperation, StorageRequest, StorageValue};
    use tokio::sync::oneshot;

    fn fixture() -> (App, Entity) {
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default())
            .add_plugin(AsyncRuntimePlugin)
            .add_plugin(MclPlugin::new());
        let owner = app.world_mut().spawn();
        app.world_mut().insert_component(
            owner,
            agent_core::Agent::new(owner, owner, "test".into(), PathBuf::new()),
        );
        (app, owner)
    }

    fn enqueue(
        app: &App,
        target: Entity,
        text: &str,
    ) -> oneshot::Receiver<Result<MclValue, MclError>> {
        let (tx, rx) = oneshot::channel();
        app.world().emit_event(MclCommand {
            id: text.into(),
            source: MclSource::External {
                identity: "test".into(),
                cancel: Default::default(),
            },
            target,
            instruction: MclInstruction {
                text: text.into(),
                arguments: vec![],
            },
            cancel: Default::default(),
            reply: Arc::new(Mutex::new(Some(tx))),
        });
        rx
    }

    #[tokio::test]
    async fn rejected_spawns_settle_every_command_and_release_the_queue() {
        let (mut app, owner) = fixture();
        app.world_mut()
            .get_resource_mut::<AsyncRuntimeHandle>()
            .unwrap()
            .begin_drain();
        let requests = ["EFFECT ready", "EFFECT finish_turn", "EFFECT start_turn"]
            .map(|text| (text, enqueue(&app, owner, text)));
        app.tick();
        for (id, mut rx) in requests {
            let MclValue::Error(message) = rx.try_recv().unwrap().unwrap() else {
                panic!()
            };
            assert_eq!(message["request_id"], id);
            assert!(message["message"].as_str().unwrap().contains("not started"));
        }
        let queue = app.world().get_component::<MclQueue>(owner).unwrap();
        assert!(queue.commands.is_empty());
        assert!(queue.active.lock().unwrap().is_empty());
        assert!(!queue.locked.load(Ordering::Acquire));
        let failure = tokio::time::timeout(Duration::from_secs(1), queue.drain.wait())
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(failure.kind, MclErrorKind::CleanupFailed);
    }

    #[tokio::test]
    async fn unlock_resumes_queued_effect_without_new_input() {
        let (mut app, owner) = fixture();
        let ready = enqueue(&app, owner, "EFFECT ready");
        let start = enqueue(&app, owner, "EFFECT start_turn");
        let mut audits = 0;
        tokio::time::timeout(Duration::from_secs(5), async {
            while audits < 2 {
                app.tick();
                for request in app.world().event_reader::<StorageRequest>() {
                    assert!(matches!(
                        request.operation,
                        StorageOperation::AppendHistory { .. }
                    ));
                    request
                        .reply
                        .lock()
                        .unwrap()
                        .take()
                        .unwrap()
                        .send(Ok(StorageValue::Unit))
                        .unwrap();
                    audits += 1;
                }
                tokio::task::yield_now().await;
            }
            assert!(matches!(ready.await.unwrap().unwrap(), MclValue::Unit));
            assert!(matches!(start.await.unwrap().unwrap(), MclValue::Turn(_)));
            app.world()
                .get_component::<MclQueue>(owner)
                .unwrap()
                .drain
                .wait()
                .await
                .unwrap();
        })
        .await
        .unwrap();
    }

    #[test]
    fn mcl_installation_requires_a_known_schedule_after_abort_control() {
        for schedule in [
            RuntimePlugin::UPDATE,
            RuntimePlugin::POST_UPDATE,
            RuntimePlugin::PRE_UPDATE,
            "custom",
        ] {
            let mut app = App::new();
            app.add_plugin(RuntimePlugin::default())
                .add_plugin(AsyncRuntimePlugin);
            if schedule == "custom" {
                app.add_schedule(schedule.into());
            }
            let installed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                app.add_plugin(MclPlugin::new().with_schedule(schedule));
            }));
            assert_eq!(
                installed.is_ok(),
                matches!(schedule, RuntimePlugin::UPDATE | RuntimePlugin::POST_UPDATE),
                "schedule: {schedule}"
            );
        }
    }
}
