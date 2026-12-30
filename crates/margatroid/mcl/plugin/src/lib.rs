mod block;
mod control;
mod data;
mod evaluate;
mod gateway;
mod handler;
pub use evaluate::{evaluate, evaluate_storage};
mod system;

use app_runtime_plugin::{RuntimeHandle, RuntimePlugin};
use async_runtime_plugin::AsyncRuntimeHandle;
use core_plugin::{App, Plugin, Resource};
#[derive(Clone, Debug)]
pub struct MclPlugin {
    pub schedule: String,
}

impl Default for MclPlugin {
    fn default() -> Self {
        Self {
            schedule: RuntimePlugin::UPDATE.into(),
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
        app.world_mut().insert_resource(InstalledMcl);
        gateway::install(app);
        app.add_system(
            &self.schedule,
            core_plugin::system(system::mcl_command_system)
                .on::<gateway::Incoming>()
                .on::<gateway::QueueUnlocked>(),
        );
        // A finishing turn may need to wait for the inference worker before changing World state.
        app.add_system(
            &self.schedule,
            core_plugin::system(control::finish_system).on::<control::Finish>(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_runtime_plugin::AsyncRuntimePlugin;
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
