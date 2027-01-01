use crate::handler::*;
use crate::types::{LookupDriverTurn, StartResult, StopResult};
use sekaio::World;
use lua_runtime_core::{DriverLuaVmExited, StartDriverLuaVm, StopDriverLuaVm};

#[sekaio::async_task(emits(StartResult, StopDriverLuaVm))]
enum StartLuaVmTask {}

#[sekaio::async_task(emits(StopResult))]
enum LuaVmSupervisorTask {}

#[sekaio::async_task(emits(StopResult))]
enum StopLuaVmTask {}

#[sekaio::system(on(LookupDriverTurn))]
pub fn lookup_driver_turn_system(world: &mut World) {
    for request in world.event_reader::<LookupDriverTurn>() {
        let turn = if current_instance(world, &request.instance) {
            world
                .get_component::<agent_core::Agent>(request.instance.owner)
                .and_then(|agent| agent.turn().clone())
        } else {
            None
        };
        let _ = request.reply.send(turn);
    }
}

#[sekaio::system(on(StopDriverLuaVm, StopResult), spawns(StopLuaVmTask))]
pub fn stop_driver_lua_vm_system(world: &mut World) {
    let requests = world
        .event_reader::<StopDriverLuaVm>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        handle_stop_driver_lua_vm(world, request);
    }
    let results = world
        .event_reader::<StopResult>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for result in results {
        handle_stop_result(world, result.0);
    }
}

#[sekaio::system(
    on(StartDriverLuaVm, StartResult),
    spawns(StartLuaVmTask, LuaVmSupervisorTask, StopLuaVmTask)
)]
pub fn start_driver_lua_vm_system(world: &mut World) {
    let requests = world
        .event_reader::<StartDriverLuaVm>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        handle_start_driver_lua_vm(world, request);
    }
    let results = world
        .event_reader::<StartResult>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for result in results {
        handle_start_result(world, result.0);
    }
}

#[sekaio::system(on(DriverLuaVmExited), spawns(StopLuaVmTask))]
pub fn driver_lua_vm_exit_system(world: &mut World) {
    let events = world
        .event_reader::<DriverLuaVmExited>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for event in events {
        handle_driver_lua_vm_exited(world, event);
    }
}
