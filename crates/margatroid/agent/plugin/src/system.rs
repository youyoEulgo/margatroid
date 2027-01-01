use crate::{handler, types::AgentCloseEvent};
use agent_core::{StartAgent, StopAgent};
use sekaio::World;
use storage_core::AgentStorage;

#[sekaio::async_task(emits(AgentCloseEvent))]
enum CloseAgentTask {}

#[sekaio::async_task(emits(AgentCloseEvent))]
enum RollbackAgentTask {}

#[sekaio::async_task()]
enum StopAgentTask {}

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
