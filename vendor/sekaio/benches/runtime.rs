use sekaio::{system, App, Event, Resource, Schedule, World};
use std::{hint::black_box, time::Instant};

const SYSTEMS: usize = 64;
const WARMUP: u64 = 100;
const TICKS: u64 = 10_000;

struct Delta<const CHANNEL: usize>(u64);
impl<const CHANNEL: usize> Event for Delta<CHANNEL> {}

#[derive(Default)]
struct Totals {
    calls: u64,
    events: u64,
    sum: u64,
}
impl Resource for Totals {}

fn accumulate<const CHANNEL: usize>(world: &mut World) {
    let batch = world.event_reader::<Delta<CHANNEL>>();
    let count = batch.len() as u64;
    let sum = batch.into_iter().map(|delta| delta.0).sum::<u64>();
    let totals = world.get_resource_mut::<Totals>().unwrap();
    totals.calls += 1;
    totals.events += count;
    totals.sum += sum;
}

fn measure(name: &str, registered: usize, active: usize, batch: u64) {
    let mut world = World::new();
    world.insert_resource(Totals::default());
    let mut schedule = Schedule::new("update");
    // Keep the schedule size fixed for sparse and dense activation.
    for _ in 0..active {
        schedule.add_system(system(accumulate::<0>).on::<Delta<0>>());
    }
    for _ in active..registered {
        schedule.add_system(system(accumulate::<1>).on::<Delta<1>>());
    }

    let mut app = App::from_parts(world, vec![schedule]);
    let tick = |app: &mut App| {
        for value in 1..=batch {
            app.world().emit_event(Delta::<0>(black_box(value)));
        }
        black_box(app).tick();
    };
    for _ in 0..WARMUP {
        tick(&mut app);
    }
    let start = Instant::now();
    for _ in 0..TICKS {
        tick(&mut app);
    }
    let elapsed = start.elapsed();

    let snapshot = app.schedule_snapshot();
    assert_eq!(snapshot.total_frames, WARMUP + TICKS);
    assert_eq!(snapshot.registered_systems, registered);
    assert_eq!(snapshot.active_systems, active);
    let totals = black_box(app.world().get_resource::<Totals>().unwrap());
    let calls = (WARMUP + TICKS) * active as u64;
    assert_eq!(totals.calls, calls);
    assert_eq!(totals.events, calls * batch);
    assert_eq!(totals.sum, calls * batch * (batch + 1) / 2);
    println!(
        "{name}: {TICKS} ticks, {active}/{registered} active, {batch} emitted/tick, {:.1} ns/tick",
        elapsed.as_secs_f64() * 1e9 / TICKS as f64
    );
}

fn main() {
    measure("empty", 0, 0, 0);
    measure("sparse", SYSTEMS, 1, 1);
    measure("dense", SYSTEMS, SYSTEMS, 1);
    measure("batch", SYSTEMS, 1, 256);
}
