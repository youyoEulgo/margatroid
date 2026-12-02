use crate::{ClientError, RegisteredClient};
use client_core::{ClientDisconnected, ClientIdentity, Clients, RegisterClient};
use core_plugin::World;
use std::sync::Arc;

pub(crate) fn handle_client_registration(world: &mut World, request: &RegisterClient) {
    let Some(sender) = request
        .reply
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    if sender.is_closed() {
        return;
    }
    let result = register_client(world, request);
    if result.is_ok() {
        world
            .get_resource::<Clients>()
            .unwrap()
            .initialize(request.connection_id);
    }
    if let Err(error) = &result {
        tracing::warn!(
            request_id = %request.id,
            connection = request.connection_id.get(),
            error = %error,
            "client registration failed"
        );
    }
    if let Err(Ok(_)) = sender.send(result) {
        world
            .get_resource::<Clients>()
            .unwrap()
            .remove(request.connection_id);
    }
}

fn register_client(
    world: &World,
    request: &RegisterClient,
) -> Result<RegisteredClient, ClientError> {
    if request.id.trim().is_empty() {
        return Err(ClientError::InvalidRequest);
    }
    if request.client_type != "webui" {
        return Err(ClientError::InvalidClientType);
    }
    let fallback = request.connection_id.get().to_string();
    let name = request.name.as_deref().unwrap_or(&fallback);
    if !valid_client_name(name) {
        return Err(ClientError::InvalidName);
    }
    let identity = Arc::new(ClientIdentity {
        connection_id: request.connection_id,
        client_type: request.client_type.clone(),
        name: name.into(),
    });
    world
        .get_resource::<Clients>()
        .expect("Clients resource missing")
        .commit_registration(request.connection_id, identity)?;
    Ok(RegisteredClient {
        name: name.into(),
        client_type: request.client_type.clone(),
    })
}

pub(crate) fn handle_client_disconnect(world: &mut World, event: &ClientDisconnected) {
    world
        .get_resource::<Clients>()
        .unwrap()
        .remove(event.connection_id);
}

fn valid_client_name(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 512
        && !matches!(value, "." | "..")
        && !value
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\' | ':'))
}
