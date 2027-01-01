#![cfg(all(unix, feature = "debug-ipc"))]
use sekaio::prelude::*;
use sekaio_runtime::{
    debug::{
        self,
        protocol::{Command, Endpoint},
    },
    *,
};
use std::{
    path::Path,
    process,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

#[derive(Component)]
struct Position(#[sekaio(inspect)] i32, String);
#[derive(Event)]
struct UpdateRequested(#[sekaio(inspect)] i32);
#[derive(Resource)]
struct Count(#[sekaio(inspect)] usize);

#[test]
fn remote_application() {
    let Some(path) = std::env::var_os("SEKAIO_TEST_IPC") else {
        return;
    };
    let mut world = World::new();
    let ticks = Arc::new(AtomicUsize::new(0));
    let steps = ticks.clone();
    let mut driver = Runtime::default().start(&mut world);
    let mut update = Schedule::new(Update);
    update.add_system(
        system(move |w| {
            let n = steps.fetch_add(1, Ordering::Relaxed) + 1;
            w.get_resource_mut::<Count>().unwrap().0 = n;
            if n < 3 {
                w.emit_event(UpdateRequested(23));
            }
        })
        .on::<UpdateRequested>(),
    );
    world.insert_resource(Count(0));
    let id = world.spawn();
    world.insert_component(id, Position(17, "not exported".into()));
    world.emit_event(UpdateRequested(42));
    let mut app = App::from_parts(world, vec![update]);
    let connection = debug::connect(&mut driver, Path::new(&path), true).unwrap();
    driver.run_until(&mut app, || ticks.load(Ordering::Relaxed) >= 3);
    assert_eq!(
        app.world().get_component::<Position>(id).unwrap().1,
        "not exported"
    );
    connection.close().unwrap();
}

struct Child(process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn step_in_another_process_and_disconnect_while_paused() {
    let endpoint = Endpoint::bind().unwrap();
    let path = endpoint.path().to_owned();
    let mut child = Child(
        process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "remote_application"])
            .env("SEKAIO_TEST_IPC", &path)
            .spawn()
            .unwrap(),
    );
    let mut client = endpoint.accept(Duration::from_secs(5)).unwrap();
    assert!(!path.exists());
    let initial = client.poll(0).unwrap();
    assert!(initial.paused && initial.frames.is_empty());
    assert_eq!(initial.budget_ns, None);
    let before = client.request(Command::Snapshot).unwrap();
    assert!(before.paused);
    assert_eq!(before.total_frames, 0);
    assert_eq!(
        before.entities[0].components[0].fields,
        [("0".into(), "17".into())]
    );
    assert_eq!(before.pending.len(), 1);
    let one = client.request(Command::Step).unwrap();
    assert_eq!(one.total_frames, 1);
    assert_eq!(one.executed[0].system, before.next_tick[0]);
    assert_eq!(one.delivered[0].fields[0].1, "42");
    assert_eq!(one.total_enqueued, 2);
    assert_eq!(one.total_delivered, 1);
    assert!(one
        .resources
        .iter()
        .any(|v| v.name.ends_with("::Count") && v.fields[0].1 == "1"));
    let two = client.request(Command::Step).unwrap();
    assert_eq!(two.total_frames, 2);
    assert!(two.paused);
    assert_eq!(two.delivered[0].fields[0].1, "23");
    let history = client.poll(0).unwrap();
    assert!(history.paused);
    assert_eq!(history.frames.len(), 2);
    for (sample, snapshot) in history.frames.iter().zip([&one, &two]) {
        assert_eq!(sample.frame, snapshot.total_frames);
        assert_eq!(
            (sample.events, sample.event_types, sample.entities),
            (1, 1, 1)
        );
        assert_eq!(
            (sample.pending, sample.pending_types, sample.expected),
            (1, 1, 1)
        );
        assert_eq!((sample.systems, sample.registered), (1, 1));
        assert!(sample.elapsed_ns >= sample.slowest_ns);
        let trace = sample.trace.as_ref().unwrap();
        assert_eq!(trace.executed, snapshot.executed);
        assert_eq!(trace.next_tick, snapshot.next_tick);
        assert_eq!(trace.delivered, snapshot.delivered);
        assert_eq!(trace.pending, snapshot.pending);
    }
    assert_eq!(client.poll(1).unwrap().frames.len(), 1);
    assert!(client.poll(2).unwrap().frames.is_empty());
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "paused child did not resume");
        std::thread::sleep(Duration::from_millis(5));
    }
}
