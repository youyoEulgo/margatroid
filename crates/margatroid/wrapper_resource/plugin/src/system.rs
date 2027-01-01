use sekaio::World;
use wrapper_resource_core::ImportWrapper;

/// Publish validated wrapper material after checking owner and cancellation.
#[sekaio::system(on(ImportWrapper))]
pub fn wrapper_import_system(world: &mut World) {
    let requests = world
        .event_reader::<ImportWrapper>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        crate::handler::handle_import(world, request);
    }
}
