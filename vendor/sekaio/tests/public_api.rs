use sekaio::{system, App, Component, Event, Resource, Schedule, System, SystemInput, World};
use std::panic::catch_unwind;

struct Once(&'static str);
impl sekaio::ScheduleLabel for Once {
    fn name(&self) -> &str {
        self.0
    }
    fn once(&self) -> bool {
        true
    }
}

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
    let mut world = World::new();
    world.insert_resource(Calls(Vec::new()));
    let record =
        |value| system(move |world| world.get_resource_mut::<Calls>().unwrap().0.push(value));
    let mut update = Schedule::new("update");
    update
        .add_system(record(10).on::<Updated>())
        .add_system(record(20).always())
        .add_system(Listener)
        .add_system(record(30).on::<Other>().on::<Updated>().on::<Updated>());
    let mut app = App::from_parts(world, vec![update]);
    app.world().emit_event(Other);
    app.world().emit_event(Updated);
    app.world().emit_event(Updated);
    assert_eq!(app.schedule_snapshot().registered_systems, 4);
    app.tick();
    assert_eq!(app.schedule_snapshot().active_systems, 4);
    app.tick();
    assert_eq!(app.schedule_snapshot().active_systems, 1);
    app.world().emit_event(Other);
    app.tick();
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
    let app = App::from_parts(World::new(), vec![]);
    assert!(!app.has_listener::<Notice>());
    assert_eq!(app.check_listener::<Notice>(), Ok(()));
    let missing = Err(std::any::type_name::<Updated>());
    assert_eq!(app.check_listener::<Updated>(), missing);
    let mut init = Schedule::new(Once("init"));
    init.add_system(system(|_| {}).on::<Updated>());
    let mut app = App::from_parts(World::new(), vec![init]);
    assert!(app.has_listener::<Updated>());
    assert_eq!(app.check_listener::<Updated>(), Ok(()));
    app.world().emit_event(Updated);
    app.tick();
    assert_eq!(app.schedule_snapshot().active_systems, 1);
    assert_eq!(app.check_listener::<Updated>(), missing);
    app.tick();
    assert_eq!(
        app.schedule_snapshot(),
        sekaio::ScheduleSnapshot {
            registered_systems: 1,
            active_systems: 0,
            total_frames: 2,
        }
    );
}

#[test]
fn event_snapshot_tracks_pending_and_delivered_batches() {
    let mut app = App::from_parts(World::new(), vec![]);
    app.world().emit_event(Updated);
    app.world().emit_event(Other);
    let queued = app.world().event_snapshot();
    assert_eq!(queued.pending_event_count, 2);
    assert_eq!(queued.total_enqueued, 2);
    assert_eq!(queued.total_delivered, 0);
    app.tick();
    assert_eq!(app.world().event_reader::<Other>().len(), 1);
    app.world().emit_event(Updated);
    let first = app.world().event_snapshot();
    assert_eq!(first.pending_event_count, 1);
    assert_eq!(first.total_delivered, 2);
    app.tick();
    let last = app.world().event_snapshot();
    assert_eq!(last.pending_event_count, 0);
    assert_eq!(last.peak_event_count, 2);
    assert_eq!(last.total_enqueued, 3);
    assert_eq!(last.total_delivered, 3);
    assert!(app.world().event_reader::<Other>().is_empty());
}

#[test]
fn empty_input_is_only_allowed_for_once_schedules() {
    let empty = || system(|world| world.insert_resource(Settings(1)));
    assert!(catch_unwind(|| {
        Schedule::new("update").add_system(empty());
    })
    .is_err());
    let mut init = Schedule::new(Once("init"));
    init.add_system(empty());
    let mut app = App::from_parts(World::new(), vec![init]);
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
fn documented_public_api_composes_from_an_external_crate() {
    let mut world = World::new();
    world.insert_resource(Settings(1));
    let entity = world.spawn();
    assert!(world.insert_component(entity, Position(1)));
    let mut update = Schedule::new("update");
    update.add_system(
        system(move |world| {
            world.get_component_mut::<Position>(entity).unwrap().0 += 1;
            world.get_resource_mut::<Settings>().unwrap().0 += 1;
            world.emit_event(Updated);
        })
        .always(),
    );

    let mut app = App::from_parts(world, vec![update]);
    app.tick();
    app.tick();

    assert_eq!(app.world().get_component::<Position>(entity).unwrap().0, 3);
    assert_eq!(app.world().get_resource::<Settings>().unwrap().0, 3);
    assert_eq!(app.world().event_reader::<Updated>().len(), 1);
}

#[test]
fn schedule_is_configured_independently_before_assembly() {
    let mut schedule = Schedule::new("update");
    schedule.add_system(
        system(|world| {
            world.insert_resource(Settings(7));
        })
        .always(),
    );
    let mut app = App::from_parts(World::new(), vec![schedule]);
    app.tick();
    assert_eq!(app.world().get_resource::<Settings>().unwrap().0, 7);
}

#[test]
fn app_exposes_read_only_schedule_queries() {
    let mut app = App::from_parts(
        World::new(),
        vec![Schedule::new(Once("startup")), Schedule::new("update")],
    );

    assert!(app.contains_schedule("startup"));
    assert!(app.contains_schedule("update"));
    assert!(!app.contains_schedule("missing"));
    app.tick();
    assert!(!app.contains_schedule("startup"));
    assert!(app.contains_schedule("update"));
}

#[test]
fn system_input_is_collected_only_once() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    struct Count(Arc<AtomicUsize>);
    impl System for Count {
        fn input(&self, input: &mut SystemInput) {
            self.0.fetch_add(1, Ordering::Relaxed);
            input.on::<Updated>();
        }
        fn run(&mut self, _: &mut World) {}
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let mut update = Schedule::new("update");
    update.add_system(Count(calls.clone()));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    let mut app = App::from_parts(World::new(), vec![Schedule::new(Once("init")), update]);
    app.tick();
    app.world().emit_event(Updated);
    #[cfg(feature = "inspector")]
    {
        let schedules = &app.assembly().schedules;
        assert!(schedules[0].once);
        assert_eq!(schedules[1].name, "update");
        let info = &schedules[1].systems[0];
        assert_eq!(info.inputs, [std::any::type_name::<Updated>()]);
        assert!(!info.always);
        assert_eq!(app.inspect_frame().next_tick[0].name, info.name);
    }
    app.tick();
    #[cfg(feature = "inspector")]
    assert_eq!(app.inspect_frame().executed[0].system.schedule, "update");
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[cfg(feature = "async")]
#[test]
fn reply_needs_no_executor() {
    use sekaio::prelude::*;

    let (reply, mut receiver) = Reply::channel();
    let other = reply.clone();
    assert_eq!(reply.send(42), Ok(()));
    assert_eq!(other.send(7), Err(7));
    assert_eq!(receiver.try_recv(), Ok(42));
    assert!(!World::new().contains_resource::<AsyncRuntimeHandle>());
}
