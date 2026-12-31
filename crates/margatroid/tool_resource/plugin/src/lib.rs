mod handler;
mod system;
mod types;

use sekaio::{App, AsyncRuntimeHandle, Runtime, RuntimeHandle};

use types::ImportConfig;

#[derive(Clone, Debug)]
pub struct ToolResourcePlugin {
    schedule: String,
}

impl ToolResourcePlugin {
    pub fn new() -> Self {
        Self {
            schedule: Runtime::UPDATE.into(),
        }
    }

    pub fn with_schedule(mut self, schedule: impl Into<String>) -> Self {
        self.schedule = schedule.into();
        self
    }
}

impl Default for ToolResourcePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolResourcePlugin {
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        assert!(
            app.world().contains_resource::<RuntimeHandle>(),
            "Runtime is required by ToolResourcePlugin"
        );
        assert!(
            app.world().contains_resource::<AsyncRuntimeHandle>(),
            "AsyncRuntime is required by ToolResourcePlugin"
        );
        assert!(
            !app.world().contains_resource::<ImportConfig>(),
            "ToolResourcePlugin is already installed"
        );
        assert!(
            app.contains_schedule(self.schedule.as_str()),
            "ToolResourcePlugin schedule does not exist"
        );
        assert!(
            self.schedule != Runtime::STARTUP,
            "ToolResourcePlugin requires a recurring schedule"
        );
        app.world_mut().insert_resource(ImportConfig {});
        app.add_system(self.schedule.as_str(), system::tool_resource_system);
    }
}
