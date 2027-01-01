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

/// Begins Agent cleanup, notifies source observers, and handles final removal.
#[sekaio::system(on(AgentCloseEvent), spawns(CloseAgentTask))]
pub fn agent_close_system(world: &mut World) {
    let events: Vec<_> = world
        .event_reader::<AgentCloseEvent>()
        .into_iter()
        .cloned()
        .collect();
    for event in events {
        handler::handle_agent_close(world, event);
    }
}

/// Binds the new Agent to its parent task and publishes its sources before replying.
#[sekaio::system(on(StartAgent<AgentStorage>), spawns(RollbackAgentTask))]
pub fn start_agent_system(world: &mut World) {
    let requests: Vec<_> = world
        .event_reader::<StartAgent<AgentStorage>>()
        .into_iter()
        .cloned()
        .collect();
    for request in requests {
        handler::handle_start_agent(world, request);
    }
}

/// Checks the Agent's parent and schedules its owning task to finish.
#[sekaio::system(on(StopAgent), spawns(StopAgentTask))]
pub fn stop_agent_system(world: &mut World) {
    let requests: Vec<_> = world
        .event_reader::<StopAgent>()
        .into_iter()
        .cloned()
        .collect();
    for request in requests {
        handler::handle_stop_agent(world, request);
    }
}
