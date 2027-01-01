#[derive(Default, sekaio::Resource)]
struct GameConfig(Vec<u8>);

#[derive(sekaio::Event)]
struct Ready;

#[derive(sekaio::Schedule)]
#[sekaio(recurring)]
struct Gameplay;

mod player_plugin {
    use super::{GameConfig, Ready};

    #[sekaio::system(always, resources_mut(GameConfig), emits(Ready))]
    pub fn init(world: &mut sekaio::World) {
        world.get_resource_mut::<GameConfig>().unwrap().0.push(1);
        world.emit_event(Ready);
    }

    #[sekaio::system(on(Ready), resources_mut(GameConfig))]
    pub fn movement(world: &mut sekaio::World) {
        world.get_resource_mut::<GameConfig>().unwrap().0.push(2);
    }
}

#[sekaio::system(always, resources_mut(GameConfig))]
fn foo(world: &mut sekaio::World) {
    world.get_resource_mut::<GameConfig>().unwrap().0.push(3);
}

sekaio::compose! {
    /// Assemble gameplay without starting the frame loop.
    pub GameClient {
        runtime { Runtime::fixed(60), }
        resources { GameConfig::default(), }
        schedules {
            Startup { player_plugin::init, }
            Update { crate::player_plugin::movement, }
            Gameplay { foo, }
        }
    }
}

#[test]
fn installs_standard_and_custom_schedules_without_ticking() {
    assert_eq!(
        GameClient::DOCS.trim(),
        "Assemble gameplay without starting the frame loop."
    );
    let mut app = GameClient::build();
    assert!(app
        .world()
        .contains_resource::<sekaio_runtime::RuntimeHandle>());
    assert!(app.contains_schedule(sekaio_runtime::Startup));
    assert!(app.contains_schedule(sekaio_runtime::PreUpdate));
    assert!(app.contains_schedule(sekaio_runtime::Update));
    assert!(app.contains_schedule(sekaio_runtime::PostUpdate));
    assert!(app.contains_schedule(Gameplay));
    assert_eq!(app.schedule_snapshot().registered_systems, 3);
    assert_eq!(app.schedule_snapshot().total_frames, 0);
    app.tick();
    assert_eq!(app.world().get_resource::<GameConfig>().unwrap().0, [1, 3]);
    app.tick();
    assert_eq!(
        app.world().get_resource::<GameConfig>().unwrap().0,
        [1, 3, 2, 3]
    );
}

#[test]
fn without_driver_registers_only_explicit_schedules_in_source_order() {
    sekaio::prelude::compose! {
        pub Manual {
            resources { GameConfig(Vec::new()) }
            schedules {
                crate::Gameplay { self::foo }
                Startup { player_plugin::init }
                Update { player_plugin::movement }
            }
        }
    }
    let mut app = Manual::build();
    assert!(!app.contains_schedule(sekaio_runtime::PreUpdate));
    assert!(!app.contains_schedule(sekaio_runtime::PostUpdate));
    app.tick();
    app.tick();
    assert_eq!(
        app.world().get_resource::<GameConfig>().unwrap().0,
        [3, 1, 3, 2]
    );
}

#[test]
fn default_runtime_supplies_omitted_labels() {
    sekaio::compose! { pub DefaultClient { runtime { Runtime::default() } schedules {} } }
    let app = DefaultClient::build();
    assert!(app.contains_schedule(sekaio_runtime::Update));
    assert_eq!(app.schedule_snapshot().registered_systems, 0);
}

#[cfg(feature = "async")]
#[test]
fn executor_can_be_installed_with_or_without_driver() {
    sekaio::compose! { pub Both { runtime { Runtime::fixed(60), AsyncRuntime, } schedules {} } }
    sekaio::compose! { pub Executor { runtime { AsyncRuntime } schedules { Gameplay {} } } }
    let both = Both::build();
    assert!(both
        .world()
        .contains_resource::<sekaio_async_runtime::AsyncRuntimeHandle>());
    assert!(both.contains_schedule(sekaio_runtime::Startup));
    let executor = Executor::build();
    assert!(executor
        .world()
        .contains_resource::<sekaio_async_runtime::AsyncRuntimeHandle>());
    assert!(executor.contains_schedule(Gameplay));
    assert!(!executor.contains_schedule(sekaio_runtime::Startup));
}

#[test]
fn prepared_world_and_executor_lifecycle_are_owned_by_host() {
    use sekaio_async_runtime::{AsyncRuntimeHandle, AsyncRuntimeState};
    sekaio::compose! { pub Hosted { runtime { Runtime::default(), AsyncRuntime } schedules { Startup { player_plugin::init } } } }
    let mut world = sekaio::World::new();
    world.insert_resource(GameConfig(vec![9]));
    let mut host = Hosted::build_with(world).unwrap();
    host.run_until(|| true);
    host.tick();
    assert_eq!(host.world().get_resource::<GameConfig>().unwrap().0, [9, 1]);
    let handle = host
        .world()
        .get_resource::<AsyncRuntimeHandle>()
        .unwrap()
        .clone();
    host.begin_drain();
    assert!(handle.spawn(async {}).is_err());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !host.try_join().unwrap() {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(handle.state(), AsyncRuntimeState::Closed);
}
