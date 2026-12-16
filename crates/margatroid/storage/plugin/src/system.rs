use crate::handler::handle_storage_request;
use core_plugin::World;
use storage_core::StorageRequest;

pub(crate) fn storage_system(world: &mut World) {
    let requests: Vec<_> = world
        .event_reader::<StorageRequest>()
        .into_iter()
        .cloned()
        .collect();
    for request in requests {
        handle_storage_request(world, request);
    }
}
