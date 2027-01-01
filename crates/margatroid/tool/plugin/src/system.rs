use crate::handler::{ToolCleanupRequest, ToolHostRequest};
use crate::services::{AgentStopReplyTask, LuaServiceRequest, ToolSupervisorTask};
use sekaio::World;
use tool_core::ToolExecuteRequest;

/// Hands execution to a separate Tokio task and attaches it to the tool handle.
#[sekaio::async_task(emits(ToolHostRequest, LuaServiceRequest))]
enum LaunchToolTask {}

/// Apply Lua services before worker requests and launch cleanup only after both queues drain.
#[sekaio::system(
    on(LuaServiceRequest, ToolHostRequest, ToolCleanupRequest),
    emits(agent_core::StartAgent<storage_core::AgentStorage>, agent_core::StopAgent),
    spawns(AgentStopReplyTask, ToolSupervisorTask)
)]
pub fn tool_host_system(world: &mut World) {
    crate::services::handle_service_requests(world);
    crate::handler::handle_host_requests(world);
}

/// Resolves tool requests by alias or path and registers tasks for asynchronous launch.
#[sekaio::system(on(ToolExecuteRequest), spawns(LaunchToolTask))]
pub fn tool_execute_system(world: &mut World) {
    for request in world.event_reader::<ToolExecuteRequest>() {
        crate::handler::handle_tool_execute(world, request.clone());
    }
}
