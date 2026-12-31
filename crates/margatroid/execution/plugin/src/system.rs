use crate::gateway::{self, Incoming, QueueUnlocked};
use sekaio::World;

/// Dispatch each affected target once, even if multiple requests woke its queue.
#[sekaio::system(on(Incoming, QueueUnlocked))]
pub(crate) fn execution_system(world: &mut World) {
    let mut targets = std::collections::BTreeSet::new();
    for wake in world.event_reader::<QueueUnlocked>() {
        targets.insert(wake.0);
    }
    gateway::accept(world, &mut targets);
    for target in targets {
        gateway::dispatch(world, target);
    }
}
