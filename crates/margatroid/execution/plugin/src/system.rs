use crate::gateway::{self, Incoming, QueueUnlocked};
use sekaio::World;

/// Propagates cancellation to running work, replies to the caller, and finishes the operation permit.
#[sekaio::async_task(emits(
    QueueUnlocked,
    crate::control::Finish,
    inference_core::InferenceRequest,
    tool_core::ToolExecuteRequest,
    tool_resource_core::ImportTool,
    wrapper_resource_core::ImportWrapper
))]
enum ExecutionSupervisorTask {}

/// Dispatch each affected target once, even if multiple requests woke its queue.
#[sekaio::system(on(Incoming, QueueUnlocked), spawns(ExecutionSupervisorTask))]
pub fn execution_system(world: &mut World) {
    let mut targets = std::collections::BTreeSet::new();
    for wake in world.event_reader::<QueueUnlocked>() {
        targets.insert(wake.0);
    }
    gateway::accept(world, &mut targets);
    for target in targets {
        gateway::dispatch(world, target);
    }
}
