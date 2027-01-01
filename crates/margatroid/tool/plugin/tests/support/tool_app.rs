use crate::test_runtime::TestApp;
use sekaio::Schedule;
use sekaio_runtime_core::{PreUpdate, Update, WorldEventExt};
use tool_plugin::{
    host_requests, service_system, tool_execute_system, ExecutionBindings, ToolPlugin, ToolRuntime,
};

#[allow(dead_code)] // Path tests customize the schedules directly.
pub fn new(config: ToolPlugin) -> TestApp {
    with_schedules(config, Schedule::new(Update), |_, _| {})
}

pub fn with_schedules(
    config: ToolPlugin,
    mut execute: Schedule,
    configure: impl FnOnce(&mut Schedule, &mut Schedule),
) -> TestApp {
    let mut pre = Schedule::new(PreUpdate);
    pre.add_system(service_system).add_system(host_requests);
    execute.add_system(tool_execute_system);
    configure(&mut pre, &mut execute);
    let mut app = TestApp::new(vec![pre, execute]);
    let world = app.world_mut();
    let runtime = ToolRuntime::new(world.event_sender());
    world.insert_resource(runtime.lua_services());
    world.insert_resource(runtime);
    world.insert_resource(ExecutionBindings::default());
    world.insert_resource(config);
    app
}
