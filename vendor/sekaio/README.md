# Sekaio

An event-driven entity-component-system framework for Rust.

In Sekaio, you decide which systems run, in what order, and which events activate them. Every system in a tick sees the same batch of events. If one system emits an event, another system can react to it **on the next tick**, even if it runs later in the same schedule.

[Quick start](#quick-start) · [Architecture](docs/architecture.md) · [Warudoo GUI](docs/warudoo.md) · [CLI reference](docs/warudoo-cli.md)

## Quick start

With a recent stable Rust toolchain, run the [counter example](examples/counter.rs) from the repository root:

```sh
cargo run --locked --example counter
```

It prints `counter = 1`. The first tick delivers `Increment`, updates a component, and queues `Changed`. The second tick delivers `Changed` to the reporting system.

To use this checkout from another Rust project, add a local dependency. Adjust the path relative to your `Cargo.toml`:

```toml
[dependencies]
sekaio = { path = "../sekaio" }
sekaio-runtime = { path = "../sekaio/crates/runtime" } # composition only
```

### A two-tick application

This example starts with an empty queue. `Startup` emits an event once, and `Update` handles it on the following tick.

```rust
use sekaio::prelude::*;

#[derive(Event)]
struct Greeting(&'static str);

#[system(always, emits(Greeting))]
fn greet(world: &mut World) {
    world.emit_event(Greeting("Hello from Sekaio!"));
}

#[system(on(Greeting))]
fn display(world: &mut World) {
    for message in world.event_reader::<Greeting>() {
        println!("{}", message.0);
    }
}

compose! {
    pub Greetings {
        runtime { Runtime::default() }
        schedules { Startup { greet } Update { display } }
    }
}

fn main() {
    let mut app = Greetings::build();
    app.tick(); // Queues Greeting. Nothing is printed yet.
    app.tick(); // Prints: Hello from Sekaio!
}
```

`#[system]` declares a system's contract. `add_system` registers it. You can also use [`compose!`](docs/architecture.md#declarative-composition) to put runtime settings, resources, schedules, and system order in one Rust declaration.

## Choose how time advances

| Driver | Behavior | Typical use |
| --- | --- | --- |
| `app.tick()` | Runs one tick and returns control to the caller. | Tests or an existing host loop |
| `Runtime::default()` + `app.run()` | Runs an initial tick, then sleeps when the event queue is empty. | Applications that wait for input |
| `Runtime::fixed(60)` + `app.run()` | Drives ticks at a configured rate, even without events. | Simulations and continuous updates |

Select the runtime in `compose!`. For the two automatic modes, replace the manual `tick()` calls above with `app.run()`. An `always` system runs whenever its schedule runs; it does not wake a sleeping runtime. Use `RuntimeEventSender` to send events from another thread and wake the loop.

## Explore and debug with Warudoo

Warudoo is an optional workbench and CLI for Sekaio projects. Your application does not depend on it. From this repository, open the workbench or query the same workspace from a terminal:

```sh
cargo warudoo
cargo warudoo list systems --json
cargo warudoo graph events
cargo warudoo check
```

- **Architecture** shows dependencies between workspace packages and reports policy violations.
- **Event Graph** shows which systems declare that they consume or emit an event. It describes source code, not observed execution.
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

## License

[MIT](LICENSE)
