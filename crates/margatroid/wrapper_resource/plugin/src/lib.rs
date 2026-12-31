mod handler;
mod system;
mod types;

use sekaio::{App, AsyncRuntimeHandle, Runtime, RuntimeHandle};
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
            schedule: Runtime::UPDATE.into(),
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

impl WrapperResourcePlugin {
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        assert!(
            app.world().contains_resource::<RuntimeHandle>(),
            "Runtime is required by WrapperResourcePlugin"
        );
        assert!(
            app.world().contains_resource::<AsyncRuntimeHandle>(),
            "AsyncRuntime is required by WrapperResourcePlugin"
        );
        assert!(
            !app.world().contains_resource::<ImportConfig>(),
            "WrapperResourcePlugin is already installed"
        );
        assert!(
            app.contains_schedule(self.schedule.as_str()),
            "WrapperResourcePlugin schedule does not exist"
        );
        assert!(
            self.schedule != Runtime::STARTUP,
            "WrapperResourcePlugin requires a recurring schedule"
        );
        app.world_mut().insert_resource(ImportConfig {
            limits: self.limits,
        });
        app.add_system(self.schedule.as_str(), system::wrapper_resource_system);
    }
}
