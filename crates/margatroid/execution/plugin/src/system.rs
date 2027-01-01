use crate::control::{self, FinishTurnRequest};
use crate::gateway::{self, ExecutionQueueReady, ExecutionRequest};
use sekaio::World;

/// Propagates cancellation to running work, replies to the caller, and finishes the operation permit.
#[sekaio::async_task(emits(
    ExecutionQueueReady,
    FinishTurnRequest,
    inference_core::InferenceRequest,
    tool_core::ToolExecuteRequest,
    tool_resource_core::ImportTool,
    wrapper_resource_core::ImportWrapper
))]
enum ExecutionSupervisorTask {}

/// Dispatch each affected queue once, then settle turns whose inference cleanup finished.
#[sekaio::system(on(ExecutionQueueReady, ExecutionRequest, FinishTurnRequest), spawns(ExecutionSupervisorTask))]
pub fn execution_system(world: &mut World) {
    let mut targets = std::collections::BTreeSet::new();
    for wake in world.event_reader::<ExecutionQueueReady>() {
        targets.insert(wake.0);
    }
    gateway::accept(world, &mut targets);
    for target in targets {
        gateway::dispatch(world, target);
    }
    control::finish_turns(world);
}
