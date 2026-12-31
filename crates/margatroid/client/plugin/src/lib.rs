mod handler;
mod system;

pub use client_core::{
    ClientDisconnected, ClientError, ClientFrame, ClientIdentity, ClientReceiver,
    ClientRegistrationReply, ClientSelector, ClientSendError, ClientSender, Clients, ConnectionId,
    RegisterClient, RegisteredClient,
};

use sekaio::{App, Resource, Runtime};

#[derive(Clone, Debug)]
pub struct ClientPlugin {
    schedule: String,
}

impl ClientPlugin {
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

impl Default for ClientPlugin {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Resource)]
struct ClientPluginInstalled;

impl ClientPlugin {
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        assert!(
            !app.world().contains_resource::<ClientPluginInstalled>(),
            "ClientPlugin is already installed"
        );
        assert!(
            app.contains_schedule(self.schedule.as_str()),
            "ClientPlugin schedule does not exist: {}",
            self.schedule
        );
        if !app.world().contains_resource::<Clients>() {
            app.world_mut().insert_resource(Clients::default());
        }
        app.world_mut().insert_resource(ClientPluginInstalled);
        app.add_system(self.schedule.as_str(), system::client_registration_system)
            .add_system(self.schedule.as_str(), system::client_disconnect_system);
    }
}
