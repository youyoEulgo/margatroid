use core_plugin::{
    system, App, Component, Event, Plugin, Resource, Schedule, System, SystemInput, World,
};
use std::panic::{catch_unwind, AssertUnwindSafe};

struct Position(i32);
impl Component for Position {}

struct Settings(i32);
impl Resource for Settings {}

struct Updated;
impl Event for Updated {}

struct Other;
impl Event for Other {}

struct Calls(Vec<usize>);
impl Resource for Calls {}

struct Listener;
impl System for Listener {
    fn input(&self, input: &mut SystemInput) {
        input.on::<Updated>().on::<Other>();
    }

    fn run(&mut self, world: &mut World) {
        let count = world.event_reader::<Updated>().len() + world.event_reader::<Other>().len();
        world.get_resource_mut::<Calls>().unwrap().0.push(count);
    }
}

#[test]
fn activation_uses_current_frame_in_registration_order_once_per_system() {
    let mut app = App::new();
    app.world_mut().insert_resource(Calls(Vec::new()));
    let record =
        |value| system(move |world| world.get_resource_mut::<Calls>().unwrap().0.push(value));
    app.add_schedule("update".into())
        .add_system("update", record(10).on::<Updated>())
        .add_system("update", record(20).always())
        .add_system("update", Listener)
        .add_system(
            "update",
            record(30).on::<Other>().on::<Updated>().on::<Updated>(),
        );
    app.world().emit_event(Other);
    app.world().emit_event(Updated);
    app.world().emit_event(Updated);
    app.world().emit_event_after(Other, 5);
    assert_eq!(app.schedule_snapshot().registered_systems, 4);
    app.tick();
    assert_eq!(app.schedule_snapshot().active_systems, 4);
    app.tick();
    assert_eq!(app.schedule_snapshot().active_systems, 1);
    app.fast_forward_tick();
    assert_eq!(app.schedule_snapshot().active_systems, 3);
    assert_eq!(app.schedule_snapshot().total_frames, 3);
    assert_eq!(
        app.world().get_resource::<Calls>().unwrap().0,
        [10, 20, 3, 30, 20, 20, 1, 30]
    );
}

#[test]
fn listener_checks_follow_live_subscriptions_not_registration_counts() {
    struct Notice;
    impl Event for Notice {
        const REQUIRES_LISTENER: bool = false;
    }
    let mut app = App::new();
    assert!(!app.has_listener::<Notice>());
    assert_eq!(app.check_listener::<Notice>(), Ok(()));
    let missing = Err(std::any::type_name::<Updated>());
    assert_eq!(app.check_listener::<Updated>(), missing);
    app.add_once_schedule("init".into())
        .add_system("init", system(|_| {}).on::<Updated>());
    assert!(app.has_listener::<Updated>());
    assert_eq!(app.check_listener::<Updated>(), Ok(()));
    app.world().emit_event(Updated);
    app.tick();
    assert_eq!(app.schedule_snapshot().active_systems, 1);
    assert_eq!(app.check_listener::<Updated>(), missing);
    app.tick();
    assert_eq!(
        app.schedule_snapshot(),
        core_plugin::ScheduleSnapshot {
            registered_systems: 1,
            active_systems: 0,
            total_frames: 2,
        }
    );
}

#[test]
fn event_snapshot_tracks_pending_and_delivered_events_across_fast_forward() {
    let mut app = App::new();
    app.world().emit_event(Updated);
    app.world().emit_event_after(Other, 5);
    app.tick();
    let first = app.world().event_snapshot();
    assert_eq!(first.normal_event_count, 1);
    assert_eq!(first.nearest_normal_event_delay, Some(4));
    assert_eq!(first.peak_event_count, 2);
    assert_eq!(first.total_enqueued, 2);
    assert_eq!(first.total_delivered, 1);
    app.fast_forward_tick();
    let last = app.world().event_snapshot();
    assert_eq!(last.normal_event_count, 0);
    assert_eq!(last.nearest_normal_event_delay, None);
    assert_eq!(last.peak_event_count, 2);
    assert_eq!(last.total_enqueued, 2);
    assert_eq!(last.total_delivered, 2);
    assert_eq!(app.world().event_reader::<Other>().len(), 1);
}

