# Sekaio architecture

## Dependency direction

`sekaio` is an untagged foundation containing ECS primitives, contracts and optional macro exports. It never pulls in a frame driver or executor, even when features unify. See the [workspace policy](workspace-policy.md).

| Domain | Core contracts available to business plugins | Implementation used by Compose |
| --- | --- | --- |
| Frame loop | `sekaio::runtime`: phases, wake handle, event sender, `WorldEventExt` | `sekaio-runtime`: `Runtime`, `FrameDriver`, optional inspector and Unix debug IPC |
| Async | `sekaio::executor` (`async` feature): submission handle, state, snapshot, `Reply` | `sekaio-async-runtime`: Tokio worker, admission and executor controller |

## Business package roles

Core packages define contracts. Plugins export systems or other implementations, not installation hooks. A composition selects plugins, supplies data and chooses the order of systems. App packages drive the resulting host and may call plugin APIs directly, for example to run a worker process. `compose!` is the recommended assembly path, not a requirement. These are Cargo dependency rules, not a Rust sandbox: handwritten assembly remains possible.

## Runtime installation

The host owns the controller, driver and ECS `App`, in that drop order. Only the runtime handles are inserted into the World. `Runtime::start(&mut world)` creates the driver; `AsyncRuntime::start()` returns a submission handle and controller. `Schedule::new(label)` and `Schedule::add_system` construct detached schedules. `App::from_parts(world, schedules)` consumes them and freezes the plan. No mutable schedule is exposed by App.

A driven host provides `run`, `run_until` and `driver_mut`. An async host provides `begin_drain` and nonblocking `try_join`. Stop producers before draining, continue ticking while accepted tasks may need replies from the World, and process any final events. Dropping without a graceful drain cancels outstanding tasks. Business code cannot drain the executor through its handle.

## Declarative composition

`compose!` is an optional Rust syntax for a composition root, not a seventh ECS definition. It generates a host with `build() -> Self`, fallible `try_build()` and `build_with(world)` for prepared inputs. The host dereferences to the ECS App. Each call creates a fresh app; no tick, workspace scan, runtime configuration file or global registry is involved. For example, in a composition library with direct dependencies on the referenced libraries:

```rust
sekaio::compose! {
    pub GameClient {
        runtime { Runtime::fixed(60), AsyncRuntime, }
        resources { GameConfig::default(), }
        schedules {
            Startup {}
            PreUpdate {}
            Update { ::player_stats_plugin::handle_player_stats, }
            PostUpdate {}
            ::save_core::SaveGame { ::save_plugin::flush_save, }
        }
    }
}
```

