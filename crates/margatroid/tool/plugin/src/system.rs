use sekaio::World;
use tool_core::ToolExecuteRequest;

/// Hands execution to a separate Tokio task and attaches it to the tool handle.
#[sekaio::async_task(emits(crate::handler::HostEvent, crate::services::ServiceEvent))]
enum LaunchToolTask {}

/// Resolves tool requests by alias or path and registers tasks for asynchronous launch.
#[sekaio::system(on(ToolExecuteRequest), spawns(LaunchToolTask))]
pub fn tool_execute_system(world: &mut World) {
    for request in world.event_reader::<ToolExecuteRequest>() {
        crate::handler::handle_tool_execute(world, request.clone());
    }
}
