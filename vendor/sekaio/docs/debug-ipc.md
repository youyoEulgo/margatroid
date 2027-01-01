# Debug IPC v1

Run `cargo run --example debug_ipc --features debug-ipc` on Unix. The example launches itself as a separate application. Its launcher reads a snapshot, steps, resumes, pauses and steps again. Standard input, output and error are not protocol channels.

## Integration

The launcher needs only `sekaio-debug-protocol`. Bind a single-use `Endpoint`, pass its `path()` directly to the trusted child, spawn the child, then call `endpoint.accept(timeout)`. Use the resulting `Client` from a worker, not a UI thread: `client.request(Command::Step)` blocks for the response. The endpoint creates a private temporary directory (mode 0700) and removes it and the socket path after the handshake. There is no network listener. This is local development tooling for mutually trusted processes, not a security boundary between processes running as the same user.

The composition enables the `sekaio-runtime/debug-ipc` feature, which includes `inspector`. After installing `Runtime` and before entering the loop, call `let connection = sekaio_runtime::debug::connect(app.driver_mut(), path, true)?;` with the path supplied by the launcher. The final argument starts the loop paused. The handshake is synchronous. Retain the connection through `app.run()` or `app.run_until(...)`. Call `connection.close()` afterwards to join the worker and retrieve its result. Dropping the guard shuts down the transport. The application never discovers endpoints automatically.

Without a connection, run the same app normally. Without `debug-ipc`, the facade has no protocol dependency, even with `inspector` enabled. Cargo features are additive: for a release without debugging, omit both features; release optimization alone does not disable them.

## Wire format

- Unix stream, one connection. Every message is a four-byte big-endian byte count followed by UTF-8 JSON. Valid body lengths are 1 through 8 MiB.
- Each peer first sends `{"version":1}` and checks the other peer's version. A mismatch closes the stream before any command is processed.
- Requests start at `{"id":1,"command":"snapshot"}`. IDs increase by one per connection. Commands: `snapshot`, `pause`, `step`, `resume`. Only one request is outstanding.
- Each control response is `{"id":1,"frame":...}`. The [owned frame schema](../crates/debug-protocol/src/lib.rs) includes the pause state, schedule and event counters, live entities with index and generation, resources, delivered values, pending type names, measured executions in nanoseconds and predicted slots. Fields use ordered name/value pairs. Pending count is the length of `pending`. Rust `TypeId` never crosses the socket. Field opt-in and command semantics follow the [inspector](inspector.md).
- For [tick history](inspector.md#tick-history), use `client.poll(after)`. The request is `{"id":2,"command":{"after":0}}`; the response is `{"id":2,"batch":{"paused":false,"idle":true,"budget_ns":null,"frames":[]}}` when caught up on an idle event-driven loop. Frames are ascending and strictly newer than `after`. Gaps can indicate eviction. A missing trace does not mean a tick was empty. IDs are shared with controls. Use `Server::serve_with_poll` for this extension; original v1 control-only peers cannot answer polls. Use matching runtime and editor builds.
- Optional `batch.flow` is a cumulative [event flow](inspector.md#event-flow) snapshot independent of `after`, not a delta. Each edge has `from_kind`, `from`, `relation`, `to`, `count`, `last` and nullable `task_id`. A conservative 512 KiB flow budget omits whole edges, never truncating type names. `dropped` includes omitted occurrences. Missing means unavailable, not zero activity.
- A poll can include `batch.tasks`, an optional [executor snapshot](inspector.md#async-task-observation) independent of `after`. Use `client.poll(u64::MAX)` for current state without transferring tick history. Absent on older peers or without instrumentation. No new command or handshake version is required.
- The worker waits up to eight seconds for a frame response. Socket I/O uses ten-second timeouts per blocking operation except while waiting for the first byte of the next command, so an idle paused client can remain attached. The listener timeout includes the handshake. `Endpoint::accept_until` also checks for cancellation while waiting.
- Invalid messages, oversize frames, broken connections and timeouts terminate the session. An accepted command may already have executed: do not replay a step automatically. Disconnect releases the pause through `InspectorHandle` drop. Stopping the application is separate from disconnecting.

This version has no Windows transport, reconnect, mutation of application data, or unsolicited push streaming.
