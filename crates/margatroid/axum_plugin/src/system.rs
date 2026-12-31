use sekaio::{AsyncRuntimeHandle, World, WorldEventExt};

use crate::types::{AxumBind, AxumContext, AxumFinished, AxumStarted};
use crate::{AxumHandle, AxumRoutes};

#[sekaio::system(always)]
pub(crate) fn start_axum_system(world: &mut World) {
    let router = world
        .get_resource_mut::<AxumRoutes>()
        .unwrap()
        .router
        .take()
        .unwrap();
    let handle = world.get_resource::<AxumHandle>().unwrap().clone();
    let events = world.event_sender();
    let context = AxumContext {
        router,
        bind: world.get_resource::<AxumBind>().unwrap().0,
        owner: Some(crate::handler::CompletionOwner(handle.clone())),
        handle,
        events: events.clone(),
    };
    if let Err(error) = world
        .get_resource::<AsyncRuntimeHandle>()
        .unwrap()
        .spawn(async move {
            let result = crate::handler::run_axum(context).await;
            events.send_event(AxumFinished(result));
        })
    {
        // Dropping the rejected future runs CompletionOwner even without another tick.
        tracing::error!(%error, "Axum service submission rejected");
    }
}

#[sekaio::system(on(AxumStarted, AxumFinished))]
pub(crate) fn axum_result_system(world: &mut World) {
    let handle = world.get_resource::<AxumHandle>().unwrap();
    for started in world.event_reader::<AxumStarted>() {
        *handle.address.write().unwrap() = Some(started.0);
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