#[test]
fn empty_input_is_only_allowed_for_once_schedules() {
    let empty = || system(|world| world.insert_resource(Settings(1)));
    assert!(catch_unwind(|| {
        Schedule::new().add_system(empty());
    })
    .is_err());
    let mut app = App::new();
    app.add_once_schedule("init".into())
        .add_system("init", empty());
    app.tick();
    assert_eq!(app.world_mut().remove_resource::<Settings>().unwrap().0, 1);
    app.tick();
    assert!(!app.world().contains_resource::<Settings>());
}

#[test]
fn always_and_event_inputs_are_mutually_exclusive() {
    assert!(catch_unwind(|| system(|_| {}).always().on::<Updated>()).is_err());
    assert!(catch_unwind(|| system(|_| {}).on::<Updated>().always()).is_err());
}

#[test]
fn panic_restores_outer_system_permissions_then_unrestricted_reads() {
    let mut inner = Schedule::new();
    inner.add_system(
        system(|world| {
            world.event_reader::<Updated>();
        })
        .always(),
    );
    let mut outer = Schedule::new();
    outer.add_system(
        system(move |world| {
            assert!(catch_unwind(AssertUnwindSafe(|| inner.run(world))).is_err());
            assert_eq!(world.event_reader::<Updated>().len(), 1);
            assert!(
                catch_unwind(AssertUnwindSafe(|| world.event_reader::<Other>().len())).is_err()
            );
        })
        .on::<Updated>(),
    );
    let mut world = World::new();
    world.emit_event(Updated);
    world.advance_event_frame();
    outer.run(&mut world);
    assert!(world.event_reader::<Other>().is_empty());
    let mut failing = Schedule::new();
    failing.add_system(system(|world| world.advance_event_frame()).always());
    assert!(catch_unwind(AssertUnwindSafe(|| failing.run(&mut world))).is_err());
    assert_eq!(world.event_reader::<Updated>().len(), 1);
}

struct TestPlugin;

impl Plugin for TestPlugin {
    fn build(self, app: &mut App) {
        app.world_mut().insert_resource(Settings(1));
        app.add_schedule("update".into());
    }
}

#[test]
fn documented_public_api_composes_from_an_external_crate() {
    let mut app = App::new();
    app.add_plugin(TestPlugin);
    let entity = app.world_mut().spawn();
    assert!(app.world_mut().insert_component(entity, Position(1)));
    app.add_system(
        "update",
        system(move |world| {
            world.get_component_mut::<Position>(entity).unwrap().0 += 1;
            world.get_resource_mut::<Settings>().unwrap().0 += 1;
            world.emit_event(Updated);
        })
        .always(),
    );

    app.tick();
    app.tick();

    assert_eq!(app.world().get_component::<Position>(entity).unwrap().0, 3);
    assert_eq!(app.world().get_resource::<Settings>().unwrap().0, 3);
    assert_eq!(app.world().event_reader::<Updated>().len(), 1);
}

#[test]
fn schedule_is_independently_usable() {
    let mut schedule = Schedule::new();
    schedule.add_system(
        system(|world| {
            world.insert_resource(Settings(7));
        })
        .always(),
    );
    let mut world = World::new();

    schedule.run(&mut world);

    assert_eq!(world.get_resource::<Settings>().unwrap().0, 7);
}

#[test]
fn app_exposes_read_only_schedule_queries() {
    let mut app = App::new();
    app.add_once_schedule("startup".into())
        .add_schedule("update".into());

    assert!(app.contains_schedule("startup"));
    assert!(app.contains_schedule("update"));
    assert!(!app.contains_schedule("missing"));
}
