# Sekaio

A lightweight, event-driven ECS for Rust. You choose the order of the systems and when to advance the world.

- **One world.** Components belong to entities. Resources belong to the world.
- **One batch per tick.** Every listener sees the same events. Reading does not consume them.
- **One explicit order.** A matching system runs once per registration, not once per event.
- **One timing rule.** World changes are visible immediately. New events wait for the next tick.

There is no global registration, background executor or GUI in the default dependency. Start with a manual tick. Add a driver only if you want Sekaio to own the loop.

[Quick start](#quick-start) · [Architecture](docs/architecture.md) · [Warudoo GUI](docs/warudoo.md) · [CLI reference](docs/warudoo-cli.md)

## Quick start

From a checkout, run `cargo run --locked --example counter` (Rust 1.96 or newer). The [example](examples/counter.rs) updates a component on the first tick and prints `counter = 1` on the second.

To try it in your own project before publication, add just `sekaio`, adjusting the path to your checkout:

```toml
[dependencies]
sekaio = { path = "../sekaio" }
```

```rust
use sekaio::prelude::*;

#[derive(Event)]
struct Ping;

#[derive(Event)]
struct Pong;

#[system(on(Ping), emits(Pong))]
fn answer(world: &mut World) {
    for _ in world.event_reader::<Ping>() {
        world.emit_event(Pong);
    }
}

#[system(on(Pong))]
fn report(world: &mut World) {
    println!("replies: {}", world.event_reader::<Pong>().len());
}

fn main() {
    let mut step = Schedule::new("step");
    step.add_system(answer).add_system(report);
    let mut app = App::from_parts(World::new(), vec![step]);
    app.world().emit_event(Ping);
    app.world().emit_event(Ping);
    app.tick(); // answer runs once. Neither Pong is visible yet.
    app.tick(); // report runs once and prints "replies: 2".
}
```

`#[system]` declares a system. `add_system` registers it. `tick` runs it if its inputs match. The optional [`compose!`](docs/architecture.md#declarative-composition) macro writes this assembly for you.

## Choosing dependencies

Start with `use sekaio::prelude::*;`. The default `macros` feature provides
`#[derive(...)]`, `#[system]`, `#[async_task]` and `compose!`. Disable defaults
for handwritten traits and `system(...)`. `sekaio::runtime` includes standard
phases and wake handles; manual ticks need no driver. Enable `sekaio`'s `async`
feature for `sekaio::executor::{AsyncRuntimeHandle, Reply}` (Tokio sync only).
Neither feature installs a runtime. Only the composition needs the implementations.

## Choose how time advances

| Driver | Behavior | Typical use |
| --- | --- | --- |
| `app.tick()` | Runs one tick and returns control to the caller. | Tests or an existing host loop |
| `Runtime::default()` + `app.run()` | Runs an initial tick, then sleeps when the event queue is empty. | Applications that wait for input |
| `Runtime::fixed(60)` + `app.run()` | Drives ticks at a configured rate, even without events. | Simulations and continuous updates |

For automatic ticks, add `sekaio-runtime` from `crates/runtime` and use `runtime { Runtime::default() }` or `runtime { Runtime::fixed(60) }` in `compose!`. Call `run()` on the resulting host, not a bare `App`. An `always` system runs whenever its schedule runs; it does not wake a sleeping runtime. Use `RuntimeEventSender` to send events from another thread and wake the loop.

## Add a background task only when needed

The [request and reply example](crates/workspace-check/examples/request_reply.rs) asks the World for a value and returns it directly to the waiting task. The World does not wait on the task. Run `cargo run --locked -p sekaio-workspace-check --example request_reply` from this checkout. The optional executor enables Tokio tasks, channels and timers. Applications that use Tokio networking, files or processes enable those features on their own Tokio dependency.

## Explore and debug with Warudoo

Warudoo is an optional workbench and CLI for Sekaio projects. Your application does not depend on it. From this repository, open the workbench or query the same workspace from a terminal:

```sh
cargo warudoo
cargo warudoo list systems --json
cargo warudoo graph events
cargo warudoo check
```

- **Architecture** shows dependencies between workspace packages and reports policy violations.
- **Event Graph** shows which systems declare that they consume or emit an event. Use Live for observed activity or Overlay to compare the two.
- **Runtime** shows what actually ran, how long it took, and what the pending queue suggests will run next. Pause, step one tick, or inspect a past frame without stopping live capture.

For a CLI-only installation without GPUI, run `cargo install --locked --path crates/warudoo --no-default-features`. The [CLI guide](docs/warudoo-cli.md) covers scaffolding, reviewing source changes, controlling a running app, and exporting profiles.

### Try frame inspection

```sh
# Inspect and step a paused app from another thread.
cargo run --locked --example inspector --features inspector

# Control a separate application process over a local Unix socket.
cargo run --locked --example debug_ipc --features debug-ipc
```

The `inspector` feature enables frame inspection and timing. `debug-ipc` includes `inspector` and adds the Unix transport. Neither is enabled by default. Enable `debug-ipc` on `sekaio-runtime`. Add `sekaio-async-runtime` to the composition for the optional Tokio executor.

## Documentation

| Topic | Guide |
| --- | --- |
| Define data, events, systems, schedules, and async tasks | [Authoring](docs/architecture.md#authoring) · [Macro checks](docs/contracts.md) |
| Organize a multi-package application | [Package roles](docs/architecture.md#business-package-roles) · [Workspace policy](docs/workspace-policy.md) |
| Understand what the tools can infer from Rust source | [Source discovery](docs/discovery.md) |
| Inspect frames and connect a debugger | [Frame inspector](docs/inspector.md) · [Debug IPC](docs/debug-ipc.md) |

[Release checks for maintainers](docs/release.md)

## License

[MIT](LICENSE)
