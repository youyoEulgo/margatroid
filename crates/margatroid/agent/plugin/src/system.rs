use crate::{handler, types::AgentCloseEvent};
use agent_core::{StartAgent, StopAgent};
use sekaio::World;
use storage_core::AgentStorage;

/// Drains Agent work, waits for source cleanup, then closes storage and requests removal.
#[sekaio::async_task(emits(AgentCloseEvent))]
enum CloseAgentTask {}

/// Closes a new Agent if setup fails or the caller cannot receive its handle.
#[sekaio::async_task(emits(AgentCloseEvent))]
enum RollbackAgentTask {}

/// Waits for the owning task to finish and replies to the stop request.
#[sekaio::async_task()]
enum StopAgentTask {}

/// Process close callbacks before stop requests, then bind new Agents to their tasks.
#[sekaio::system(
    on(AgentCloseEvent, StopAgent, StartAgent<AgentStorage>),
    spawns(CloseAgentTask, StopAgentTask, RollbackAgentTask)
)]
pub fn agent_lifecycle_system(world: &mut World) {
    let events: Vec<_> = world
        .event_reader::<AgentCloseEvent>()
        .into_iter()
        .cloned()
        .collect();
    for event in events {
        handler::handle_agent_close(world, event);
    }
    for request in world.event_reader::<StopAgent>() {
        handler::handle_stop_agent(world, request);
    }
    let requests: Vec<_> = world
        .event_reader::<StartAgent<AgentStorage>>()
        .into_iter()
        .cloned()
        .collect();
    for request in requests {
        handler::handle_start_agent(world, request);
    }
}
