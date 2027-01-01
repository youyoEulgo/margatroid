use sekaio::prelude::*;

#[derive(Component)]
struct Counter(u32);

#[derive(Event)]
struct Increment(Entity);

#[derive(Event)]
struct Changed(u32);

/// Increment counters and notify listeners on the following frame.
#[system(on(Increment), writes(Counter), emits(Changed))]
fn increment(world: &mut World) {
    let ids: Vec<_> = world
        .event_reader::<Increment>()
        .into_iter()
        .map(|e| e.0)
        .collect();
    for id in ids {
        if let Some(counter) = world.get_component_mut::<Counter>(id) {
            counter.0 += 1;
            let value = counter.0;
            world.emit_event(Changed(value));
        }
    }
}

#[system(on(Changed))]
fn report(world: &mut World) {
    for changed in world.event_reader::<Changed>() {
        println!("counter = {}", changed.0);
    }
}

#[derive(Schedule)]
#[sekaio(recurring)]
struct Step;

compose! {
    pub Demo {
        schedules { Step { increment, report } }
    }
}

fn main() {
    let mut app = Demo::build();
    let id = app.world_mut().spawn();
    app.world_mut().insert_component(id, Counter(0));
    app.world().emit_event(Increment(id));
    #[cfg(feature = "inspector")]
    for schedule in &app.assembly().schedules {
        for system in &schedule.systems {
            println!("{}: {} <- {:?}", schedule.name, system.name, system.inputs);
        }
    }
    app.tick();
    app.tick();
}
