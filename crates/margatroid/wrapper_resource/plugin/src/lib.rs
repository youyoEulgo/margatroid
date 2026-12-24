mod handler;
mod system;
mod types;

use app_runtime_plugin::{RuntimeHandle, RuntimePlugin};
use async_runtime_plugin::AsyncRuntimeHandle;
use core_plugin::{App, Plugin};
use wrapper_resource_core::WrapperReadLimits;

use types::ImportConfig;

#[derive(Clone, Debug)]
pub struct WrapperResourcePlugin {
    schedule: String,
    limits: WrapperReadLimits,
}

impl WrapperResourcePlugin {
    pub fn new() -> Self {
        Self {
            schedule: RuntimePlugin::UPDATE.into(),
            limits: WrapperReadLimits::default(),
        }
    }

    pub fn with_schedule(mut self, schedule: impl Into<String>) -> Self {
        self.schedule = schedule.into();
        self
    }

    pub fn with_limits(mut self, limits: WrapperReadLimits) -> Self {
        self.limits = limits;
        self
    }
}

impl Default for WrapperResourcePlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for WrapperResourcePlugin {
    fn build(self, app: &mut App) {
        assert!(
            app.world().contains_resource::<RuntimeHandle>(),
            "RuntimePlugin is required by WrapperResourcePlugin"
        );
        assert!(
            app.world().contains_resource::<AsyncRuntimeHandle>(),
            "AsyncRuntimePlugin is required by WrapperResourcePlugin"
        );
        assert!(
            !app.world().contains_resource::<ImportConfig>(),
            "WrapperResourcePlugin is already installed"
        );
        assert!(
            app.contains_schedule(&self.schedule),
            "WrapperResourcePlugin schedule does not exist"
        );
        assert!(
            self.schedule != RuntimePlugin::STARTUP,
            "WrapperResourcePlugin requires a recurring schedule"
        );
        app.world_mut().insert_resource(ImportConfig {
            limits: self.limits,
        });
        app.add_system(
            &self.schedule,
            core_plugin::system(system::wrapper_resource_system)
                .on::<wrapper_resource_core::ImportWrapper>()
                .on::<types::ImportResult>(),
        );
    }
}
