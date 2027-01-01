# Warudoo CLI

Use `cargo warudoo discover --json` for the raw [static source index](discovery.md), including partial results on diagnostic failure.

Run `cargo warudoo --help` for the command list. With the default features, omitting the command opens [the workbench](warudoo.md). The CLI does not open the editor; a launched application can open its own windows. Both front ends use `warudoo_core` in the `cargo-warudoo` package. The GUI Inspector is read-only. Existing CLI edit commands remain available for explicit scripted changes. You can build the CLI without GPUI or display support:

```sh
# From the framework repository, install for use in other workspaces:
cargo install --locked --path crates/warudoo --no-default-features
# Or build locally without installing:
cargo build --locked -p cargo-warudoo --no-default-features
target/debug/cargo-warudoo check --json
```

The repository's `cargo warudoo` alias uses the default build. From a business workspace use an installed command, or invoke the binary by path. Use `--manifest-path PATH` for a different Cargo manifest or its directory. Flags and arguments are UTF-8.

## Output and writes

- `--json` prints one JSON value on stdout, or one per line for `listen` and `watch`. Command errors go to stderr and exit nonzero. Cargo and the launched application can also log to stderr. `check` prints the diagnostics report on stdout even when diagnostics cause a nonzero exit. It is not `cargo check`.
- **Existing package scaffolds** (`new-application`, `new-domain`, `new-core`, `new-plugin`, `new-app`, `new-compose`, `new-lib`, `new-foundation`) still create packages by default. Add `--dry-run` or `--diff` to see proposed file contents and manifest changes without creating anything. See [templates](warudoo.md#create-workspace-members).
- **All other source edits** preview by default. Repeat with `--apply` to write. `--diff` and `--dry-run` request a preview and cannot be combined with `--apply`. Plans show the file, whether it changed, whether the operation applied, and the diff. Multiple files are grouped under `changes`. Each invocation reads current files and replans, not a previously saved patch. Review again if anything has changed. Do not edit concurrently. Check the actual diff and build after applying.
- Runtime commands are live operations, not source edits. `run` requires `--trusted` to build or execute. A `profile --export PATH` capture creates a new JSON file and refuses to overwrite one.

## Explore saved source

```sh
cargo warudoo workspace --json
cargo warudoo check
cargo warudoo graph
cargo warudoo graph events --package motion --json
cargo warudoo dependencies motion
cargo warudoo list systems --json
cargo warudoo inspect motion::advance
cargo warudoo usages motion::advance
cargo warudoo compose list
cargo warudoo entry list
```

`list` also accepts `packages`, `components`, `resources`, `events`, `schedules`, `tasks`, `compositions`, `entries` and `definitions`. Use the exact `selector` from a JSON definition row to disambiguate names across targets. `--package` scopes a query, except `check` which covers the entire workspace. Graph edges are static declarations, not a record of execution. `graph events --json` retains declared spellings in `types`. In a connected session use `flow --json` for observed edges, counts and omissions (or `null` without flow support). Dependency edges describe workspace members. `usages` reports recognized contracts, registrations and resource initializers; it does not resolve arbitrary Rust code.

### Project search and event focus

```sh
cargo warudoo search t:System on:Increment
cargo warudoo search t:Compose --json
cargo warudoo trace Increment --upstream 2 --downstream 1
# With a connected Unix session using the same manifest:
cargo warudoo trace Increment --mode live --json
cargo warudoo graph events --mode overlay --json
```

`search` uses the Project panel’s case-insensitive AND filters, including `name:`, `c:` (package), `t:` (kind), `r:` (role), `source:`, `target:`, `on:`, `emits:`, `spawns:`, `reads:`, `writes:`, `resources:` and `resources_mut:`. Results include declarations, compositions and native entries.

`trace` accepts a saved Event, System or AsyncTask symbol as for `inspect`. Only the starting symbol is scoped by `--package`. It walks producers and consumers separately, then shows edges between selected nodes. Each direction defaults to unlimited hops; use 0 to disable that walk. `focus` is a node ID within the returned JSON, not a persistent identifier.

`trace` and `graph events` default to `--mode static`. `live` includes only observed links, while `overlay` combines observed and declared links using the [Event Graph matching rules](warudoo.md). Both require an active session. A missing live focus is an error, not a fallback to the whole graph. `dropped` covers the entire capture. Edges retain declared `types`, concrete `observed` records, cumulative `count` and latest sequence `last`. These are not per-request traces: a path does not prove that two events belong to one request, and channel replies are not inferred.

## Assemble an application

Example in a fresh business workspace with `sekaio` in `[workspace.dependencies]` and dependencies cached for offline builds:

```sh
cargo warudoo new-application demo --dry-run
cargo warudoo new-application demo
cargo warudoo new-core physics
cargo warudoo new-plugin motion
cargo warudoo new-schedule Physics --package physics --recurring --apply
cargo warudoo new-system advance --package motion --apply
cargo warudoo compose mount-schedule Demo physics::Physics --apply
cargo warudoo compose inspect Demo
cargo warudoo compose mount-system Demo ::physics::Physics motion::advance --diff
cargo warudoo compose mount-system Demo ::physics::Physics motion::advance --apply
cargo warudoo compose runtime Demo --fixed 60 --apply
cargo warudoo entry inspect demo_app
cargo check --workspace
```

`mount-schedule` and `mount-system` resolve a declaration as in the GUI, including proposing missing Cargo dependencies. If the source write fails after a manifest change, Warudoo attempts to roll the manifest back. Use the actual written label from `compose inspect`, including leading `::`. `add-schedule` and `add-system` instead accept literal Rust paths already in scope; syntax checks do not prove that those names resolve. Removing a registration does not automatically delete dependencies. Schedule/system moves use 1-based final positions or `up` / `down`.

Other examples, all previews:

```sh
cargo warudoo new-component Velocity --package physics --fields 'x: f32, y: f32'
cargo warudoo new-event Hit --package physics
cargo warudoo new-resource Speed --package physics
cargo warudoo new-async-task calculate --package motion
cargo warudoo edit-schedule Physics --package physics --once
cargo warudoo edit-macro advance --package motion --macro 'always'
cargo warudoo add-dependency physics --package motion
cargo warudoo new-builder Alternate --package demo_compose --copy Demo
cargo warudoo compose add-resource Demo 'physics::Speed'
cargo warudoo entry new server --package demo_app
```

`edit-fields` replaces **all** fields, one complete `--field 'pub x: f32'` per row, or `--clear`. `edit-macro` replaces the entire contract, not the function body. `new-module` creates an inline Foundation module. `new-builder` creates a Compose declaration in a package; `new-compose` creates a package. Use `entry set TARGET BUILDER --runtime` for a continuous native entry when the dependencies support it, or `--tick` for one tick. See `--help` for resource ordering, metadata, dependency aliases and executor settings.

## Build Release (Unix)

Use the App binary name from `entry list`. Add `--package APP` to disambiguate. Without `--trusted`, this only previews the selection; it does not check compiled features or produce a file.

```sh
cargo warudoo build demo_app --release
# For a new workspace without Cargo.lock, with dependencies already cached:
cargo generate-lockfile --offline
# Build the verified copy, or export directly to a new file:
cargo warudoo build demo_app --release --trusted --json
cargo warudoo build demo_app --release --trusted --export ./demo
```

Relative export paths start at the caller's current directory. `--json` reports `built: false` for a preview and `built: true` with `artifact` on success. A failed verification returns a nonzero exit status. Do not infer success from files left by Cargo. If the lockfile is stale, review and update it separately. To investigate unified features, run `cargo tree --locked --offline -p demo_app -e features` with any required binary features enabled. See [Build Release](warudoo.md#build-release-unix) for the trust boundary and output paths.

## Control a running application (Unix)

Start a single foreground owner. First review the mode, then explicitly trust the build. This is **not a sandbox**. For a supported entry, the temporary debug host runs the selected composition continuously, **not the original main**. Native entries must already use `SEKAIO_DEBUG_SOCKET` to connect. See [launch modes](warudoo.md#runtime).

```sh
# Terminal 1, in the example workspace
cargo warudoo run demo_app
cargo warudoo run demo_app --trusted
```

Alternatively, use an optional [workspace launch profile](warudoo.md#launch-profiles-unix) instead of `run demo_app`. Create, duplicate, rename, set the default or delete profiles using **Manage Profiles…** in the GUI target selector or edit `Warudoo.toml` directly. `launches` is read-only. IDs are independent of Cargo targets and cannot be combined with `--package`. The `profile` command below captures performance data; it does not launch anything.

```sh
cargo warudoo launches --json
cargo warudoo run --launch desktop             # preview only
cargo warudoo run --launch desktop --trusted   # prepare and run
```

After the connected message, use the same manifest and temporary directory in a second terminal:

```sh
cargo warudoo status --json
cargo warudoo pause
cargo warudoo step 3
cargo warudoo frame --json
cargo warudoo frame next
cargo warudoo stats --last 120
cargo warudoo entities
cargo warudoo flow --json   # cumulative across ticks; does not advance the app
cargo warudoo tasks --json  # live executor, not static `list tasks`; null if unavailable
cargo warudoo resources
cargo warudoo resume
cargo warudoo watch --metric events --frames 30
cargo warudoo profile --frames 120 --sort time --export capture.json
cargo warudoo stop
```

- `step [N]` runs 1–600 ordinary ticks and stays paused. If a request fails or times out, check `status` rather than retrying a step blindly. `idle` means waiting for events, not paused.
- `frame` requests the World snapshot; `frame N` reads a retained tick, not a historical World. `frame next` predicts from the current queue. `entity INDEX:GENERATION` checks identity; `resource NAME` accepts a unique short name or a qualified name. Only opted-in fields are exposed.
- `stats` summarizes retained data including mean and p95 tick times. `watch` and `profile` start with **new** ticks. Use `--duration 30s` instead of `--frames N` for a timed capture. Frame-count captures stop with an error if paused or after `--timeout 10s` without progress. Use plain `watch` to follow across pauses. Watch metrics: `events`, `types`, `systems`, `tick`, `entities`, `activity`, `slowest`. Unknown forecasts are `null` in JSON. Times are nanoseconds unless labeled otherwise.
- Profiles retain up to 100,000 summaries, count gaps, and aggregate measured calls by schedule, slot and system. `traced_frames` indicates coverage: missing traces cannot contribute system timings. The application retains [600 summaries and up to 120 traces](inspector.md#tick-history).

### External application or GUI owner

Instead of `run`, use `cargo warudoo listen --json` (alias `attach`). Pass the printed socket path to a trusted [debug IPC application](debug-ipc.md) within 60 seconds. For example, in the framework repository build `cargo build --example debug_ipc --features debug-ipc` beforehand, then run `target/debug/examples/debug_ipc /path/to/socket` from another terminal. This example starts paused. `stop` detaches from an external process, which may resume or exit. For a process started by the owner, `stop` ends the child. Ctrl-C interrupts a foreground CLI owner.

For an existing GUI workflow, start the GUI with `WARUDOO_CLI=1 cargo warudoo` and connect or launch through the GUI. CLI commands can then control the same app using the **workspace root** manifest. The GUI does not attach to a CLI-owned session in reverse. The owner serializes commands over one app connection; no TCP service is involved. There is one local command socket per user and canonical manifest in a private temporary directory. Only the owner can launch a program. Other processes running as the same user can inspect and control an enabled session; only enable sharing in a trusted environment.
