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
pub struct ExecutionPlugin {
    pub schedule: String,
}

impl Default for ExecutionPlugin {
    fn default() -> Self {
        Self {
            schedule: RuntimePlugin::UPDATE.into(),
        }
    }
}

impl ExecutionPlugin {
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

pub(crate) struct InstalledExecution;
impl Resource for InstalledExecution {}

impl Plugin for ExecutionPlugin {
    fn build(self, app: &mut App) {
        assert!(
            app.world().contains_resource::<RuntimeHandle>()
                && app.world().contains_resource::<AsyncRuntimeHandle>(),
            "ExecutionPlugin requires RuntimePlugin and AsyncRuntimePlugin"
        );
        assert!(
            !app.world().contains_resource::<InstalledExecution>(),
            "ExecutionPlugin is already installed"
        );
        assert!(
            app.contains_schedule(&self.schedule),
            "ExecutionPlugin schedule does not exist"
        );
        assert!(
            matches!(
                self.schedule.as_str(),
                RuntimePlugin::UPDATE | RuntimePlugin::POST_UPDATE
            ),
            "ExecutionPlugin requires UPDATE or POST_UPDATE so PRE_UPDATE abort control runs first"
        );
        app.world_mut().insert_resource(InstalledExecution);
        gateway::install(app);
        app.add_system(
            &self.schedule,
            core_plugin::system(system::execution_system)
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
    fn execution_installation_requires_a_known_schedule_after_abort_control() {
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
                app.add_plugin(ExecutionPlugin::new().with_schedule(schedule));
            }));
            assert_eq!(
                installed.is_ok(),
                matches!(schedule, RuntimePlugin::UPDATE | RuntimePlugin::POST_UPDATE),
                "schedule: {schedule}"
            );
        }
    }
}
