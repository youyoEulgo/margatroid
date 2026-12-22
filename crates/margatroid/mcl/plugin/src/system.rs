use crate::handler::{handle_command, handle_queue};
use crate::types::QueueUnlocked;
use core_plugin::World;
use mcl_core::MclCommand;

pub(crate) fn mcl_command_system(world: &mut World) {
    let requests = world
        .event_reader::<MclCommand>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let mut targets = std::collections::BTreeSet::new();
    for request in requests {
        targets.insert(request.target);
        handle_command(world, request);
    }
    for wake in world.event_reader::<QueueUnlocked>() {
        targets.insert(wake.0);
    }
    crate::gateway::accept(world, &mut targets);
    for target in targets {
        handle_queue(world, target);
        crate::gateway::dispatch(world, target);
    }
}
