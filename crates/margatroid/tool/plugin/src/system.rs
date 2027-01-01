use sekaio::World;
use tool_core::ToolExecuteRequest;

/// Hands execution to a separate Tokio task and attaches it to the tool handle.
#[sekaio::async_task()]
enum LaunchToolTask {}

/// Resolves tool requests by alias or path and registers tasks for asynchronous launch.
#[sekaio::system(on(ToolExecuteRequest), spawns(LaunchToolTask))]
pub fn tool_execute_system(world: &mut World) {
    let requests = world
        .event_reader::<ToolExecuteRequest>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        crate::handler::handle_tool_execute(world, request);
    }
}
