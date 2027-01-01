# Frame inspector

Run `cargo run --example inspector --features inspector` for a paused, event-driven app controlled from a second thread. The inspector is a local API. It does not open a socket or install a debugger service. For a separately launched application, see the optional [debug IPC adapter](debug-ipc.md).

## Inspecting a frame

`app.inspect_frame()` returns an owned `FrameInspection`. Call it between ticks; it does not advance the simulation or remove queued events. It works without a frame driver. `app.assembly()` describes registrations, including systems that did not run. The snapshot describes the last tick and the current state, which may have changed since that tick.

- `entities` includes live IDs with generations and attached components. `resources` includes values currently stored in the world. The host keeps both controllers outside the World.
- Concrete derived types render only fields marked `#[sekaio(inspect)]` or `#[sekaio(inspect_with = path)]`. Unmarked values still have a type name. For generic types and manual `Inspect` implementations, register each concrete type with `app.world_mut().inspect_type::<MyType<u32>>()`. Renderers run on the app thread outside the queue lock. Keep them fast, side-effect free and free of secrets, including nested Debug output.
- `delivered` contains the current event batch grouped by type. `pending` preserves queue order and exposes types, not payloads. The entire pending batch is due on the next tick.
- `executed` contains completed top-level system calls in order, with elapsed wall time, schedule name and registration index. The World snapshot contains only the latest tick.
- `next_tick` predicts the systems activated by the sampled queue. It is not a guarantee: new events can arrive, and an idle event-driven loop sleeps rather than ticking. One-shot schedules disappear from predictions after their first run.

## Tick history

With a handle attached, both drivers and Step record each completed tick. `handle.poll(after)` returns `InspectorBatch` with driver state, an optional fixed-rate budget and up to 600 retained records with frame numbers strictly greater than `after`. Pass zero to start, then the last received number. The call reads the buffer without waking the driver or inspecting the World. Before tick one there is no sample; request a snapshot for the initial prediction. Manual ticks outside the driver are not sampled.

Each record includes wall time around the full `App::tick()`, counts, the slowest system duration and optionally a trace of deliveries, executions, pending names and predicted slots. The driver retains at most 120 traces and charges each up to a conservative 56 KiB estimate including escaped strings; oversized traces fall back to metrics. Tracing can invoke exposed **event** field renderers every tick. Component and resource fields are only rendered on explicit snapshot or control requests. No historical World copies are stored.

## Controlling a running loop

On a driven host call `app.driver_mut().attach_inspector(true)` to start paused or `false` to start running. Drive `app.run()` or `app.run_until(...)` on the application thread. Send commands via the returned `InspectorHandle` from another thread. The request queue holds 16 entries; `request` does not block and returns a receiver per accepted command. Use `recv_timeout` to avoid waiting indefinitely on stopped or busy applications. Dropping the reply receiver does not cancel the command.

| Command | Reply boundary |
| --- | --- |
| `Snapshot` | Current frame, no change to pause state |
| `Pause` | Between ticks, never in the middle of a system |
| `Step` | Exactly one ordinary tick, then paused, even if the queue was empty |
| `Resume` | Running, before the next automatic tick |

The loop services commands even while sleeping. Pausing stops the frame loop, not background tasks, event producers or manual `App::tick()` calls. Dropping the handle wakes the loop and releases the pause after queued requests are processed. An external stop predicate still needs a wake when the runtime is asleep.

Without the feature, inspection storage, timing, field hooks and the command channel are compiled out. With it, assembly and the last execution trace are retained even without a connected client. Full snapshots are materialized only on request.

## Async task observation

Enable `sekaio-async-runtime/inspector` alongside `sekaio-runtime/inspector` (or `debug-ipc`) in development. The temporary Play host opts in for a composition with an async executor. Install its `AsyncRuntimeHandle` as a World resource. A frame boundary or snapshot publishes a thread-safe accounting reader. `InspectorHandle::poll` samples it without touching the World, advancing a frame or waking the driver. `tasks: None` means unavailable, not zero tasks.

The built-in executor tracks futures submitted directly through `AsyncRuntimeHandle::spawn` or `spawn_named("static label", future)`, not nested Tokio tasks, foreign threads, operating-system processes or individual network requests inside a server future. Use descriptive static labels without sensitive data. Otherwise a shortened Rust future type name is used. Futures, arguments and return values are not serialized.

The inspector retains up to 192 recently changing live records and 64 recent terminal records; names are capped at 120 characters. IDs identify submissions within the executor. Time is monotonic in nanoseconds from executor startup. `elapsed_ns` includes queue and wait time; `busy_ns` measures poll wall time including blocking work, not CPU time. The queued/active split is first poll and the terminal transition is observed at future completion or drop. These boundaries differ from the admission/JoinSet counters in `AsyncRuntimeHandle::snapshot()`. A pause does not stop these clocks. Tracking is compiled out without the executor inspector feature.

## Event flow

With the inspector feature, `InspectorHandle::poll` provides a world-local aggregate of up to 512 distinct edges. `emits` counts queued events, `on` counts matching input occurrences at system execution (not calls or reads), and `spawns` counts accepted submissions to the tracked executor. Counts saturate. `last` is a local sequence number, not a timestamp. `task_id` identifies the last emitting task or newly submitted child. Additional occurrences for untracked edges contribute to `dropped`. No event values are recorded by this observer.

Attribution covers synchronous system execution and each poll of a tracked future, including after a yield. Work on other threads, independently spawned futures and callbacks outside that scope may appear as `External`. The graph cannot pair an individual send with a specific delivery. The cumulative snapshot can change between ticks and while the frame driver is paused. Polling neither drains events nor steps the world.
