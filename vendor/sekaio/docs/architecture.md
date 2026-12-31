# Sekaio architecture

## Dependency direction

Applications depend on `sekaio`, the root facade. Its prelude exposes the normal authoring API.

```text
sekaio ─┬─ sekaio-runtime ────────┐
        ├─ sekaio-async-runtime ──┼─ sekaio-core
        ├─────────────────────────┘
        └─ sekaio-macros ── sekaio-syntax
                              ▲
sekaio-discovery ─────────────┘
```

- Core owns entities, components, resources, event delivery, scheduling and explicit App assembly. It does not depend on the frame loop, Tokio or proc macros.
- Runtime installs Startup (once), PreUpdate, Update and PostUpdate, and drives event-based or fixed-rate frames. `App::tick` can also be driven manually.
- Async runtime provides a Tokio executor, handles and replies. The default `async` feature exposes it; applications still install the executor explicitly. Tasks should exchange owned values and events, not hold a World borrow.
- Definition macros generate Rust trait implementations and descriptors. They do not scan a workspace, run tasks, install runtimes or infer a program from function bodies. Handwritten implementations remain supported.

## Business package roles

The [scaffolding conventions](warudoo.md#create-workspace-members) separate definitions from registration. In a domain, `core` defines public contracts and `plugin` exports behavior. The package role `plugin` is an architecture label, not an ECS definition or runtime object. In an application, `compose` selects systems and their schedules; `app` drives the resulting application. These pairs are defaults, not cardinality requirements. Registration uses ordinary Rust calls; no installation trait or dynamic registry is involved.

## Runtime installation

Call `Runtime::default().install(&mut app)` for event-driven execution or `Runtime::fixed(60).install(&mut app)` for fixed-rate execution. Either installs the four standard schedules before `add_system`. With the `async` feature, `AsyncRuntime::install(&mut app)` starts the optional executor. It can also be used independently. Each runtime can be installed only once and only before the first tick. Installation does not run a tick.

Migration: replace `app.add_plugin(RuntimePlugin::default())` and `app.add_plugin(AsyncRuntimePlugin)` with the calls above. Replace custom `#[plugin] impl Plugin` blocks with explicit assembly functions or direct registration. `Kind::Plugin`, `Assembly::plugins` and `SystemInfo::plugin` are removed; inspect system descriptors for source information instead. Runtime errors no longer include `Plugin` in variant names.

## Declarative composition

`compose!` is an optional Rust syntax for a composition root, not a seventh ECS definition. It generates a public unit type and an inherent `build() -> App` function. Each call creates a fresh app; no tick, workspace scan, runtime configuration file or global registry is involved. For example, in a composition library with direct dependencies on the referenced libraries:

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

Here `GameConfig` is a resource. `save_core` defines the public `SaveGame` label and its lifetime, `save_plugin` exports `flush_save`, and the composition chooses whether, where and in what order to register them. A dependency on Core alone does not register any schedule. Multiple compositions can mount the same label with different systems or omit it entirely. The four runtime-provided phases are infrastructure, not domain labels. See [executable examples](../tests/compose.rs). The macro and [Compose Inspector](warudoo.md#compose-inspector) share a parser in `sekaio-syntax`.

- Sections are ordered: optional `runtime`, optional `resources`, required `schedules`. The frame driver is `Runtime::default()` or `Runtime::fixed(positive_integer)`. `AsyncRuntime` is optional and requires the `async` feature. Each can occur at most once. The frame driver is installed first, then the executor, then resources in source order.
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

[Warudoo](warudoo.md) is a standalone GPUI app that consumes workspace analysis. Neither the facade nor core depends on it. The [local debug protocol](debug-ipc.md) has no ECS dependencies. Its adapter lives in the facade behind `debug-ipc`. The [workspace architecture checker](workspace-policy.md) runs as build tooling, not in ECS macros. Warudoo can launch a trusted debug target or accept an external Unix connection, read bounded tick history and World snapshots, and pause, step or resume the runtime. See [Runtime](warudoo.md#runtime) for launch modes.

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
