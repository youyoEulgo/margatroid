use crate::gateway;
use core_plugin::World;
pub(crate) fn mcl_command_system(world: &mut World) {
    let mut targets = std::collections::BTreeSet::new();
    for wake in world.event_reader::<gateway::QueueUnlocked>() {
        targets.insert(wake.0);
    }
    gateway::accept(world, &mut targets);
    for target in targets {
        gateway::dispatch(world, target);
    }
}
