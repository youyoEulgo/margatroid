mod handler;
mod system;
mod types;

use app_runtime_plugin::{RuntimeHandle, RuntimePlugin};
use async_runtime_plugin::AsyncRuntimeHandle;
use core_plugin::{App, Plugin};

use types::ImportConfig;

#[derive(Clone, Debug)]
pub struct ToolResourcePlugin {
    schedule: String,
}

impl ToolResourcePlugin {
    pub fn new() -> Self {
        Self {
            schedule: RuntimePlugin::UPDATE.into(),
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

impl Plugin for ToolResourcePlugin {
    fn build(self, app: &mut App) {
        assert!(
            app.world().contains_resource::<RuntimeHandle>(),
            "RuntimePlugin is required by ToolResourcePlugin"
        );
        assert!(
            app.world().contains_resource::<AsyncRuntimeHandle>(),
            "AsyncRuntimePlugin is required by ToolResourcePlugin"
        );
        assert!(
            !app.world().contains_resource::<ImportConfig>(),
            "ToolResourcePlugin is already installed"
        );
        assert!(
            app.contains_schedule(&self.schedule),
            "ToolResourcePlugin schedule does not exist"
        );
        assert!(
            self.schedule != RuntimePlugin::STARTUP,
            "ToolResourcePlugin requires a recurring schedule"
        );
        app.world_mut().insert_resource(ImportConfig {});
        app.add_system(
            &self.schedule,
            core_plugin::system(system::tool_resource_system)
                .on::<tool_resource_core::ImportTool>()
                .on::<types::ImportResult>(),
        );
    }
}
