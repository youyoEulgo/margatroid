mod handler;
mod system;
mod types;

use sekaio::{App, AsyncRuntimeHandle, Resource, Runtime, RuntimeHandle};

pub struct AgentPlugin {
    pub schedule: String,
    sync: agent_core::AgentUpdateContext,
}
impl AgentPlugin {
    pub fn new(sync: agent_core::AgentUpdateContext) -> Self {
        Self {
            sync,
            schedule: Runtime::UPDATE.into(),
        }
    }
    pub fn with_schedule(mut self, schedule: impl Into<String>) -> Self {
        self.schedule = schedule.into();
        self
    }
}
#[derive(Clone, Resource)]
pub(crate) struct AgentInstalled {
    pub sync: agent_core::AgentUpdateContext,
}
impl AgentPlugin {
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        assert!(
            !app.world().contains_resource::<AgentInstalled>(),
            "AgentPlugin is already installed"
        );
        assert!(
            app.contains_schedule(self.schedule.as_str())
                && app.world().contains_resource::<RuntimeHandle>()
                && app.world().contains_resource::<AsyncRuntimeHandle>(),
            "AgentPlugin requires schedule, Runtime and AsyncRuntime"
        );
        app.world_mut().insert_resource(self.sync.clone());
        app.world_mut()
            .insert_resource(AgentInstalled { sync: self.sync });
        app.add_system(self.schedule.as_str(), system::agent_close_system)
            .add_system(self.schedule.as_str(), system::stop_agent_system)
            .add_system(self.schedule.as_str(), system::start_agent_system);
    }
}
