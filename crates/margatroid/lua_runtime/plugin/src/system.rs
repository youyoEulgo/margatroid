use crate::handler::*;
use crate::types::{LookupDriverTurn, DriverVmStartResult, DriverVmStopResult};
use sekaio::World;
use lua_runtime_core::{DriverLuaVmExited, StartDriverLuaVm, StopDriverLuaVm};

/// Waits for driver readiness and requests cleanup if startup fails.
#[sekaio::async_task(emits(DriverVmStartResult, StopDriverLuaVm))]
enum StartLuaVmTask {}

/// Joins the VM thread and handles cleanup if the stop task cannot take over.
#[sekaio::async_task(emits(DriverVmStopResult))]
enum LuaVmSupervisorTask {}

/// Waits for the VM to end and its thread to join before reporting the stop result.
#[sekaio::async_task(emits(DriverVmStopResult))]
enum StopLuaVmTask {}

/// Returns the Agent's turn only if the requesting VM is still current.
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

/// Settle stops before starts, then reconcile exits against the current VM instance.
#[sekaio::system(
    on(StopDriverLuaVm, DriverVmStopResult, StartDriverLuaVm, DriverVmStartResult, DriverLuaVmExited),
    spawns(StopLuaVmTask, StartLuaVmTask, LuaVmSupervisorTask)
)]
pub fn driver_vm_lifecycle_system(world: &mut World) {
    let requests = world
        .event_reader::<StopDriverLuaVm>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        handle_stop_driver_lua_vm(world, request);
    }
    let results = world
        .event_reader::<DriverVmStopResult>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for result in results {
        handle_stop_result(world, result.0);
    }

    let requests = world
        .event_reader::<StartDriverLuaVm>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        handle_start_driver_lua_vm(world, request);
    }
    let results = world
        .event_reader::<DriverVmStartResult>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for result in results {
        handle_start_result(world, result.0);
    }

    let events = world
        .event_reader::<DriverLuaVmExited>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for event in events {
        handle_driver_lua_vm_exited(world, event);
    }
}
