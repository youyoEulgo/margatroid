use sekaio::World;
use sekaio_async_runtime_core::AsyncRuntimeHandle;
use sekaio_runtime_core::RuntimeHandle;

use crate::types::AxumContext;
use crate::AxumServer;

/// Serves HTTP requests and drains tracked work before reporting completion.
#[sekaio::async_task()]
enum HttpServerTask {}

/// Takes the configured router and submits the HTTP server to the async runtime.
#[sekaio::system(always, spawns(HttpServerTask))]
pub fn start_axum_system(world: &mut World) {
    let server = world.get_resource_mut::<AxumServer>().unwrap();
    let router = server.router.take().expect("Axum already started");
    let handle = server.handle.clone();
    let bind = server.bind;
    let runtime = world.get_resource::<RuntimeHandle>().unwrap().clone();
    let context = AxumContext {
        router,
        bind,
        owner: Some(crate::handler::CompletionOwner(handle.clone())),
        handle,
        runtime: runtime.clone(),
    };
    if let Err(error) = world
        .get_resource::<AsyncRuntimeHandle>()
        .unwrap()
        .spawn_named("HTTP server", async move {
            crate::handler::run_axum(context).await;
            runtime.wake();
        })
    {
        // Dropping the rejected future runs CompletionOwner even without another tick.
        tracing::error!(%error, "Axum service submission rejected");
    }
}
