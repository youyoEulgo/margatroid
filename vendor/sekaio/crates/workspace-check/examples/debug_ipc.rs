//! Run `cargo run --example debug_ipc --features debug-ipc` on Unix.
#[cfg(not(unix))]
fn main() {
    eprintln!("This example requires Unix domain sockets.");
}

#[cfg(unix)]
fn main() -> std::io::Result<()> {
    use sekaio_runtime::debug::protocol::{Command, Endpoint};
    use std::{env, io, process, time::Duration};
    if let Some(path) = env::args_os()
        .nth(1)
        .or_else(|| env::var_os("SEKAIO_DEBUG_SOCKET"))
    {
        return application(path.as_ref());
    }
    let endpoint = Endpoint::bind()?;
    let mut child = process::Command::new(env::current_exe()?)
        .arg(endpoint.path())
        .spawn()?;
    let inspect = || -> io::Result<()> {
        let mut client = endpoint.accept(Duration::from_secs(5))?;
        for command in [
            Command::Snapshot,
            Command::Step,
            Command::Resume,
            Command::Pause,
            Command::Step,
        ] {
            let frame = client.request(command)?;
            println!(
                "{command:?}: frame={} paused={} executed={} next={}",
                frame.total_frames,
                frame.paused,
                frame.executed.len(),
                frame.next_tick.len()
            );
        }
        Ok(())
    };
    let result = inspect();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    if !status.success() {
        return Err(io::Error::other(status.to_string()));
    }
    Ok(())
}

#[cfg(unix)]
fn application(path: &std::path::Path) -> std::io::Result<()> {
    use sekaio::prelude::*;
    use sekaio_runtime::debug;
    #[derive(Resource)]
    struct Simulation(#[sekaio(inspect)] u32);
    #[derive(Event)]
    struct Move(#[sekaio(inspect)] u32);
    #[derive(Event)]
    struct Collision;
    #[derive(Event)]
    struct ScoreChanged;

    #[system(always, resources_mut(Simulation), emits(Move))]
    fn read_input(world: &mut World) {
        let tick = world.get_resource_mut::<Simulation>().unwrap();
        tick.0 = tick.0.wrapping_add(1);
        let n = tick.0;
        for i in 0..1 + (n % 13 * 7 % 13 + n / 11) % 8 {
            world.emit_event(Move(i));
        }
    }
    #[system(on(Move), emits(Collision))]
    fn move_players(world: &mut World) {
        for _ in 0..world.event_reader::<Move>().len() / 2 {
            world.emit_event(Collision);
        }
    }
    #[system(on(Collision), emits(ScoreChanged))]
    fn resolve_hits(world: &mut World) {
        world.emit_event(ScoreChanged);
    }
    #[system(on(ScoreChanged))]
    fn update_hud(_: &mut World) {}

    compose! { pub Demo { runtime {Runtime::fixed(30)} resources {Simulation(0)} schedules {Update {read_input,move_players,resolve_hits,update_hud}} } }
    let mut app = Demo::build();
    for _ in 0..8 {
        app.world_mut().spawn();
    }
    let connection = debug::connect(
        app.driver_mut(),
        path,
        std::env::var_os("SEKAIO_DEMO_RUN").is_none(),
    )?;
    // This demo exits when its launcher disconnects. Ordinary applications can keep running.
    app.run_until(|| connection.is_finished());
    connection.close()
}