Here `GameConfig` is a resource. `save_core` defines the public `SaveGame` label and its lifetime, `save_plugin` exports `flush_save`, and the composition chooses whether, where and in what order to register them. A dependency on Core alone does not register any schedule. Multiple compositions can mount the same label with different systems or omit it entirely. The four runtime-provided phases are infrastructure, not domain labels. See [executable examples](../crates/workspace-check/tests/compose.rs). The macro and [Compose Inspector](warudoo.md#compose-inspector) share a parser in `sekaio-syntax`.

- Sections are ordered: optional `runtime`, optional `resources`, required `schedules`. The frame driver is `Runtime::default()` or `Runtime::fixed(positive_integer)`. `AsyncRuntime` is optional and requires a direct `sekaio-async-runtime` dependency. Each can occur at most once. Resources are inserted in source order before starting the driver and executor. Add `sekaio-runtime` for the driver. Manual standard phases use `sekaio::runtime` directly.
- Resource entries are paths, constructor calls or struct literals with simple values. Use handwritten Rust assembly for control flow, arbitrary expressions or dynamic choices.
- With a frame driver, the four built-in schedules already exist, even when omitted. Use unqualified standard labels in execution order, then any custom labels. Without the driver, only the listed schedules are installed, in the written order. `once` versus `recurring` comes from the label, not the composition.
- Entries in each block are comma-separated Rust paths to systems, not calls. Repeated schedule or system paths within a composition are rejected syntactically. Different imports, aliases or qualified spellings may still denote the same Rust value. Rust checks types and visibility. Activation and next-tick delivery are unchanged.

## Event delivery

Each tick swaps the pending queue with an empty buffer before running any schedule. All systems in that tick see the same event batch. Events emitted after the swap are visible on the next tick, including emissions from startup systems and background tasks. Delivery preserves insertion order within each event type. The event-driven runtime runs an initial tick, then sleeps when no events are pending. Use `RuntimeEventSender` to wake a sleeping loop from another thread. Producers own timing; the queue only delivers events.

## Authoring

| Definition | Contract |
|---|---|
| `#[derive(Component)]`, `#[derive(Resource)]` | Entity-local or world-level data, `Send + Sync + 'static` |
| `#[derive(Event)]` | Listener expected by default; `#[sekaio(requires_listener = false)]` opts out |
| `#[derive(Schedule)]` | Unit struct with `#[sekaio(once)]` or `#[sekaio(recurring)]`. Registration order determines schedule order. |
| `#[system(on(A, B))]` | A synchronous `fn(&mut World)` becomes a system value. Either event activates it, at most once per schedule run. Only declared events can be read. |
| `#[system(always)]` | Runs on every execution of its schedule, without event read access. |
| `#[async_task]` | Keeps a callable async function and adds a same-named marker in the type namespace. The caller chooses when to spawn or await it. |

System declarations may also include `reads(C)`, `writes(C)`, `resources(R)`, `resources_mut(R)`, `emits(E)` and `spawns(task)`. Tasks accept the last two. These are type-checked declarations, not inferred access sets, permissions or evidence of execution. They must not be used to justify unsafe parallelism. See [counter](../examples/counter.rs) and [invalid definitions](contracts.md).

## Three kinds of evidence

1. **Definition**: `T::definition()` returns source coordinates, docs, kind and declared relations on demand. The separate [source index](discovery.md) finds unregistered declarations without a running app. Type names are diagnostic, not persistent IDs.
2. **Registration**: with `inspector`, `app.assembly()` records schedules, registered systems and their inputs in order, including already-consumed once schedules. Handwritten items may lack descriptors. `Inspect::inspect_fields` renders only fields explicitly marked `#[sekaio(inspect)]` or `#[sekaio(inspect_with = path)]`; the latter accepts `fn(&T) -> String`. No automatic value dump.
3. **Observation**: frame, queue and async counters describe runtime activity. The optional [frame inspector](inspector.md) exposes execution timings, event batches, predictions and local frame controls. A declared emission is not an observed event.

## Tool boundaries

[Warudoo](warudoo.md) is a standalone GPUI app that consumes workspace analysis. The framework does not depend on it. The [local debug protocol](debug-ipc.md) has no ECS dependencies. Its adapter lives in `sekaio-runtime` behind `debug-ipc`. The [workspace architecture checker](workspace-policy.md) runs as build tooling, not in ECS macros. Warudoo can launch a trusted debug target or accept an external Unix connection, read bounded tick history and World snapshots, and pause, step or resume the runtime. See [Runtime](warudoo.md#runtime) for launch modes.

Keep architectural material in `docs/`, public contracts in Rust doc comments and executable usage in `examples/` and tests. Do not maintain a parallel README/DESIGN pair in each crate.

## Local verification

```sh
cargo test --workspace --all-features
cargo test --workspace --no-default-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test -p cargo-warudoo generated_composition_runs -- --ignored
cargo run --example counter --features inspector
```

See [Build Release](warudoo.md#build-release-unix) for standalone App builds and the [MECS compatibility checklist](mecs-compatibility.md) before porting a consumer.

### Runtime smoke benchmark

```sh
cargo bench --locked --offline --bench runtime --no-default-features
cargo bench --locked --offline --bench runtime --no-default-features --features inspector
```

One local run (Rust 1.100.1, aarch64-apple-darwin), in ns/tick:

| Scenario | Active / registered | Events emitted per tick | No defaults | Inspector only |
| --- | ---: | ---: | ---: | ---: |
| Empty | 0 / 0 | 0 | 9.8 | 16.5 |
| Sparse | 1 / 64 | 1 | 64.9 | 111.1 |
| Dense | 64 / 64 | 1 | 1027.4 | 3161.3 |
| Batch | 1 / 64 | 256 | 4251.9 | 4904.9 |

Each case warms up for 100 ticks and measures 10,000, including emission, dispatch, event reads and resource updates. Frame counts, activation, deliveries and sums are checked outside the timed loop. These are single-run samples, not thresholds or a comparison with MECS. Repeat on the same idle machine before drawing conclusions. No async workload, frame capture, IPC or GUI rendering is measured.
