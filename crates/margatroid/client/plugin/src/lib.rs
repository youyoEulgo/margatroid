mod handler;
mod system;

pub use client_core::{
    ClientDisconnected, ClientError, ClientFrame, ClientIdentity, ClientReceiver,
    ClientRegistrationReply, ClientSelector, ClientSendError, ClientSender, Clients, ConnectionId,
    RegisterClient, RegisteredClient,
};

use app_runtime_plugin::RuntimePlugin;
use core_plugin::{App, Plugin, Resource};

#[derive(Clone, Debug)]
pub struct ClientPlugin {
    schedule: String,
}

impl ClientPlugin {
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

impl Default for ClientPlugin {
    fn default() -> Self {
        Self::new()
    }
}

struct ClientPluginInstalled;
impl Resource for ClientPluginInstalled {}

impl Plugin for ClientPlugin {
    fn build(self, app: &mut App) {
        assert!(
            !app.world().contains_resource::<ClientPluginInstalled>(),
            "ClientPlugin is already installed"
        );
        assert!(
            app.contains_schedule(&self.schedule),
            "ClientPlugin schedule does not exist: {}",
            self.schedule
        );
        if !app.world().contains_resource::<Clients>() {
            app.world_mut().insert_resource(Clients::default());
        }
        app.world_mut().insert_resource(ClientPluginInstalled);
        app.add_system(
            &self.schedule,
            core_plugin::system(system::client_registration_system).on::<RegisterClient>(),
        )
        .add_system(
            &self.schedule,
            core_plugin::system(system::client_disconnect_system).on::<ClientDisconnected>(),
        );
    }
}
