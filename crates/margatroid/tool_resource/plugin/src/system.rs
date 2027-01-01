use sekaio::World;
use tool_resource_core::ImportTool;

/// Publish validated tool material after checking owner and cancellation.
#[sekaio::system(on(ImportTool))]
pub fn tool_import_system(world: &mut World) {
    let requests = world
        .event_reader::<ImportTool>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        crate::handler::handle_import(world, request);
    }
}
