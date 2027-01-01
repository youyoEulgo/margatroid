use client_core::{ClientDisconnected, RegisterClient};
use sekaio::World;

use crate::handler::{handle_client_disconnect, handle_client_registration};

/// Validates client identities and queues matching initial state before replying.
#[sekaio::system(on(RegisterClient))]
pub fn client_registration_system(world: &mut World) {
    let requests = world
        .event_reader::<RegisterClient>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        handle_client_registration(world, &request);
    }
}

/// Removes disconnected clients, releases their names, and cancels their senders.
#[sekaio::system(on(ClientDisconnected))]
pub fn client_disconnect_system(world: &mut World) {
    let events = world
        .event_reader::<ClientDisconnected>()
        .into_iter()
        .map(|event| ClientDisconnected {
            connection_id: event.connection_id,
        })
        .collect::<Vec<_>>();
    for event in events {
        handle_client_disconnect(world, &event);
    }
}
