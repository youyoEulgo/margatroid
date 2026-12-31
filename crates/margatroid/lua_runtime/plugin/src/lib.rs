mod handler;
pub mod message;
mod system;
mod types;

pub use lua_runtime_core::{LuaRuntimeConfig, LuaRuntimeError, LuaRuntimeErrorKind};

use sekaio::{App, AsyncRuntimeHandle, Runtime, RuntimeHandle};
use types::{InstalledRuntime, VmThreads};

#[derive(Clone, Debug)]
pub struct LuaRuntimePlugin {
    pub schedule: String,
    pub config: LuaRuntimeConfig,
}

impl Default for LuaRuntimePlugin {
    fn default() -> Self {
        Self {
            schedule: Runtime::UPDATE.into(),
            config: LuaRuntimeConfig::default(),
        }
    }
}

impl LuaRuntimePlugin {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_schedule(mut self, schedule: impl Into<String>) -> Self {
        self.schedule = schedule.into();
        self
    }

    pub fn with_config(mut self, config: LuaRuntimeConfig) -> Result<Self, LuaRuntimeError> {
        config.validate()?;
        self.config = config;
        Ok(self)
    }
}

impl LuaRuntimePlugin {
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        assert!(
            app.world().contains_resource::<RuntimeHandle>()
                && app.world().contains_resource::<AsyncRuntimeHandle>(),
            "LuaRuntimePlugin requires Runtime and AsyncRuntime"
        );
        assert!(
            !app.world().contains_resource::<InstalledRuntime>(),
            "LuaRuntimePlugin is already installed"
        );
        assert!(
            app.contains_schedule(self.schedule.as_str()),
            "LuaRuntimePlugin schedule does not exist"
        );
        self.config.validate().expect("invalid Lua runtime budgets");
        let schedule = self.schedule.clone();
        app.world_mut().insert_resource(VmThreads::default());
        app.world_mut().insert_resource(InstalledRuntime {
            config: self.config,
        });
        app.add_system(schedule.as_str(), system::stop_driver_lua_vm_system)
            .add_system(schedule.as_str(), system::start_driver_lua_vm_system)
            .add_system(schedule.as_str(), system::driver_lua_vm_exit_system)
            .add_system(schedule.as_str(), system::lookup_driver_turn_system);
    }
}
