use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use sekaio_core::{App, Event, Schedule, World};
use sekaio_runtime::{FrameDriver, Runtime, RuntimeHandle, Startup, Update, WorldEventExt};

struct Notice;
impl Event for Notice {}

fn stop_from_thread(driver: &mut FrameDriver, app: &mut App, handle: RuntimeHandle) {
    let stopped = Arc::new(AtomicBool::new(false));
    let stop_signal = Arc::clone(&stopped);
    let (ready_tx, ready_rx) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        ready_rx.recv().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        stop_signal.store(true, Ordering::Release);
        handle.wake();
    });
    let start = Instant::now();
    driver.run_until(app, || {
        let _ = ready_tx.try_send(());
        stopped.load(Ordering::Acquire)
    });
    worker.join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn external_stop_wakes_event_driven_runtime_and_allows_event_ticks() {
    let mut world = World::new();
    let mut driver = Runtime::default().start(&mut world);
    let mut startup_schedule = Schedule::new(Startup);
    let handle = world.get_resource::<RuntimeHandle>().unwrap().clone();
    let sender = world.event_sender();
    let startup = Arc::new(AtomicUsize::new(0));
    let startup_calls = Arc::clone(&startup);
    startup_schedule.add_system(
        sekaio_core::system(move |_world: &mut World| {
            startup_calls.fetch_add(1, Ordering::Relaxed);
        })
        .always(),
    );

    let mut app = App::from_parts(world, vec![startup_schedule]);
    stop_from_thread(&mut driver, &mut app, handle.clone());

    assert_eq!(startup.load(Ordering::Relaxed), 1);
    handle.wake();
    sender.send_event(Notice);
    app.tick();
    assert_eq!(app.world().event_reader::<Notice>().len(), 1);
    driver.run_until(&mut app, || true);
    stop_from_thread(&mut driver, &mut app, handle);
    assert_eq!(startup.load(Ordering::Relaxed), 1);
}

#[test]
fn already_stopped_preserves_startup_and_runtime_for_both_modes() {
    for runtime in [Runtime::default(), Runtime::fixed(60)] {
        let mut world = World::new();
        let mut driver = runtime.start(&mut world);
        let mut startup_schedule = Schedule::new(Startup);
        let startup = Arc::new(AtomicUsize::new(0));
        let startup_calls = Arc::clone(&startup);
        startup_schedule.add_system(
            sekaio_core::system(move |_world: &mut World| {
                startup_calls.fetch_add(1, Ordering::Relaxed);
            })
            .always(),
        );

        let mut app = App::from_parts(world, vec![startup_schedule]);
        driver.run_until(&mut app, || true);

        assert_eq!(startup.load(Ordering::Relaxed), 0);
        app.world().get_resource::<RuntimeHandle>().unwrap().wake();
        driver.run_until(&mut app, || true);
        app.tick();
        assert_eq!(startup.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn fixed_frame_stops_after_original_frame_wait() {
    let mut world = World::new();
    let mut driver = Runtime::fixed(60).start(&mut world);
    let mut app = App::from_parts(world, vec![]);
    let handle = app.world().get_resource::<RuntimeHandle>().unwrap().clone();
    stop_from_thread(&mut driver, &mut app, handle);
    app.world().send_event(Notice);
    app.tick();
    assert_eq!(app.world().event_reader::<Notice>().len(), 1);
}

#[test]
fn event_driven_loop_delivers_startup_emissions_on_the_following_tick() {
    let mut world = World::new();
    let mut driver = Runtime::default().start(&mut world);
    let mut startup_schedule = Schedule::new(Startup);
    let stopped = Arc::new(AtomicBool::new(false));
    let stop_signal = Arc::clone(&stopped);
    let frames = Arc::new(AtomicUsize::new(0));
    let frame_count = Arc::clone(&frames);
    let mut update = Schedule::new(Update);
    update.add_system(
        sekaio_core::system(move |_: &mut World| {
            frame_count.fetch_add(1, Ordering::Relaxed);
        })
        .always(),
    );
    update.add_system(
        sekaio_core::system(move |world: &mut World| {
            if !world.event_reader::<Notice>().is_empty() {
                stop_signal.store(true, Ordering::Release);
            }
        })
        .on::<Notice>(),
    );
    startup_schedule.add_system(sekaio_core::system(|world| world.emit_event(Notice)).always());

    let mut app = App::from_parts(world, vec![startup_schedule, update]);
    driver.run_until(&mut app, || stopped.load(Ordering::Acquire));

    assert_eq!(frames.load(Ordering::Relaxed), 2);
    app.world().get_resource::<RuntimeHandle>().unwrap().wake();
}

#[cfg(feature = "inspector")]
#[test]
fn paused_driver_steps_once_and_rejects_duplicate_attachment() {
    use sekaio_runtime::{InspectorCommand, InspectorError};
    let mut world = World::new();
    let mut driver = Runtime::default().start(&mut world);
    let inspector = driver.attach_inspector(true).unwrap();
    assert!(matches!(
        driver.attach_inspector(false),
        Err(InspectorError::AlreadyAttached)
    ));
    let mut app = App::from_parts(world, vec![Schedule::new(Update)]);
    let reply = inspector.request(InspectorCommand::Step).unwrap();
    driver.run_until(&mut app, || !inspector.poll(0).frames.is_empty());
    assert!(reply.try_recv().unwrap().paused);
    assert_eq!(inspector.poll(0).frames.len(), 1);
}
