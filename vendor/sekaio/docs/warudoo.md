# Warudoo

Warudoo is a Cargo workspace explorer and package scaffolding tool built with GPUI 0.3. The `cargo-warudoo` app is not a default workspace member or an application dependency. It uses runtime shaders on macOS. The UI does not require the Sekaio runtime or an Inspector connection.

See the [CLI guide](warudoo-cli.md) for headless builds, source edits, JSON output and control of an existing session. The GUI and CLI use the same `warudoo_core` library.

From the repository root, use the local Cargo alias:

```sh
cargo warudoo
cargo warudoo --manifest-path /path/to/Cargo.toml
```

Alternatively, run `cargo run -p cargo-warudoo -- --manifest-path /path/to/Cargo.toml`. For local use outside this repository, install with `cargo install --locked --path crates/warudoo` and run `cargo warudoo` from a package or workspace root. No global installation is needed for the local alias.

- **Open folder** selects a directory containing a Cargo manifest. **Refresh** rebuilds the view on a worker thread from one offline Cargo metadata snapshot; scanning does not build or run the selected application. A failed scan leaves the previous workspace visible with an error.
- **Architecture** shows declared path dependencies between members. Arrows point from consumer to dependency. Package roles determine colors, not positions. Select a node or a Project member to highlight incident edges. Click dependency rows to follow them. Drag or scroll to pan, hold Ctrl or Cmd while scrolling to zoom, or use the buttons to zoom and reset. **Grid** toggles the canvas grid. Cyclic groups may share a column. Multiple declarations may share an arrow; the inspector lists each declaration.
- **[Runtime](#runtime)** compares completed ticks with the next queue and controls a connected application.
- **Diagnostics** combines workspace-wide [policy](workspace-policy.md) and source index diagnostics. This is not a compiler diagnostics view.

## Create workspace members

Choose **+ Create** in the toolbar. Select a template, enter a name, and review the workspace-relative parent and preview before clicking **Create**. A directory selected in Project takes precedence over the template's default folder. After a successful creation Project selects the new package, or the common folder for a paired template.

| Template | CLI command | Default destination | Generated code |
| --- | --- | --- | --- |
| Domain | `new-domain` | `crates/NAME/{core,plugin}` | Two libraries with an event contract and its handler |
| Application | `new-application` | `apps/NAME/{app,compose}` | A thin executable calling its composition library |
| Foundation | `new-lib` or `new-foundation` | `crates/NAME` | Shared Rust library, no role tag or framework dependency |
| App | `new-app` | `apps/NAME` | Empty entry ready to bind to a composition |
| Compose | `new-compose` | `crates/NAME` | Library with `compose!` and a `build_app() -> App` entry point |
| Core | `new-core` | `crates/NAME` | Standalone library exporting request and completion events |
| Plugin | `new-plugin` | `crates/NAME` | Library exporting an unregistered `#[system(always)]` behavior |

Single-package templates use the name as entered (`snake_case` or `kebab-case`), without appending a role. Domain and Application names require `snake_case`. Single packages are independent: the wizard does not guess which systems to register or which composition library an app should use. Foundation is an ordinary Rust library, not a dynamic library. It works even in a workspace that does not use Sekaio.

Open a **business workspace** with an explicit `[workspace]` table. Prefer a shared Sekaio dependency, for example:

```toml
[workspace]
resolver = "3"
members = []

[workspace.dependencies]
sekaio = { path = "../sekaio" }
```

Use the actual relative path to the framework. If the shared dependency is absent, a single unambiguous local Sekaio path among the members is reused. The framework's own strict policy disallows Core, Plugin, Domain, Application or Compose templates depending on the local `sekaio` compose package. App can depend on it and Foundation needs no engine.

For example, from the Sekaio repository:

```sh
cargo warudoo new-lib shared_types --manifest-path ../my-game/Cargo.toml
cargo warudoo new-application game_client --manifest-path ../my-game/Cargo.toml
cargo warudoo new-compose shared_assembly --manifest-path ../my-game/Cargo.toml
cargo warudoo new-domain player_stats --parent crates --manifest-path ../my-game/Cargo.toml
```

All commands accept `--parent PATH` and `--manifest-path PATH` and write files immediately. Creation refuses occupied destinations and conflicting package names. It updates `[workspace].members` and checks registration via offline Cargo metadata, not a build. On error it attempts to restore the manifest and remove only generated files. Do not edit the manifest concurrently. Review changes and run `cargo check --workspace` in the business workspace.

### Application structure

```text
apps/game_client/
  app/Cargo.toml            game_client_app → ../compose
  app/src/main.rs           calls game_client_compose::build_app(), then ticks once
  compose/Cargo.toml        game_client_compose → sekaio
  compose/src/lib.rs        build_app() delegates to GameClient::build()
```

An application pairs an entry point with a composition root by convention, not by a new role or a uniqueness constraint. Use standalone App and Compose templates when several entry points share one assembly. Pairing does not select business domains automatically.

### Domain structure

A domain is a directory containing **two library packages**. Its `core` owns public types and event contracts; its `plugin` depends on that core and exports systems without registering them. No new role or implicit plugin registration is introduced.

```text
crates/player_stats/
  core/Cargo.toml           player_stats_core
  core/src/lib.rs           public re-exports
  core/src/types.rs         PlayerStatsRequested, PlayerStatsCompleted
  plugin/Cargo.toml         player_stats_plugin
  plugin/src/lib.rs         re-exports handle_player_stats
  plugin/src/handler.rs     handle_player_stats
```

The `plugin` package role identifies a behavior library. Runtime setup uses [explicit installation](architecture.md#runtime-installation), not a plugin trait. Existing generated projects are not rewritten.

To wire the templates together, use the [Compose Inspector](#compose-inspector) or manually add the following dependency to `apps/game_client/compose/Cargo.toml` under `[dependencies]`:

```toml
player_stats_plugin = { path = "../../../crates/player_stats/plugin" }
```

Then replace `Update {}` in the generated `compose!` block with:

```rust
Update { ::player_stats_plugin::handle_player_stats, }
```

The composition root chooses the schedule and registration order. The sample handler emits one completion per request, delivered on the next tick. The default entry point runs one tick only; choose a suitable application loop for ongoing work.

## Documentation in the Inspector

Write explanations next to the code and refresh Warudoo after saving. The Inspector shows the text when present. No per-crate README or design file is needed.

- **Package:** use `description` in `[package]` for a one-line summary. Put longer `//!` notes at the top of the library, binary or example source. Metadata lists these separately by target. Application Entry shows its own target's notes.
- **Component, Resource, Event, Schedule, System and AsyncTask:** put `///` above the declaration. Describe its purpose and constraints rather than repeating the visible relations.
- **Compose:** put `///` **inside** `compose!`, immediately before `pub`. A comment above the invocation is not attached to the generated type. Each composition has its own documentation, also available through Rustdoc and `Client::DOCS`. It remains a composition root, not an ECS definition.

```rust
//! Client simulation.

/// Sent when the simulation is ready to accept input.
#[derive(sekaio::Event)]
pub struct Ready;

/// Opens the first input window after startup.
#[sekaio::system(on(Ready))]
pub fn open_input(_world: &mut sekaio::World) {}

sekaio::compose! {
    /// Assemble the local client without starting the run loop.
    pub Client {
        runtime { Runtime::default() }
        schedules { Update { open_input } }
    }
}
```

Warudoo reads literal documentation from saved Rust source. It does not expand `include_str!` or execute macros to render it. Edit the comments in source; **Edit** on the package Description changes only Cargo metadata.

CLI: `list packages` includes `description` and `target_docs`. Use `inspect Ready`, `compose inspect Client` or `entry list` for `docs` on the selected object. `list definitions` and `list compositions` remain separate.

## Package Inspector

Select a package in the Project tree or the Architecture graph. **Metadata** shows the version, description and Rust edition. Edit a locally defined field via **Edit → Review → Apply**. Inherited fields are read-only; change those in the workspace. A package name or role change is not a metadata text edit. Use Cargo and a reference-aware Rust refactor for those changes.

The package lists the objects it owns. Click a row for its Inspector; use **‹** to return to the owning package. Use the **+** beside a group for a new object. New declarations are public and go into an unambiguous library root, not an arbitrary module. The creation form locks its target while you browse Project. **Undo/Redo** for structural changes, **Review**, then **Create**. Cancel does not write. Existing-object edits have a separate review and explicit Apply. Finish or cancel pending edits before refreshing. Drafts are not persisted across restarts.

| Package | Actions and limits |
| --- | --- |
| Foundation | Browse library-root modules and Cargo targets. Create a public inline module; edit its body in Rust. No Sekaio dependency needed. |
| Core | Add a Component, Resource, Event or Schedule. Enter one name and Rust type per public field; no fields produces a unit struct. Creating a resource never inserts it into an app. |
| Plugin | Create a System or AsyncTask. Drag public Core contracts onto the matching input/output rows and local tasks onto **Spawns**. A System without an **On** event uses `always`. Review any proposed Core dependencies together with the Rust change. The generated function is a stub; write the implementation in Rust. |
| Compose | Open a specific builder, start an empty or standard one, or copy an unconditional builder from the same library root. Copies do not stay linked. |
| App | Select a binary or executable example. **+** adds an empty `src/bin/NAME.rs` when Cargo auto-discovery is enabled. Select the new entry to configure it. With multiple binaries, use `cargo run --bin NAME`. |

**Dependencies** lists direct workspace relationships. Choose **+ Add** or lock Inspector and drag a package from the tree to this section. Choose the Cargo key before review. Only permitted, non-cyclic library dependencies can be added. **Remove** is limited to simple local path declarations and refuses known source, feature and assembly references. It cannot prove absence of indirect use. **External Dependencies**, **Used by** and **Diagnostics** are informational. Do not manually edit files between review and apply.

For a supported library-root declaration, **Edit fields** edits one complete Rust field per row (including any `pub`); **Edit macro arguments** changes just the contract, never a function body. Complex, conditional, generic, commented or unsupported forms may require editing Rust directly. No automatic caller migration, type checking or reference renaming is performed. Inspect the diff and run `cargo check --workspace` after applying. Static reverse references and recognizable resource initializers are navigation aids, not runtime evidence.

### Application entries

Search `t:Entry` or open **Application Entries** in the App package. Choose or drop a named Compose builder from an existing direct, unconditional Compose library dependency. Add missing workspace dependencies in the package first. **Single Tick** calls `tick()` once; **Runtime** requires a frame driver in the builder. The frame rate and executor are edited on the builder, not the entry. Only recognized single-purpose templates are replaceable. Custom main functions, ambiguous wrappers and conditional builders are not rewritten. Editing an entry does not launch it. Play is a separate, confirmed action.

## Compose Inspector

1. **Define in Core.** Select a Core package in Project or Crates. In its Inspector click **+** beside **Schedules**, enter a PascalCase name such as `Physics`, choose **Once** or **Recurring**, then **Review → Create**. This appends a public unit label to the selected Core library root. It requires an ordinary unconditional dependency named `sekaio`. No Compose, runtime or dependency is changed. This also works before an application exists.
2. **Mount in Compose.** In **Project → All**, search `t:Compose` and select a specific builder, or open it from the Compose package’s Inspector. Check the package, name and source location. Lock Inspector to keep that builder visible while browsing other packages. In Project select **All**, search `t:Schedule`, and drag an existing Core label to the bottom drop zone. Repeat only in the compositions that need it. The editor displays written blocks, not implicit runtime registrations or a live app.
3. Drag a schedule header or use its arrows to move the entire block with its systems. The frame driver fixes the four built-in labels and their order; custom blocks follow them. Without a driver, written order controls execution. **Remove** is available on empty movable schedules only. It detaches a block without deleting a saved type. The Core definition and other compositions are unaffected.
4. In **Project**, choose **All** and search `t:System`. Drag a System onto a schedule to append it. Drag a mounted row onto another row to reorder or move it, or onto a header to append. Use the arrows to reorder by one position and **×** to unmount without deleting the definition. Click a resolvable path to select its definition. Unlock Inspector to inspect it.
5. **Undo** and **Redo** navigate up to 64 draft steps, including dependency proposals. A new edit clears redo. **Discard** drops the draft. If you navigate away, use **Draft** in the Inspector header to return. Changing composition, refreshing or opening another workspace requires resolving pending changes first. Closing the process does not save drafts. History never rewrites an applied change.
6. Click **Review** to compare the planned Rust and Cargo edits. Green `+` and red `-` lines show additions and removals; long unchanged runs are collapsed. **Back** returns to the draft without writing. **Apply** rechecks the plan against the reviewed file contents, writes and rescans. If a file changed, resolve the conflict and refresh rather than overwriting the external edit.
7. Check `git diff` and run `cargo check --workspace` in the edited workspace. The editor does not compile or execute the target application. Removed systems and schedules do not automatically remove dependencies.

Expand **Runtime** to choose **Manual** (no frame driver), **Event** (`Runtime::default()`) or **Fixed** and a positive frame rate. The async executor is independent and requires a direct `sekaio-async-runtime` dependency. Removing the driver preserves written schedules; omitted runtime phases no longer run. Enabling it requires a compatible schedule order.

Expand **Resources** to add, edit, reorder or remove initialization expressions such as `Config::default()`. Confirm field edits to put them in the same draft as schedule changes. The syntax checker does not resolve types or add imports, dependencies or features for these expressions. Only use trusted code. **Schedules** and individual blocks can also be collapsed. Maximize Inspector for more space when reviewing long paths and diffs.

The editor recognizes top-level [compose! declarations](architecture.md#declarative-composition) in library and binary target roots of packages with `role = "compose"`. It does not infer arbitrary `add_system` calls. In **Inspector**, a custom schedule definition can switch between `once` and `recurring` with a separate confirmation. This is not a draft operation: it edits the definition itself and affects **all** uses. Built-in lifetimes are fixed.

Drag-in requires an unambiguous public declaration path. Explicit public module paths and simple re-exports such as the Domain template are supported. Conditional sources, generics, glob-only exports and ambiguous paths are not inferred. Missing workspace Plugin path dependencies (also Core for schedules) are proposed, not added on drop. Use Rust directly for complex imports or conditional assembly.

Only changed bodies are rewritten for system edits. Structural changes can reformat spacing between schedules. The assembly draft never creates or edits definitions. New custom schedule mounts require Core labels. Existing handwritten registrations are not migrated. The editor refuses edits that would lose comments, linked or out-of-workspace targets, and invalid re-parsed compositions. File replacement is atomic per file, not across two files: if a source write fails after editing the manifest, the editor attempts to roll back the manifest only if unchanged. Avoid simultaneous external edits.

### Find where a Schedule or System is registered

Select a Schedule or System in Project and inspect **Saved registrations**. Each entry identifies a package, composition, schedule and one-based position. Click it to navigate to the composition and highlight that row. This index is built from **saved source**, not drafts or observed execution. It supports local paths, explicit imports, simple re-exports and direct workspace path dependencies including renames. Unknown or ambiguous matches are omitted rather than guessed. No matches does not prove the declaration is unused.

## Event Graph

Switch from **Architecture** to **Event Graph**, choose **Show event flow** in the Inspector, or drag a System, Event or AsyncTask from Project onto the canvas. In every mode, inputs are on the left and outputs on the right. Feedback routes above the graph and returns to the left input. Focus follows upstream producers and downstream consumers separately. Unrelated branches sharing only an input such as `External` stay out of the focused view. **All flows** shows the workspace; select a node and choose **Focus** to narrow it. Click a resolved node to inspect its declaration.

| Edge | Meaning |
| --- | --- |
| Blue `on` | Event → listener |
| Orange `emits` | Producer → Event |
| Green `spawns` | Submitter → async task |

- **Static** shows saved contracts, not registrations or execution. A generic reference and a recognized alias lead to the underlying declaration. Unknown or ambiguous references remain gray `Unresolved` nodes. For an inline future, `#[sekaio::async_task(emits(Loaded))] enum LoadTask {}` declares a task without creating or scheduling one. A system can declare `spawns(LoadTask)`.
- **Live** shows only observed edges. Play or attach an instrumented app; no `emits` or `spawns` annotations are required. A disconnected view retains the last capture until a new session. This is cumulative, not the selected Runtime frame.
- **Overlay** combines both. Unobserved declarations are dimmed; blue marks activity and green marks the latest activity in view. Click a node for incoming and outgoing edges, concrete Rust names, counts and the latest related task ID. Click a neighbor to follow it. `×N` counts occurrences, not calls or payload reads.

Event and system names match unique qualified declarations. For display, a short executor label such as `Load` can match a unique `LoadTask` marker ignoring case, punctuation and the optional `Task` suffix. This convention does not establish Rust type identity. Unmatched observations remain visible. `External` includes emissions outside a tracked poll or system; the graph does not infer message-level causality across callbacks. See [observation limits](inspector.md#event-flow).

Use pan, zoom and fit in all modes. Dragging changes the view only. In preview builds, `WARUDOO_TAB=events-live` waits for an observed subscription; set `WARUDOO_EVENT` to its qualified event path without type arguments to focus the capture.

## Project: definitions and compositions

The **Project** dock is a two-pane browser. Drag the internal splitter to resize the navigation tree and content pane independently of the other docks.

- **Project** uses a directory tree derived from Cargo manifest paths, not a recursive file scan. It retains folders leading to workspace packages, including nested members, but omits unrelated files. A package at the workspace root has its own leaf under **All**. A member leaf uses the package name, which may differ from the directory name.
- **Crates** groups the same packages by architecture role. The label is shorthand: the selectable unit is a Cargo workspace member (package). It can have multiple build targets, including examples and tests, each compiled as a crate.
- A package selection survives switching between these views. Select **All**, a directory, or a role to browse a broader scope. A group with no counterpart in the other view resets to **All** on switching. The breadcrumb above the results navigates back up the current path.
- Use the grid and list buttons independently of the tree mode. The grid uses type icons. The list provides source locations and, where space permits, target names. These are [source candidates](discovery.md), not evidence of execution.

Search narrows the current scope. **Type** provides an exact kind filter; **All** in that strip clears it. Search tokens are case-insensitive substrings combined with AND. Plain text searches names, modules, targets, kinds, packages and declared relations. Examples:

| Query | Meaning |
| --- | --- |
| `t:System c:sekaio writes:Counter` | Systems declaring a write to Counter in matching packages |
| `t:Compose c:game_client` | Named composition builders in matching packages, not ECS declarations |
| `r:plugin t:Event` | Events from packages with a matching role |
| `on:Increment emits:Changed` | Declarations with both event relations |

Other relation keys include `reads:`, `resources:`, `resources_mut:` and `spawns:`. Clear the text with the × or Escape. Neither searching nor selecting a result replaces the browsing scope.

## Inspector: selection and pinning

Select a declaration for its package, module, target, source, documentation, conditions and declared relations. Blue reference links indicate unique name-and-kind candidates in the same target, package library or a direct workspace dependency library, not compiler-resolved Rust symbols. Explicit absolute or crate-root paths can resolve via the saved import index. Ambiguous or unsupported expressions remain plain text. **Open file** uses the OS default. Set `WARUDOO_EDITOR=code` or `WARUDOO_EDITOR=zed` to use an installed CLI with line and column. **Copy location** copies `path:line:column`.

Inspector follows the current selection, independently of the active tab. Lock it to pin an object while browsing other items. Unlock to follow the latest selection. A successful reload normally resets the selection and pin. When the same builder is still present in the same workspace, its Inspector and lock are restored.

## Build Release (Unix)

Stop any running session and save your changes. Select an App binary in the top toolbar, reopen the target menu and click **Build Release…**. Check the workspace, package and target. Only proceed for a trusted project: Cargo may run build scripts and procedural macros. This builds the real `main`, not an example or a temporary Play host. It never starts the application.

- **Build** replaces the last verified copy for this package and binary under Cargo's target directory at `warudoo-release/verified/<package>/<binary>`. **Show in folder** reveals the result.
- **Build & Export…** writes a new executable file at the chosen destination instead. Use an existing directory outside the build cache. Existing files are not overwritten.
- **Cancel build** requests cancellation. Cargo may leave intermediate files in `warudoo-release/cargo`. Never distribute that staging directory: rejected builds can leave binaries there.

Warudoo builds for the current host with Cargo `--release --offline --locked --target host-tuple`. Prepare the lockfile and cache first. App defaults and the binary's required features still apply. Warudoo checks Cargo's artifact messages, including cached and indirect dependencies, before copying. It rejects Sekaio inspector or debug IPC features and the debug protocol package. If a dependency enables these features, separate the debug configuration from the normal App dependency graph and rebuild. See the [CLI instructions](warudoo-cli.md#build-release-unix).

This check covers Sekaio's Cargo feature gates, not arbitrary application instrumentation, debug symbols or custom compiler flags. Normal counters and definition descriptors remain available. Distribution of assets and shared libraries, signing and platform packaging are separate steps.

## Runtime

Open **Runtime** beside Architecture and Event Graph. The Project panel initially collapses to leave room for the timeline. The transport controls remain available across views. On Unix, select a launch profile, App binary or example in the top bar, click **Play**, check the workspace, target and launch mode, then choose **Build & Run**. Only run trusted workspaces. This is not a sandbox: build scripts, procedural macros and the application run with your permissions.

- **Launch profile**: a workspace-defined preparation command and executable. This is useful when a desktop shell owns a separate runtime process, or the real application needs assets and startup parameters. See [launch profiles](#launch-profiles-unix).
- **Temporary debug host**: for a recognized entry bound to a supported Compose builder with a runtime, Warudoo builds a temporary executable offline with the project's Compose library and `sekaio-runtime` with `debug-ipc`. It runs the composition continuously, **not the App's main function**, even for a single-tick template. It does not rewrite the selected project. The temporary workspace has its own dependency resolution and may differ from the original binary's features and build settings.
- **Native entry**: for custom mains and executable examples, Warudoo builds the actual target offline with `--locked`, passes `SEKAIO_DEBUG_SOCKET` and waits up to 60 seconds for it to connect. The target must already support [debug IPC](debug-ipc.md) and explicitly pass that path to `sekaio_runtime::debug::connect`. Cache dependencies and prepare a lockfile before launching. Unsupported host dependencies or unavailable offline sources can prevent launch; use an external connection instead.
- **External connection**: build the example below, click **Listen · 60 s** in Hierarchy, then **Copy socket path** and run the second command. The demo starts paused unless `SEKAIO_DEMO_RUN` is set. It exits on disconnect.

```sh
cargo build --example debug_ipc --features debug-ipc
cargo run --example debug_ipc --features debug-ipc -- '/path/to/socket'
```

**Pause** stops at a tick boundary; **Play** or a second click on Pause resumes. **Step** runs one tick even with an empty queue, then stays paused. **Idle** means an event-driven runtime is waiting for input, not paused. Polling does not generate ticks. **Stop** terminates a process launched by Warudoo; for an external app it only disconnects, which can release a pause. Switching workspaces ends the session. The last capture remains available after disconnect until the next connection or workspace switch.

### Launch profiles (Unix)

Open the target selector immediately left of **Play** (it may say **Attach**). Finish any pending editor changes and stop or disconnect the current session first. Profiles belong to the workspace, not the user. Both the manager and CLI read `Warudoo.toml` next to the workspace root `Cargo.toml`.

#### Create and verify

1. Choose **+ New Profile…**. Set a unique **ID** such as `desktop_debug` (ASCII letters, digits, `_` or `-`, not starting with `-`). **Name** is the label in the selector and defaults to the ID.
2. **Browse…** for an executable inside the workspace or type its relative path. An output that **Prepare** will build need not exist yet.
3. Enter **Prepare** and **Arguments** as JSON arrays of strings, or leave them blank. For example, use `["bash", "scripts/prepare.sh", "desktop"]` and `["--title", "Test Window"]`. One element is one argument, including any spaces. There is no implicit shell.
4. Choose **+ Add Variable** for each environment key and value. Use **−** to remove a row. Keys must be unique. `SEKAIO_DEBUG_SOCKET` is reserved. Values are stored in plain text, not a secret store.
5. **Apply** saves, reloads the workspace and selects the profile. Check the target selector or run `cargo warudoo launches --json`. **Apply & Review Run…** saves and opens the launch review. Only **Build & Run** starts preparation and execution.

#### Edit, duplicate, set the default or delete

- Choose **Manage Profiles…**, then select the profile on the left. Edit **ID** to rename the configuration key, or just change **Name** to relabel it. Update CLI scripts using a renamed ID. **Cancel** discards the draft.
- **Duplicate** creates an unsaved copy with a distinct ID. Change paths and environment as needed: this copies configuration, not files or data directories. Apply or cancel before switching profiles.
- **Make default** followed by **Apply** moves that profile to the front of the file. The first profile is selected on opening the workspace. Selecting a target alone does not change the default.
- **Delete…** asks for confirmation. Check the ID and choose **Delete Profile**. Deletion takes effect immediately, not on Apply. It never deletes an executable, directory or application data. Removing the last profile leaves an empty `[launch]` table; normal Cargo targets and attachment remain available.

#### Manual configuration

You can still edit the file directly. Use **Refresh** after external changes. If the file changes during editing or is locked by a running profile, saving fails instead of overwriting it. Cancel the draft and reopen the manager after resolving the conflict. Fix invalid TOML in a text editor first. Without this optional file, Play works as before. Profiles do not change application entry templates, architecture rules or Build Release.

```toml
[launch.desktop]
name = "Desktop"
prepare = ["bash", "scripts/prepare.sh", "desktop"]
entry = "target/dev/bin/launcher"
args = ["--debug-window"]
[launch.desktop.env]
APP_DATA = "{workspace}/target/dev/data"
```

- Each `[launch.ID]` needs `entry`, a relative path to a regular executable inside the workspace, without `..` or symlinks. Other fields are optional. `name` defaults to the ID. The config itself must be a regular file (up to 256 KiB). Check Diagnostics for errors.
- **Build & Run** executes `prepare` as one argument vector with no implicit shell. After success, Warudoo runs `entry` with `args`. Both use the workspace root as their working directory. The launcher alone gets `env` overrides with literal `{workspace}` substitution and a private `SEKAIO_DEBUG_SOCKET`. Do not store secrets in the file. Review the scripts too: preparation can run arbitrary commands, including network operations.
- Keep the launcher in the foreground. Connect **one** runtime within 60 seconds of launch, forwarding the socket to the backend if necessary. Do not forward it to unrelated children. Stop closes the debug connection and launcher stdin; exit on disconnect or EOF and reap children. After a grace period Warudoo terminates the owned process group. Do not daemonize or reuse a pre-existing service. Warudoo holds an advisory lock on the configuration during preparation and execution.

### Reading a frame

The summary shows frame number, delivered events and distinct types, active and registered systems, elapsed tick time versus the fixed-rate budget (if any), and live entities with the change from the previous tick. Tick time measures `App::tick()` including scheduler overhead, not sleep, trace collection, transport or rendering. The budget is a reference interval, not a guarantee of frame cadence.

The left panes show delivered events grouped by type and actual system calls in execution order. Expand a group to select an occurrence. Switch **Schedule** to **Time** for the slowest calls first. The right panes show pending event types in queue order and predicted slots sampled at the tick boundary. Later arrivals can change the outcome. Click an event or system for a frame-specific Inspector record. Lock it to compare across frames.

**Timeline** defaults to Events. The fixed pointer in the second cell from the right marks the newest completed tick. The last cell forecasts event count, distinct event types or expected system count. Unknown values, including future timing, are shown as `—`. Other metrics are tick time, entity count, system activity (active / registered) and slowest system time. Hover a bar for details. Click a past bar to compare it with its actual successor without pausing capture. **Live** returns to the newest tick. Choose 30, 60, 120, 300 or 600 cells. Missing ticks leave gaps; the last 600 summaries and up to 120 recent traces are retained. Large traces may have metrics only.

## Hierarchy: runtime snapshots

Hierarchy follows the **current** World, not the selected historical tick. **World #** is the snapshot number; **Live #** is the newest tick in the chart. While running, Warudoo coalesces changed frames into at most one automatic full snapshot per 150 ms, including a trailing refresh when activity stops. Unchanged idle ticks do not trigger repeated full inspections. Connection, Pause, Step, Resume and **Snapshot** capture directly. Use **Snapshot** to inspect interior changes made without a tick. Global **Refresh** rescans source instead.

Select an entity for its components and exposed fields. Selection and pins follow index plus generation for entities and unique names for resources, and clear when the target disappears. Objects created and removed between samples may not appear.

### Async tasks

With an instrumented executor, **Hierarchy → Tasks** lists live work and a collapsed **Recent** section. Select a task or click a lane under **Timeline → Async Tasks** to inspect its ID, status, elapsed time, poll count, wall time spent polling and executor totals. The 1/5/15/60 second ranges use the executor clock, independent of frame history. Lanes represent whole lifetimes, **not CPU usage**. Overlap indicates concurrent outstanding work, not necessarily parallel execution. Pause freezes World ticks, not the executor.

**Queued** means submitted but not yet polled. **Polling** means inside a poll; **Waiting** means the last poll returned pending, including work already woken but not yet polled again. Recent tasks ended as **Completed**, **Panicked** or **Cancelled**. A completed future may have returned an application-level error. Live and recent records are bounded; totals include evicted tasks. See [task coverage](inspector.md#async-task-observation) for instrumentation. `AsyncTask` in Project is a static declaration, not an instance.

## Panel layout

- Drag the divider between panels to resize them. The graph retains a minimum area when the window shrinks.
- Drag the **Hierarchy** or **Inspector** title to a highlighted left or right zone. Drop above or below the other panel to stack them, then drag their shared divider to adjust the split. Release outside the zones to cancel.
- Drag the center grip on the **Project / Diagnostics** bar to the top or bottom. Drag one tab onto the other to swap them. The two buttons at the end of the bar maximize or collapse the panel. Maximizing keeps Inspector visible; restore before moving panels.
- **Reset layout** restores the default positions, sizes and tab order without clearing selection or resetting graph zoom. Layout changes last for the current session, including refreshes and workspace switches.

## Development

For a development preview of the rendered application window on macOS:

```sh
WARUDOO_PREVIEW=target/graph.png cargo run -p cargo-warudoo --features preview
```

Use a fresh output path; this overwrites the named file. Set `WARUDOO_TAB=domain` (or `application`, `foundation`, `app`, `compose`, `core`, `plugin`) for the creation dialog, `WARUDOO_TAB=events` for the event graph, `WARUDOO_TAB=package WARUDOO_PACKAGE=NAME` for a package (optionally `WARUDOO_NEW=System` for a Plugin creation form), `WARUDOO_TAB=entry` for the first App entry, `WARUDOO_TAB=composition` for the Compose Inspector, `WARUDOO_TAB=review` for an in-memory sample mounting an available Core schedule in a compatible composition (no writes), `WARUDOO_TAB=project` for the maximized grid, `WARUDOO_TAB=crates` for the role tree and list, `WARUDOO_TAB=diagnostics` for diagnostics, or `WARUDOO_TAB=stacked` for a top data panel and stacked sidebar. This feature enables GPUI test support and exits after saving a successfully loaded view.

Use `WARUDOO_TAB=runtime` for the disconnected view. `WARUDOO_TAB=runtime-live` listens for a trusted external application, prints its socket path to stderr and captures the view after 120 ticks. Run the example with `SEKAIO_DEMO_RUN=1` to start it unpaused. `WARUDOO_TAB=runtime-tasks` instead waits for a connected instrumented executor at least two seconds old and captures the task timeline.
