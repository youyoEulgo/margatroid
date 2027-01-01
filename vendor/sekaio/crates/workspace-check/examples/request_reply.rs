//! One World request, one direct reply. No second event or blocking system.
use sekaio::prelude::*;
use std::time::{Duration, Instant};

#[derive(Resource)]
struct Score(u32);

#[derive(Event)]
struct ReadScore(Reply<u32>);

#[system(on(ReadScore), resources(Score))]
fn read_score(world: &mut World) {
    let value = world.get_resource::<Score>().unwrap().0;
    for request in world.event_reader::<ReadScore>() {
        let _ = request.0.send(value);
    }
}

compose! {
    pub Demo {
        runtime { Runtime::default(), AsyncRuntime }
        resources { Score(42) }
        schedules { Update { read_score } }
    }
}

fn main() {
    let mut app = Demo::build();
    let events = app.world().event_emitter(); // The host ticks manually below.
    let (tx, rx) = std::sync::mpsc::channel();
    app.world()
        .get_resource::<AsyncRuntimeHandle>()
        .unwrap()
        .spawn(async move {
            let (reply, value) = Reply::channel();
            events.emit_event(ReadScore(reply));
            tx.send(value.await.unwrap()).unwrap();
        })
        .unwrap();

    // Stop accepting new tasks, but keep serving requests from accepted tasks.
    app.begin_drain();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !app.try_join().unwrap() {
        assert!(Instant::now() < deadline, "request timed out");
        app.tick();
        std::thread::sleep(Duration::from_millis(1));
    }
    let score = rx.try_recv().unwrap();
    assert_eq!(score, 42);
    println!("score = {score}");
}
