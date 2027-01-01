use crate::handler::handle_storage_request;
use sekaio::World;
use storage_core::StorageRequest;

#[sekaio::async_task()]
enum StorageRequestTask {}

#[sekaio::system(on(StorageRequest), spawns(StorageRequestTask))]
pub fn storage_system(world: &mut World) {
    let requests: Vec<_> = world
        .event_reader::<StorageRequest>()
        .into_iter()
        .cloned()
        .collect();
    for request in requests {
        handle_storage_request(world, request);
    }
}
