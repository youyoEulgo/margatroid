mod handler;
mod system;
mod types;

use sekaio::{App, AsyncRuntimeHandle, Resource, Runtime};

pub struct StoragePlugin {
    pub schedule: String,
}
impl Default for StoragePlugin {
    fn default() -> Self {
        Self {
            schedule: Runtime::UPDATE.into(),
        }
    }
}
impl StoragePlugin {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_schedule(mut self, schedule: impl Into<String>) -> Self {
        self.schedule = schedule.into();
        self
    }
}
#[derive(Resource)]
pub(crate) struct StorageInstalled;
impl StoragePlugin {
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        assert!(
            !app.world().contains_resource::<StorageInstalled>(),
            "StoragePlugin is already installed"
        );
        assert!(
            app.world().contains_resource::<AsyncRuntimeHandle>(),
            "StoragePlugin requires AsyncRuntime"
        );
        app.world_mut().insert_resource(StorageInstalled);
        app.add_system(self.schedule.as_str(), system::storage_system);
    }
}
