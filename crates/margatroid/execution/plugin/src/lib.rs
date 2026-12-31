mod block;
mod control;
mod data;
mod evaluate;
mod gateway;
mod handler;
pub use evaluate::{evaluate, evaluate_storage};
mod system;

use sekaio::{App, AsyncRuntimeHandle, Resource, Runtime, RuntimeHandle};
#[derive(Clone, Debug)]
pub struct ExecutionPlugin {
    pub schedule: String,
}

impl Default for ExecutionPlugin {
    fn default() -> Self {
        Self {
            schedule: Runtime::UPDATE.into(),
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

#[derive(Resource)]
pub(crate) struct InstalledExecution;

impl ExecutionPlugin {
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        assert!(
            app.world().contains_resource::<RuntimeHandle>()
                && app.world().contains_resource::<AsyncRuntimeHandle>(),
            "ExecutionPlugin requires Runtime and AsyncRuntime"
        );
        assert!(
            !app.world().contains_resource::<InstalledExecution>(),
            "ExecutionPlugin is already installed"
        );
        assert!(
            app.contains_schedule(self.schedule.as_str()),
            "ExecutionPlugin schedule does not exist"
        );
        assert!(
            matches!(
                self.schedule.as_str(),
                Runtime::UPDATE | Runtime::POST_UPDATE
            ),
            "ExecutionPlugin requires UPDATE or POST_UPDATE so PRE_UPDATE abort control runs first"
        );
        app.world_mut().insert_resource(InstalledExecution);
        gateway::install(app);
        app.add_system(self.schedule.as_str(), system::execution_system);
        // A finishing turn may need to wait for the inference worker before changing World state.
        app.add_system(self.schedule.as_str(), control::finish_system);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sekaio::AsyncRuntime;
    #[test]
    fn execution_installation_requires_a_known_schedule_after_abort_control() {
        for schedule in [
            Runtime::UPDATE,
            Runtime::POST_UPDATE,
            Runtime::PRE_UPDATE,
            "custom",
        ] {
            let mut app = App::new();
            Runtime::default().install(&mut app);
            AsyncRuntime::install(&mut app);
            if schedule == "custom" {
                app.add_schedule(schedule);
            }
            let installed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                ExecutionPlugin::new()
                    .with_schedule(schedule)
                    .install(&mut app);
            }));
            assert_eq!(
                installed.is_ok(),
                matches!(schedule, Runtime::UPDATE | Runtime::POST_UPDATE),
                "schedule: {schedule}"
            );
        }
    }
}
