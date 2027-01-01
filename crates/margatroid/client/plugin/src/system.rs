use client_core::{ClientDisconnected, RegisterClient};
use sekaio::World;

use crate::handler::{handle_client_disconnect, handle_client_registration};

/// Register clients before disconnecting them, so a same-frame close wins.
#[sekaio::system(on(RegisterClient, ClientDisconnected))]
pub fn client_lifecycle_system(world: &mut World) {
    for request in world.event_reader::<RegisterClient>() {
        handle_client_registration(world, request);
    }
    for event in world.event_reader::<ClientDisconnected>() {
        handle_client_disconnect(world, event);
    }
}
