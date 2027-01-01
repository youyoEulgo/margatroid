use sekaio::World;
use sekaio_async_runtime_core::AsyncRuntimeHandle;
use sekaio_runtime_core::WorldEventExt;

use crate::types::{AxumContext, AxumFinished, AxumStarted};
use crate::AxumServer;

/// Serves HTTP requests and drains tracked work before reporting completion.
#[sekaio::async_task(emits(AxumStarted, AxumFinished))]
enum HttpServerTask {}

/// Takes the configured router and submits the HTTP server to the async runtime.
#[sekaio::system(always, spawns(HttpServerTask))]
pub fn start_axum_system(world: &mut World) {
    let server = world.get_resource_mut::<AxumServer>().unwrap();
    let router = server.router.take().expect("Axum already started");
    let handle = server.handle.clone();
    let bind = server.bind;
    let events = world.event_sender();
    let context = AxumContext {
        router,
        bind,
        owner: Some(crate::handler::CompletionOwner(handle.clone())),
        handle,
        events: events.clone(),
    };
    if let Err(error) = world
        .get_resource::<AsyncRuntimeHandle>()
        .unwrap()
        .spawn_named("HTTP server", async move {
            let result = crate::handler::run_axum(context).await;
            events.send_event(AxumFinished(result));
        })
    {
        // Dropping the rejected future runs CompletionOwner even without another tick.
        tracing::error!(%error, "Axum service submission rejected");
    }
}

/// Updates the server handle from lifecycle events and logs server failures.
#[sekaio::system(on(AxumStarted, AxumFinished))]
pub fn axum_result_system(world: &mut World) {
    let handle = &world.get_resource::<AxumServer>().unwrap().handle;
    for started in world.event_reader::<AxumStarted>() {
        handle.publish_address(started.0);
    }
    for result in world.event_reader::<AxumFinished>() {
        match &result.0 {
            Ok(_) => handle.complete(Ok(())),
            Err(error) => {
                handle.request_shutdown();
                handle.complete(Err(error.0.clone()));
                tracing::error!(error = %error.0, "Axum service stopped with error");
            }
        }
    }
}
