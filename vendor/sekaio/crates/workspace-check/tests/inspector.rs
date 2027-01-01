#![cfg(feature = "inspector")]
use sekaio::prelude::*;
use sekaio_runtime::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

#[derive(Component)]
struct Position {
    #[sekaio(inspect)]
    x: i32,
    _secret: String,
}
#[derive(Resource)]
struct Count(#[sekaio(inspect)] u32);
#[derive(Component)]
struct Generic<T>(#[sekaio(inspect)] T);
#[derive(Event)]
struct Ping(#[sekaio(inspect)] u32);
#[derive(Event)]
struct Pong;

#[system(on(Ping, Pong), resources_mut(Count))]
fn count(world: &mut World) {
    world.get_resource_mut::<Count>().unwrap().0 += 1;
}
#[system(always)]
fn idle(_: &mut World) {}

#[test]
fn snapshots_contain_only_live_values_and_opted_in_fields() {
    let mut app = App::from_parts(World::new(), vec![]);
    let w = app.world_mut();
    let dead = w.spawn();
    w.insert_component(
        dead,
        Position {
            x: 10,
            _secret: "hidden".into(),
        },
    );
    w.despawn(dead);
    let id = w.spawn();
    w.insert_component(
        id,
        Position {
            x: 7,
            _secret: "hidden".into(),
        },
    );
    w.inspect_type::<Generic<u32>>();
    w.insert_component(id, Generic(9u32));
    w.insert_resource(Count(1));
    w.emit_event(Ping(11));
    app.tick();
    let frame = app.inspect_frame();
    assert_eq!(frame.entities.len(), 1);
    let live = &frame.entities[0];
    assert_ne!(live.entity, dead);
    assert_eq!(live.entity, id);
    assert_eq!(live.components.len(), 2);
    assert_eq!(live.components[0].fields, [("0", "9".into())]);
    assert_eq!(live.components[1].fields, [("x", "7".into())]);
    assert_eq!(frame.resources[0].fields, [("0", "1".into())]);
    assert_eq!(frame.delivered[0].fields, [("0", "11".into())]);
    assert!(!format!("{frame:?}").contains("hidden"));
    app.world_mut().remove_resource::<Count>();
    app.world_mut().remove_component::<Position>(id);
    app.tick();
    let after = app.inspect_frame();
    assert!(after.delivered.is_empty() && after.resources.is_empty());
    assert_eq!(after.entities[0].components.len(), 1);
    assert_eq!(frame.entities[0].components.len(), 2);
}

fn slots(frame: &FrameInspection) -> Vec<sekaio::SystemSlot> {
    frame.executed.iter().map(|e| e.system.clone()).collect()
}

#[test]
fn prediction_matches_actual_slots_including_once_and_duplicate_inputs() {
    let mut before = Schedule::new("before");
    before.add_system(idle);
    let mut once = Schedule::new(Startup);
    once.add_system(count);
    let mut after = Schedule::new("after");
    after.add_system(count).add_system(count);
    let mut app = App::from_parts(World::new(), vec![before, once, after]);
    app.world_mut().insert_resource(Count(0));
    app.world().emit_event(Ping(1));
    app.world().emit_event(Pong);
    app.world().emit_event(Ping(2));
    let before = app.inspect_frame();
    assert_eq!(before.pending.len(), 3);
    assert_eq!(before.next_tick.len(), 4);
    assert_eq!(before.next_tick[1].schedule, Startup::NAME);
    assert_eq!(before.next_tick[3].index, 1);
    assert_eq!(app.schedule_snapshot().total_frames, 0);
    app.tick();
    let first = app.inspect_frame();
    assert_eq!(slots(&first), before.next_tick);
    assert_eq!(first.schedule.active_systems, 4);
    assert_eq!(first.delivered.len(), 3);
    assert!(first.pending.is_empty());
    assert_eq!(first.next_tick.len(), 1);
    app.world().emit_event(Ping(3));
    let updated = app.inspect_frame();
    assert_eq!(updated.next_tick.len(), 3);
    app.tick();
    let second = app.inspect_frame();
    assert_eq!(slots(&second), updated.next_tick);
    assert_eq!(second.schedule.total_frames, 2);
    assert_eq!(app.world().get_resource::<Count>().unwrap().0, 5);
}

fn send(handle: &InspectorHandle, command: InspectorCommand) -> InspectorReply {
    handle
        .request(command)
        .unwrap()
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
}

#[test]
fn frame_control_works_for_both_drivers_and_wakes_idle_runtime() {
    use InspectorCommand::*;
    for runtime in [Runtime::default(), Runtime::fixed(60)] {
        let mut world = World::new();
        let mut driver = runtime.start(&mut world);
        let mut startup = Schedule::new(Startup);
        startup.add_system(idle);
        let mut update = Schedule::new(Update);
        update.add_system(count);
        let mut app = App::from_parts(world, vec![startup, update]);
        app.world_mut().insert_resource(Count(0));
        let handle = driver.attach_inspector(true).unwrap();
        let events = app.world().event_sender();
        let wake = app.world().get_resource::<RuntimeHandle>().unwrap().clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            driver.run_until(&mut app, || stopped.load(Ordering::Acquire))
        });
        let first = send(&handle, Snapshot);
        assert!(first.paused);
        assert_eq!(first.frame.schedule.total_frames, 0);
        let one = send(&handle, Step);
        assert!(one.paused);
        assert_eq!(one.frame.schedule.total_frames, 1);
        assert_eq!(slots(&one.frame), first.frame.next_tick);
        events.send_event(Ping(10));
        let queued = send(&handle, Snapshot);
        assert_eq!(queued.frame.pending.len(), 1);
        let two = send(&handle, Step);
        assert_eq!(two.frame.schedule.total_frames, 2);
        assert_eq!(slots(&two.frame), queued.frame.next_tick);
        assert_eq!(two.frame.delivered.len(), 1);
        assert_eq!(send(&handle, Snapshot).frame.schedule.total_frames, 2);
        events.send_event(Pong);
        assert!(!send(&handle, Resume).paused);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while send(&handle, Snapshot).frame.schedule.total_frames < 3 {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let paused = send(&handle, Pause);
        assert!(paused.paused);
        assert_eq!(
            paused.frame.schedule.total_frames,
            send(&handle, Snapshot).frame.schedule.total_frames
        );
        stop.store(true, Ordering::Release);
        wake.wake();
        thread.join().unwrap();
        assert!(matches!(
            handle.request(Snapshot),
            Err(InspectorError::Disconnected)
        ));
    }
}

#[test]
fn bounded_connection_and_drop_resume() {
    let mut world = World::new();
    let mut driver = Runtime::default().start(&mut world);
    let handle = driver.attach_inspector(true).unwrap();
    assert!(matches!(
        driver.attach_inspector(true),
        Err(InspectorError::AlreadyAttached)
    ));
    for _ in 0..16 {
        drop(handle.request(InspectorCommand::Snapshot).unwrap());
    }
    assert!(matches!(
        handle.request(InspectorCommand::Snapshot),
        Err(InspectorError::QueueFull)
    ));
    let (tx, rx) = std::sync::mpsc::channel();
    let done = Arc::new(AtomicBool::new(false));
    let flag = done.clone();
    let mut startup = Schedule::new(Startup);
    startup.add_system(
        system(move |_| {
            tx.send(()).unwrap();
            flag.store(true, Ordering::Release);
        })
        .always(),
    );
    let mut app = App::from_parts(world, vec![startup]);
    let thread =
        std::thread::spawn(move || driver.run_until(&mut app, || done.load(Ordering::Acquire)));
    drop(handle);
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    thread.join().unwrap();
}

#[test]
fn history_is_bounded_without_polling_or_world_rendering() {
    struct NeverRender;
    impl Resource for NeverRender {
        fn __sekaio_fields(&self) -> sekaio::Fields {
            panic!("tick history must not render the world")
        }
    }
    let mut world = World::new();
    let mut driver = Runtime::default().start(&mut world);
    world.insert_resource(NeverRender);
    world.spawn();
    world.emit_event(Ping(0));
    let done = Arc::new(AtomicBool::new(false));
    let stop = done.clone();
    let mut update = Schedule::new(Update);
    update.add_system(
        system(move |w| {
            let n = w.event_reader::<Ping>().into_iter().next().unwrap().0;
            if n == 604 {
                stop.store(true, Ordering::Release);
            } else {
                w.emit_event(Ping(n + 1));
                w.emit_event(Ping(n + 1));
                w.emit_event(Pong);
            }
        })
        .on::<Ping>()
        .on::<Pong>(),
    );
    let mut app = App::from_parts(world, vec![update]);
    let handle = driver.attach_inspector(false).unwrap();
    driver.run_until(&mut app, || done.load(Ordering::Acquire));
    let history = handle.poll(0);
    assert_eq!(history.frames.len(), 600);
    for (i, frame) in history.frames.iter().enumerate() {
        let f = &frame.tick;
        assert_eq!(f.schedule.total_frames, i as u64 + 6);
        assert_eq!((f.entities, f.events, f.event_types), (1, 3, 2));
        assert_eq!(f.schedule.active_systems, 1);
        assert_eq!(f.trace.is_some(), i >= 480);
        assert!(frame.elapsed >= f.slowest);
        if i < 599 {
            assert_eq!((f.pending, f.pending_types, f.expected), (3, 2, 1));
        }
    }
    let tail = handle.poll(604);
    assert_eq!(tail.frames.len(), 1);
    let trace = tail.frames[0].tick.trace.as_ref().unwrap();
    assert_eq!(trace.delivered[0].fields[0].1, "604");
    assert!(trace.pending.is_empty() && trace.next_tick.is_empty());
    assert!(handle.poll(u64::MAX).frames.is_empty());
}

#[test]
fn oversized_details_do_not_hide_metrics_or_time_spent_before_systems() {
    struct Big;
    impl Event for Big {
        fn __sekaio_fields(&self) -> sekaio::Fields {
            vec![("data", "x".repeat(100_000))]
        }
    }
    impl Drop for Big {
        fn drop(&mut self) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    let mut world = World::new();
    let mut driver = Runtime::fixed(50).start(&mut world);
    world.emit_event(Big);
    let mut app = App::from_parts(world, vec![]);
    let handle = driver.attach_inspector(true).unwrap();
    let one = handle.request(InspectorCommand::Step).unwrap();
    let two = handle.request(InspectorCommand::Step).unwrap();
    driver.run_until(&mut app, || two.try_recv().is_ok());
    assert_eq!(one.recv().unwrap().frame.delivered.len(), 1);
    let batch = handle.poll(0);
    assert_eq!(batch.budget, Some(Duration::from_millis(20)));
    assert!(batch.paused && !batch.idle);
    assert_eq!(batch.frames.len(), 2);
    assert_eq!(batch.frames[0].tick.events, 1);
    assert!(batch.frames[0].tick.trace.is_none());
    assert!(batch.frames[1].tick.trace.is_some());
    assert_eq!(batch.frames[1].tick.slowest, Duration::ZERO);
    assert!(batch.frames[1].elapsed >= Duration::from_millis(9));
}

#[test]
fn idle_poll_does_not_wake_or_tick_and_step_consumes_startup() {
    let mut world = World::new();
    let mut driver = Runtime::default().start(&mut world);
    let mut startup = Schedule::new(Startup);
    startup.add_system(idle);
    let mut app = App::from_parts(world, vec![startup]);
    let handle = driver.attach_inspector(true).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let thread =
        std::thread::spawn(move || driver.run_until(&mut app, || stopped.load(Ordering::Acquire)));
    let initial = handle.poll(0);
    assert!(initial.paused && initial.frames.is_empty());
    let zero = send(&handle, InspectorCommand::Snapshot).frame;
    assert_eq!(zero.schedule.total_frames, 0);
    assert_eq!(zero.next_tick.len(), 1);
    assert!(handle.poll(0).frames.is_empty());
    let first = send(&handle, InspectorCommand::Step).frame;
    assert_eq!(first.schedule.total_frames, 1);
    assert_eq!(slots(&first), zero.next_tick);
    assert!(first.next_tick.is_empty());
    send(&handle, InspectorCommand::Resume);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !handle.poll(1).idle {
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    for _ in 0..50 {
        let batch = handle.poll(1);
        assert!(!batch.paused && batch.frames.is_empty());
    }
    assert_eq!(
        send(&handle, InspectorCommand::Pause)
            .frame
            .schedule
            .total_frames,
        1
    );
    assert_eq!(
        send(&handle, InspectorCommand::Step)
            .frame
            .schedule
            .total_frames,
        2
    );
    assert_eq!(handle.poll(1).frames.len(), 1);
    stop.store(true, Ordering::Release);
    drop(handle);
    thread.join().unwrap();
}

#[test]
fn fixed_driver_records_every_tick_before_first_poll() {
    use std::sync::atomic::AtomicUsize;
    let calls = Arc::new(AtomicUsize::new(0));
    let ticks = calls.clone();
    let mut world = World::new();
    let mut driver = Runtime::fixed(1000).start(&mut world);
    let mut update = Schedule::new(Update);
    update.add_system(
        system(move |_| {
            ticks.fetch_add(1, Ordering::Relaxed);
        })
        .always(),
    );
    let mut app = App::from_parts(world, vec![update]);
    let handle = driver.attach_inspector(false).unwrap();
    driver.run_until(&mut app, || calls.load(Ordering::Relaxed) == 4);
    let batch = handle.poll(0);
    assert!(!batch.paused && !batch.idle);
    assert_eq!(batch.budget, Some(Duration::from_millis(1)));
    assert_eq!(batch.frames.len(), 4);
    for (i, sample) in batch.frames.iter().enumerate() {
        assert_eq!(sample.tick.schedule.total_frames, i as u64 + 1);
        assert_eq!(sample.tick.expected, 1);
        assert!(sample.elapsed >= sample.tick.slowest);
    }
}
