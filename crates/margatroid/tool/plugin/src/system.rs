use sekaio::World;
use tool_core::ToolExecuteRequest;

// The named launch hands off to a separate Tokio task that runs the tool.
#[sekaio::async_task()]
enum LaunchToolTask {}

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
