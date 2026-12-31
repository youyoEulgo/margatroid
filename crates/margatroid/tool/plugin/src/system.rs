use sekaio::World;
use tool_core::ToolExecuteRequest;

#[sekaio::system(on(ToolExecuteRequest))]
pub(crate) fn tool_execute_system(world: &mut World) {
    let requests = world
        .event_reader::<ToolExecuteRequest>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        crate::handler::handle_tool_execute(world, request);
    }
}
