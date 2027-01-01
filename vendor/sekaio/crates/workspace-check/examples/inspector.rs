//! Run with `cargo run --example inspector --features inspector`.
use sekaio::prelude::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

#[derive(Resource)]
struct Counter(#[sekaio(inspect)] u32);

#[derive(Event)]
struct Increment;

#[system(on(Increment), resources_mut(Counter))]
fn increment(world: &mut World) {
    world.get_resource_mut::<Counter>().unwrap().0 += 1;
}

#[system(always, emits(Increment))]
fn initialize(world: &mut World) {
    world.emit_event(Increment);
}

fn main() {
    compose! { pub Demo { runtime {Runtime::default()} resources {Counter(0)} schedules {Startup {initialize} Update {increment}} } }
    let mut app = Demo::build();
    let inspector = app.driver_mut().attach_inspector(true).unwrap();
    let wake = app
        .world()
        .get_resource::<sekaio_runtime::RuntimeHandle>()
        .unwrap()
        .clone();
    let done = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&done);
    let runtime = std::thread::spawn(move || app.run_until(|| stop.load(Ordering::Acquire)));
    use sekaio_runtime::InspectorCommand::{Snapshot, Step};
    for command in [Snapshot, Step, Step] {
        let reply = inspector
            .request(command)
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        let frame = reply.frame;
        let counter = frame
            .resources
            .iter()
            .find(|v| v.name == Counter::definition().name)
            .unwrap();
        println!(
            "frame={} pending={} executed={} next={} count={}",
            frame.schedule.total_frames,
            frame.pending.len(),
            frame.executed.len(),
            frame.next_tick.len(),
            counter.fields[0].1
        );
    }
    done.store(true, Ordering::Release);
    wake.wake();
    runtime.join().unwrap();
}
