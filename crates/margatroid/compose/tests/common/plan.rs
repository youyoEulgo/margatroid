//! Test compositions with per-fixture closures and real runtime plugins.
#![allow(dead_code)]
use sekaio::{App, Schedule, World};
use sekaio_async_runtime::{AsyncExecutorController, AsyncRuntime};
use sekaio_runtime::{FrameDriver, PreUpdate, Runtime, Startup, Update};

pub struct Plan {
    executor: AsyncExecutorController,
    driver: FrameDriver,
    world: World,
    pub startup: Schedule,
    pub pre: Schedule,
    pub update: Schedule,
}

impl Plan {
    pub fn new() -> Self {
        let mut world = World::new();
        let driver = Runtime::default().start(&mut world);
        let (handle, executor) = AsyncRuntime::start().unwrap();
        world.insert_resource(handle);
        Self {
            world,
            driver,
            executor,
            startup: Schedule::new(Startup),
            pre: Schedule::new(PreUpdate),
            update: Schedule::new(Update),
        }
    }
    pub fn world(&self) -> &World {
        &self.world
    }
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }
    pub fn execution(&mut self) {
        self.world
            .insert_resource(execution_plugin::execution_gateway(&self.world));
        self.update
            .add_system(execution_plugin::execution_system)
            .add_system(execution_plugin::finish_system);
    }
    pub fn inference(&mut self, path: &std::path::Path) {
        let config = inference_plugin::InferencePlugin::open(path).unwrap();
        self.world.insert_resource(config.config_file);
        self.world.insert_resource(config.routes);
        self.world
            .insert_resource(inference_plugin::input_preparation());
        self.world
            .insert_resource(inference_plugin::HttpRuntime::new(&self.world));
        self.update.add_system(inference_plugin::inference_system);
    }
    pub fn http(&mut self, ui: bool) {
        let server = axum_core::AxumHandle::new();
        self.world.insert_resource(server.clone());
        let mut router = dto_plugin::router(&mut self.world);
        if ui {
            router = router.merge(ui_plugin::router());
        }
        self.world.insert_resource(axum_plugin::AxumServer::new(
            "127.0.0.1:0".parse().unwrap(),
            router,
            &server,
        ));
        self.pre
            .add_system(dto_plugin::workspace_root_system)
            .add_system(dto_plugin::model_routes_system)
            .add_system(dto_plugin::abort_control_system);
    }
    pub fn agents(&mut self) {
        self.update
            .add_system(agent_plugin::agent_close_system)
            .add_system(agent_plugin::stop_agent_system)
            .add_system(agent_plugin::start_agent_system);
    }
    pub fn finish(self) -> Host {
        Host {
            executor: self.executor,
            driver: self.driver,
            app: App::from_parts(self.world, vec![self.startup, self.pre, self.update]),
        }
    }
}
pub struct Host {
    executor: AsyncExecutorController,
    driver: FrameDriver,
    app: App,
}
impl std::ops::Deref for Host {
    type Target = App;
    fn deref(&self) -> &App {
        &self.app
    }
}
impl std::ops::DerefMut for Host {
    fn deref_mut(&mut self) -> &mut App {
        &mut self.app
    }
}
impl Host {
    pub fn run_until(&mut self, stop: impl Fn() -> bool) {
        self.driver.run_until(&mut self.app, stop);
    }
    pub fn begin_drain(&mut self) {
        self.executor.begin_drain();
    }
}
