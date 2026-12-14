use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use app_runtime_plugin::{AppRunExt, RuntimePlugin, WorldEventExt};
use async_runtime_plugin::{AsyncRuntimeHandle, AsyncRuntimePlugin};
use closure_plugin::{ClosureEvent, ClosureSystem};
use core_plugin::{App, Event, World};
use tokio::sync::oneshot;

struct Ready;
impl Event for Ready {}

#[test]
fn event_driven_loop_processes_events_while_an_async_task_is_pending() {
    let mut app = App::new();
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(AsyncRuntimePlugin)
        .add_system(RuntimePlugin::PRE_UPDATE, ClosureSystem);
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
    app.world().send_event(ClosureEvent::new(move |world| {
        let executor = world.get_resource::<AsyncRuntimeHandle>().unwrap();
        executor.spawn(async move {
            started_tx.send(()).unwrap();
            let _ = release_rx.await;
            let _ = done_tx.send(());
        });
    }));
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
