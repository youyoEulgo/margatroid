use crate::types::ToolLaunchResult;
use core_plugin::World;
use tool_core::ToolExecuteRequest;

pub(crate) fn tool_execute_system(world: &mut World) {
    for result in world.event_reader::<ToolLaunchResult>() {
        if let Err(failure) = &result.0 {
            if let Some(fallback) = &failure.fallback {
                fallback.fail(failure.error.clone());
            }
        }
    }
    let requests = world
        .event_reader::<ToolExecuteRequest>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    for request in requests {
        crate::handler::handle_tool_execute(world, request);
    }
}
