use crate::handler::*;
use crate::types::{LookupDriverTurn, StartResult, StopResult};
use sekaio::World;
use lua_runtime_core::{DriverLuaVmExited, StartDriverLuaVm, StopDriverLuaVm};

/// Waits for driver readiness and requests cleanup if startup fails.
#[sekaio::async_task(emits(StartResult, StopDriverLuaVm))]
enum StartLuaVmTask {}

/// Joins the VM thread and handles cleanup if the stop task cannot take over.
#[sekaio::async_task(emits(StopResult))]
enum LuaVmSupervisorTask {}

/// Waits for the VM to end and its thread to join before reporting the stop result.
#[sekaio::async_task(emits(StopResult))]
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

/// Cancels matching VMs and removes their state after successful shutdown.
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

/// Launches driver VMs and checks that each ready instance is still current before replying.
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

/// Records exits for current VMs and schedules cleanup once startup has settled.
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
