use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use app_runtime_plugin::{AppRunExt, RuntimePlugin, WorldEventExt};
use async_runtime_plugin::{
    AsyncRuntimeError, AsyncRuntimeHandle, AsyncRuntimePlugin, AsyncRuntimeSnapshot,
    AsyncRuntimeState, Reply,
};
use core_plugin::{App, Event, World};
use tokio::sync::oneshot;

struct Ready;
impl Event for Ready {}

#[test]
fn event_driven_loop_processes_events_while_an_async_task_is_pending() {
    let mut app = App::new();
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(AsyncRuntimePlugin);
    let stopped = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&stopped);
    app.add_system(
        RuntimePlugin::UPDATE,
        core_plugin::system(move |world: &mut World| {
            if !world.event_reader::<Ready>().is_empty() {
                seen.store(true, Ordering::Release);
            }
        })
        .on::<Ready>(),
    );
    let (release_tx, release_rx) = oneshot::channel();
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    let (started_tx, started_rx) = mpsc::sync_channel(1);
    let executor = app.world().get_resource::<AsyncRuntimeHandle>().unwrap();
    executor
        .spawn(async move {
            started_tx.send(()).unwrap();
            let _ = release_rx.await;
            let _ = done_tx.send(());
        })
        .unwrap();
    let sender = app.world().event_sender();
    let producer = std::thread::spawn(move || {
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        sender.send_event(Ready);
    });
    let started = Instant::now();
    app.run_until(|| stopped.load(Ordering::Acquire));
    assert!(started.elapsed() < Duration::from_secs(2));

    release_tx.send(()).unwrap();
    done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    producer.join().unwrap();
}

#[test]
fn snapshot_tracks_queued_and_active_work_across_drain() {
    let mut app = App::new();
    app.add_plugin(AsyncRuntimePlugin);
    let runtime = app
        .world_mut()
        .get_resource_mut::<AsyncRuntimeHandle>()
        .unwrap();
    let empty = AsyncRuntimeSnapshot {
        state: AsyncRuntimeState::Running,
        queued_tasks: 0,
        active_tasks: 0,
        submitted_tasks: 0,
        completed_tasks: 0,
        panicked_tasks: 0,
    };
    assert_eq!(runtime.snapshot(), empty);

    // Hold the single executor thread so it cannot dequeue the second task.
    let (started, ready) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    runtime
        .spawn(async move {
            started.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    runtime.spawn(async {}).unwrap();
    let busy = AsyncRuntimeSnapshot {
        queued_tasks: 1,
        active_tasks: 1,
        submitted_tasks: 2,
        ..empty
    };
    assert_eq!(runtime.snapshot(), busy);
    runtime.begin_drain();
    assert!(matches!(
        runtime.spawn(async {}),
        Err(AsyncRuntimeError::NotAccepting)
    ));
    assert_eq!(
        runtime.snapshot(),
        AsyncRuntimeSnapshot {
            state: AsyncRuntimeState::Draining,
            ..busy
        }
    );
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !runtime.try_join().unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(
        runtime.snapshot(),
        AsyncRuntimeSnapshot {
            state: AsyncRuntimeState::Closed,
            submitted_tasks: 2,
            completed_tasks: 2,
            ..empty
        }
    );
}

#[test]
fn drain_rejects_new_work_but_allows_world_replies_and_reaps_panics() {
    struct Ask(Reply<u32>);
    impl Event for Ask {}
    let mut app = App::new();
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(AsyncRuntimePlugin)
        .add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(|w: &mut World| {
                for ask in w.event_reader::<Ask>() {
                    ask.0.send(42).unwrap();
                    assert_eq!(ask.0.clone().send(43), Err(43));
                }
            })
            .on::<Ask>(),
        );
    let events = app.world().event_sender();
    let (done, rx) = mpsc::channel();
    let runtime = app
        .world_mut()
        .get_resource_mut::<AsyncRuntimeHandle>()
        .unwrap();
    assert_eq!(runtime.state(), AsyncRuntimeState::Running);
    runtime
        .spawn(async { panic!("supervised failure") })
        .unwrap();
    runtime
        .spawn(async move {
            let (tx, value) = Reply::channel();
            events.send_event(Ask(tx));
            done.send(value.await.unwrap()).unwrap();
        })
        .unwrap();
    runtime.begin_drain();
    assert_eq!(runtime.state(), AsyncRuntimeState::Draining);
    assert!(matches!(
        runtime.spawn(async {}),
        Err(AsyncRuntimeError::NotAccepting)
    ));
    let deadline = Instant::now() + Duration::from_secs(3);
    while !app
        .world_mut()
        .get_resource_mut::<AsyncRuntimeHandle>()
        .unwrap()
        .try_join()
        .unwrap()
    {
        assert!(Instant::now() < deadline);
        app.tick();
        std::thread::yield_now();
    }
    assert_eq!(rx.try_recv(), Ok(42));
    assert_eq!(
        app.world()
            .get_resource::<AsyncRuntimeHandle>()
            .unwrap()
            .snapshot(),
        AsyncRuntimeSnapshot {
            state: AsyncRuntimeState::Closed,
            queued_tasks: 0,
            active_tasks: 0,
            submitted_tasks: 2,
            completed_tasks: 1,
            panicked_tasks: 1,
        }
    );
}
