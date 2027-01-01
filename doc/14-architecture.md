# Chapter 14: Architecture Overview

[简体中文](zh-CN/14-architecture.md)

At the end of [Chapter 12](12-driver-ui.md), we opened two browser tabs and selected `/project/counter` in both. When we sent a message from tab A, the card in tab B updated too. Yet the half-written draft in B’s input field stayed right where it was.

**How does the server know which messages to send back to A alone and which to send to both A and B?**

This time we’ll follow that message from the browser to Lua and the database, then back to both pages. Each section points you to the relevant source code if you’d like to follow along.

## What did each tab receive?

Start with a freshly launched counter. As in Chapter 11, complete two exchanges and take a snapshot, then open two tabs. Follow the steps in Chapter 12 to find the connection that queries `recent[len-2:len]` under **Network → WS**. Now send “从 A 发来” (“Sent from A”) from tab A.

Here’s an actual trace. Each column shows one tab’s traffic in the order it was sent and received. The numbers labeled `id` come from the requests.

```text
Tab A                                            Tab B
Send → agent.message.send         id=4
Recv ← agent.message.send.result  id=4
Recv ← agent.block.sync           revision=5     Recv ← agent.block.sync       revision=5
Send → agent.evaluate             id=5           Send → agent.evaluate         id=4
Recv ← agent.evaluate.result      id=5           Recv ← agent.evaluate.result  id=4
```

Both tabs use `id=4`. In A it identifies a send request; in B it identifies a read request. The server sends each result back over the connection that made the request, so each page can start numbering its own requests at 1.

Both tabs, however, receive exactly the same `agent.block.sync`:

```json
{"type":"agent.block.sync","address":"/project/counter","revision":5}
```

This notification says that the history for `/project/counter` has changed. Each page reads `recent` once and gets the same new reply. A clears its draft in response to its own `agent.message.send.result`.

The trace shows `revision` 5, but the counter has only reached 3. We can account for all five changes: creating the Blocks in a batch at startup counted as one, appending the first two exchanges counted as one each, taking a snapshot counted as one, and we just appended another exchange. The `revision` tracks changes to this instance’s memory. The counter counts messages you send.

## Find the program that receives the message

A’s request contains the Agent’s address and the message body:

```json
{
  "type": "agent.message.send",
  "id": "4",
  "message": {
    "address": "/project/counter",
    "messages": [{"type": "user", "content": "从 A 发来"}]
  }
}
```

If you were writing the backend, how would you get from `/project/counter` to the `listen()` function waiting for input?

Go back to the `agent.res` the page received when it opened and find `counter` in the `agents` array. Here are the fields for its address, status, and creator task:

```text
address          /project/counter
status           running
creator.address  /project
creator.task_id  tool-path:42045:1
```

`address` is the counter’s own address. The address under `creator` is one segment shorter: it points to the parent workspace, `/project`. That’s because when you clicked **Start Agent**, the workspace started the task that runs `main.lua`. That task called `margatroid:create_agent()` to create the counter, then waited in `listen()` for your messages.

The **creator task** is the task that creates the Agent and keeps it running. `creator.address` tells you which node to look on, and `creator.task_id` tells you which task to look for there.

```text
/project                         Workspace
  ├─ Task tool-path:42045:1      Runs the counter’s main.lua
  │     └─ task:receive()        Waits for input
  └─ /project/counter            Agent created by this task
        ├─ Current runtime state
        ├─ Operation queue
        └─ Message storage
```

That explains two seemingly contradictory lines in Chapter 11: `task:return_result()` has already returned the startup result to the workbench, yet `listen()` on the next line can keep running indefinitely. The first line completes a startup request. The second determines what the task does next.

In the source: see `start_agent` in [how the workspace starts a Driver](../crates/margatroid/workspace/plugin/src/handler.rs) and [the relationship between an Agent and its creator task](../crates/margatroid/agent/core/src/components.rs).

## Same address, same Agent after a restart?

From the perspective of chat history, yes. Restart the same normal node and `counter` can still read the `recent` Block it saved last time. From the program’s perspective, the old Lua loop has exited and there’s a new creator task.

Suppose you send a message in A, then immediately stop and restart `counter` from B. If the old request doesn’t get its turn until after the restart, who should receive it?

As soon as Margatroid receives a request, it resolves the address to the **Entity** that exists at that moment. This identifier includes a generation number. Even if another instance later takes over `/project/counter`, the original request remains bound to the earlier instance. Before delivery, the server also checks the execution identity of the creator task. If the target has shut down, the old request fails.

This distinction is useful when writing a client, too. Use `address` to select an Agent. After reconnecting, compare `creator.address` and `creator.task_id` with their earlier values to tell which run you’re looking at. If the instance has changed, reread its state and messages.

In the source: [DTO’s `agent_operation`](../crates/margatroid/dto/plugin/src/handler.rs) resolves the address and binds the target; [Execution’s `control::prepare`](../crates/margatroid/execution/plugin/src/control.rs) checks the creator task.

## One message passes through two queues

In `counter`, this is where the message actually arrives:

```lua
local input = margatroid.task:receive()
```

Before Lua can pick it up, the server has to process an operation addressed to the Agent. Looking at the contents of both queues makes their roles clear.

```text
Browser tab A
  │ agent.message.send
  ▼
Agent’s operation queue       Operation: Send; target: counter
  │ send_batch
  ▼
Creator task’s input queue    A user message waiting for Lua to pick it up
  │ task:receive()
  ▼
listen()                      Reads recent, counts messages, writes the exchange
```

The first queue holds **operations**. Sending input to `counter`, reading `recent`, and appending messages to a Block all go through the same entry point, `ExecutionGateway`. The gateway maintains a separate queue for each target Agent.

The second queue holds **input for Lua**. When executing `Send`, the server finds the creator task we just identified and puts the user messages from the `messages` array into its input queue in order. Once they’re queued, the server can return `data: true` to A.

### What if we send two messages at once?

In the `index.html` from Chapter 12, find the `messages` field in the form submission handler. Temporarily change it to the following, save, type “第一条” (“First message”) in the input field, and click the send button once. The second message, “第二条”, means “Second message”.

```js
messages: [
  { type: 'user', content },
  { type: 'user', content: '第二条' }
]
```

Assuming “Sent from A” was the third exchange, open **Info → Context**. You’ll see four new messages at the end:

```text
user        第一条
assistant   这是你发来的第 4 条消息。
user        第二条
assistant   这是你发来的第 5 条消息。
```

The browser sent one request and the server returned one delivery result. But Lua’s `task:receive()` picked up two inputs in succession, and `listen()` called `block:append` twice. The replies identify the inputs as messages 4 and 5. The card reads only the last two messages, so it ends up showing exchange 5. When you’re done experimenting, change the field back to `messages: [{ type: 'user', content }]`.

In the source: see `parse_routed_message` in [protocol parsing](../crates/margatroid/protocol/src/lib.rs), `prepare_request` in [request dispatch](../crates/margatroid/dto/plugin/src/handler.rs), and the `HostAction::Send` branch in [input delivery](../crates/margatroid/execution/plugin/src/control.rs).

## How does Rust know which queue has work to do?

Open the [Execution system](../crates/margatroid/execution/plugin/src/system.rs) and you’ll find the following declaration:

```rust
#[sekaio::system(
    on(ExecutionRequest, ExecutionQueueReady, FinishTurnRequest),
    spawns(ExecutionSupervisorTask)
)]
pub fn execution_system(world: &mut World) { /* ... */ }
```

You can read `on` as “when this happens, run this system.”

- `ExecutionRequest`: the gateway received a new operation. For example, A sent a message or B queried `recent`.
- `ExecutionQueueReady`: the preceding operation freed up the execution slot and more operations are waiting in the queue.
- `FinishTurnRequest`: inference cleanup finished. After dispatching this batch, the system checks cancellation before closing the matching turn.

`execution_system` first collects the targets involved in this batch of events, then calls `dispatch` for each target. If A and B query the same `counter` at the same time, the scheduler only needs to identify one target for this batch. The queue still holds both requests, each with its own return address.

Margatroid uses **Sekaio**, an event-driven entity-component system written in Rust, for this scheduling. We’ve already seen examples of several Sekaio concepts on the path of our message:

| Term | What it means in this example |
| --- | --- |
| `Entity` | The identifier for this instance of `counter` |
| `Component` | Data attached to an entity, such as `Agent` and `AgentStorage` |
| `Resource` | An object shared by multiple modules, such as `ExecutionGateway` |
| `Event` | An input to the scheduler, such as `ExecutionRequest` |
| `System` | A function that processes the batch of inputs, such as `execution_system` |
| `World` | Where the entities, components, resources, and events live |

When a batch of events arrives, the runtime advances one frame so the systems subscribed to those events can process them. The run loop can sleep when idle. Meanwhile, Lua is waiting at `task:receive()` and the browser is waiting for WebSocket messages. Clicking send wakes each of these programs in turn.

In the source: the [event handler](../crates/margatroid/execution/plugin/src/system.rs) is only a dozen or so lines long. Next, read `accept` and `dispatch` in [gateway.rs](../crates/margatroid/execution/plugin/src/gateway.rs) to see how requests enter the queue and get their turn to run. For the exact order of steps in a frame, see [Sekaio scheduling](../vendor/sekaio/docs/architecture.md#event-delivery).

### Who chooses the system order?

The [composition](../crates/margatroid/compose/src/lib.rs) declares which systems run in the server. Startup runs once. PreUpdate processes tool services, workspace/model requests and aborts before Update admits inference, tools and execution. Plugins export behavior; they do not choose their schedules. The separate ToolHost only serves isolated tool integrations.

Warudoo lists definitions across the workspace. To see what the server actually mounts, inspect `Margatroid` rather than counting every system in Project. Drivers run as tool tasks (`StartWorkspaceAgent` → `ToolExecuteRequest`), and execution uses `storage_core` directly. The standalone VM and storage request plugins are not part of the server schedule.

`compose::build_app` validates paths and configuration and binds observers, service handles and routes before the first tick. It returns a `Margatroid` host, not a bare `sekaio::App`. The host owns the driver and executor controller outside the World. Business systems only use contracts from `sekaio::runtime` and `sekaio::executor` (the `async` feature). The host drains business producers before closing task admission, then keeps ticking to deliver remaining replies until the executor joins.

The workspace uses strict dependency checks, including declared local runtime plugins in the vendored workspace. The Compose build script runs the check. Plugin tests use a shared test-only implementation of the submission contract; Compose integration tests use the actual runtime plugins.

### Find the responsible code in Warudoo

Open the repository root and search **Project → All**. Select a definition for its responsibilities and references, double-click to open its source, or choose **Show event flow** to trace declared producers and listeners. These searches do not require a running server.

| Question | Search | Follow the result |
| --- | --- | --- |
| Who schedules the server? | `t:Compose name:Margatroid` | Inspect Startup, PreUpdate and Update in order. `ToolHost` is a separate composition. |
| Who installs a workspace? | `t:Event name:StartWorkspace` | Select `StartWorkspace`, not `StartWorkspaceAgent`. Both discovery and creation can supply it to `workspace_lifecycle_system`. |
| How does a Driver launch become an Agent? | `t:System name:launch_workspace_driver_system` | [workspace_plugin](../crates/margatroid/workspace/plugin/src/system.rs) validates the launch and requests tool execution. [agent_lifecycle_system](../crates/margatroid/agent/plugin/src/system.rs) binds the instance to its parent task on `StartAgent`. |
| Who requests that instance? | `emits:StartAgent` | Follow the Lua service request through [tool_host_system](../crates/margatroid/tool/plugin/src/system.rs). |
| When can queued work continue? | `on:ExecutionQueueReady` | Follow the wakeup to `execution_system`, then inspect [dispatch](../crates/margatroid/execution/plugin/src/gateway.rs) for admission. |
| Who receives the import result? | `on:ImportTool` | The [execution supervisor](../crates/margatroid/execution/plugin/src/control.rs) validates files on a blocking worker. On success, `tool_import_system` registers the tool and replies on the request’s `oneshot` channel. As with `ImportWrapper`, this reply is not an event edge. |

### Checking the local Sekaio integration

The root workspace uses the source snapshot in `vendor/sekaio` via `[workspace.dependencies]`. The snapshot has its own Cargo workspace and lockfile. Its source revision is recorded in `NOTICE`. Updating a separate Sekaio checkout does not change the server. Review and replace the snapshot explicitly when adopting framework fixes. The historical `crates/mecs` sources are not workspace members or runtime dependencies.

From the repository root, with dependencies cached and the Web UI built:

```sh
cargo tree --locked --offline -p margatroid -i sekaio
cargo run --locked --offline --manifest-path vendor/sekaio/Cargo.toml -p cargo-warudoo --no-default-features -- list systems --manifest-path Cargo.toml
cargo build --locked --offline -p margatroid
MARGATROID_TEST_RUNNER="$PWD/target/debug/margatroid" cargo test --locked --offline -p compose --test application_shutdown
```

On macOS, use a short, real temporary directory such as `TMPDIR=$(mktemp -d /private/tmp/mg.XXXXXX)` (export it before running tests). Managed paths reject symlink ancestors and Unix sockets have path length limits. The bundled shell tests also require `landstrip` on `PATH`.

Use `compose inspect Margatroid` in Warudoo to see the declared plan. Both launch profiles run the real server entry; the parameterless generated builder lacks production inputs. System attributes declare event subscriptions, not all data access or all possible emissions. In Event Graph, Static shows the declared routes, including empty `async_task` enums for named inline futures. Live shows observed counts and Overlay compares them. For example, focus `StartWorkspace` to inspect the creating task, or `StartAgent` to see the service producer, concrete storage type, listener and monitor submissions. Callback and shutdown work can have no static system owner. `External` marks work outside tracked system and task scopes; do not infer a continuous request trace across the tool process boundary. The normal server enables the async runtime, not the inspector or debug IPC.

### Debugging the real desktop or server with Warudoo (Unix)

Use a trusted checkout. Install the usual platform build tools (including Tauri prerequisites for Desktop), Git and Bun. Cache the locked Cargo dependencies for the root, `vendor/sekaio`, and, for Desktop, `apps/desktop`. Provide a trusted Landstrip 0.22.5 executable via `LANDSTRIP_BIN`, `~/.margatroid/bin/landstrip` or `PATH`. From the repository root:

```sh
# Once, if the frontend development dependencies are not installed:
(cd ui/margatroid && NODE_ENV=development bun install --frozen-lockfile)
# Open this workspace with the matching editor, without installing it:
cargo run --locked --offline --manifest-path vendor/sekaio/Cargo.toml -p cargo-warudoo -- --manifest-path Cargo.toml
```

Use the target selector next to Play → **+ New Profile…** or **Manage Profiles…** to [create, edit, duplicate or delete profiles](../vendor/sekaio/docs/warudoo.md#launch-profiles-unix). For a logging variant, duplicate **Server**, set a new ID, add `RUST_LOG` = `debug`, then **Apply**. This still shares the Server staging and data directories. **Make default** changes profile order in the tracked `Warudoo.toml`; **Delete…** removes only the selected configuration after confirmation.

1. Choose **Desktop** (default) or **Server** at the top. Click **Play**, review [Warudoo.toml](../Warudoo.toml) and the [preparation script](../scripts/prepare-warudoo.sh), then **Build & Run**. This runs trusted code, not a sandbox. The script builds all three web interfaces, the server, tool runner and clients, stages tracked resources and Landstrip, and builds the Tauri shell for Desktop.
2. Desktop opens **Margatroid · Warudoo Debug**. Server starts only the backend. Both expose the server World in Runtime, not the Tauri event loop. **Idle** is normal. Pause, Step one frame, then Play to resume. While paused, UI requests that depend on a tick may wait. **Stop** closes the launched session, including the debug window.
3. Each profile uses a new `127.0.0.1:0` binding and separate `target/warudoo/{desktop,server}/data` and `resources` directories. The data directory survives subsequent Plays but not `cargo clean`. Do not put important data there. The script refuses unexpected changes to staged binaries or resources; move modified outputs aside before rebuilding. It never imports installed settings or reuses an existing server.

**Hierarchy** automatically follows the current World after ticks. With a fresh profile, create a workspace in the debug window to see its entity and monitor. **Timeline → Async Tasks** shows overlapping lifetimes, including work waiting while the server World is idle. Click a lane or a task under **Hierarchy → Tasks** to see poll timing and totals. **Recent** shows short-lived tasks. This tracks direct Sekaio executor submissions: the HTTP service is one task, not one task per request. The frame loop can pause while monitors, inference and tool supervisors continue. The normal build does not enable task observation.

For scripted sessions, see the [Warudoo CLI](../vendor/sekaio/docs/warudoo-cli.md#control-a-running-application-unix): use `run --launch desktop --trusted` or `run --launch server --trusted` instead of the GUI. The `warudoo` feature is for these development binaries only; use the normal packaging flow for distribution.

## How do both pages read reply number 3?

Back to our original send. After Lua received “Sent from A”, it performed two message operations:

```lua
local messages = agent:run(exc.message:eval(recent))
```

```lua
agent:run(exc.block:append("recent", pair))
```

The first line comes from `next_count()` in Chapter 11, and the second from `listen()`. It looks as though Lua is working directly with the database. In fact, it hands the read and write requests to the host, which routes them through the same `ExecutionGateway` we just saw.

**The browser’s `agent.evaluate` and Lua’s `agent:run(exc.message:eval(expr))` ultimately use the same evaluator.** You can take an expression you’ve tested in **Context** and use it unchanged in a Driver. If new messages arrive between queries, each query sees the content available at the time it runs.

This time the counter read four existing messages and calculated the next number, 3. Then `block:append` wrote the new exchange to the [page pool and index from the previous chapter](13-data.md). When a write succeeds and changes the index, the host emits a `MemoryChanged` notification.

The DTO module translates internal state into network messages. Here it does two things: it builds an `agent.block.sync` message from the Agent address and revision, then sends it to registered `webui` connections.

```text
                                ┌─ A gets notification → queries recent → updates card
Write to recent → Block changes ┤
                                └─ B gets notification → queries recent → updates card
```

That answers our opening question. **Request results go back over the originating connection. The server pushes notifications when data changes.** After receiving the same notification, each page can decide what to read. A might display just a card while B reads the last 50 messages for a chat view. A page showing another Agent can check `address` and skip this refresh.

In the source: see `dispatch` and `submit` in [Lua message calls](../crates/margatroid/tool/plugin/src/message.rs), `evaluate_storage` in [expression evaluation](../crates/margatroid/execution/plugin/src/evaluate.rs), `changed` in [post-write notifications](../crates/margatroid/execution/plugin/src/control.rs), and `MemoryChanged` in [DTO state synchronization](../crates/margatroid/dto/plugin/src/probes.rs).

## What changes with the built-in Assistant?

Remember reading `note.txt` in Chapter 2? Change the target from `/project/counter` to `/project/assistant` and the request still uses `agent.message.send`. The Driver still receives input with `task:receive()`. The paths diverge once the Driver picks up the message.

```text
counter (ordinary message)             Assistant
Receive user input                     Receive user input
Read recent and count user messages    Save user input and start the turn
                                       Read context and call the model
                                       Model requests read_file
                                       Run the tool and save the call and result
                                       Read context again and call the model
Put the message number in the reply    Get the model’s final answer
Save input and reply together          Save the answer and end the turn
```

Search for `run_turn` in the [built-in Assistant’s main.lua](../resources/agent-drivers/margatroid/assistant/dev/main.lua). This function coordinates an exchange. `infer` calls the model, `message:has_tool_calls()` determines whether to run tools, and the loop decides when to start the next inference call.

Rust implements inference and tool execution. Execution submits `InferenceRequest` and `ToolExecuteRequest::Registered` to the respective plugins. While waiting for the model or a tool to return, the gateway can still process subsequent reads. That’s why you can open **Context** while the assistant is working and inspect the messages it has already saved.

This division of responsibilities is especially useful when writing a custom Driver: **Lua decides which capabilities to use and when. Rust runs and manages them.** The [`/ask` command in Chapter 11](11-lua-driver.md#have-the-counter-call-a-model) takes a different path. Like the built-in Assistant, it can call a model and use tools, but it writes only the current turn’s input and final answer to `recent`.

In the source: see `submit_inference` and `submit_tools` in [effect dispatch](../crates/margatroid/execution/plugin/src/handler.rs), the [inference plugin](../crates/margatroid/inference/plugin/src/handler.rs), and the [tool execution plugin](../crates/margatroid/tool/plugin/src/handler.rs).

## Where should I start reading the source?

To see how the application starts up, begin with `run()` in [main.rs](../apps/margatroid/src/main.rs). It prepares the application directory, calls `compose::build_app`, then starts the run loop. Open [`install` in compose](../crates/margatroid/compose/src/handler.rs) to see where the modules we’ve encountered fit together.

Take `ExecutionGateway`. When `ExecutionPlugin` is installed, it puts the gateway in the `World`. Installed later, `DtoPlugin` retrieves it from the `World`. Comparing Execution’s `core` and `plugin` with the application’s `compose` shows what each is responsible for:

- [execution/core](../crates/margatroid/execution/core/src/gateway.rs) defines which operations callers can submit, which arguments they take, and what results callers receive.
- [execution/plugin](../crates/margatroid/execution/plugin/src/gateway.rs) connects those operations to events, queues, and execution tasks.
- [compose](../crates/margatroid/compose/src/handler.rs) assembles the modules into a single application.

If you’d rather start with a specific behavior, run this test from the repository root:

```bash
cargo test -p compose --test execution_commands ready_and_send_use_the_bound_creator_mailbox_without_a_vm
```

Find the function with the same name in [execution_commands.rs](../crates/margatroid/compose/tests/execution_commands.rs). It binds a receive queue to a test Agent, calls `Ready`, delivers `hello` and `again` in one batch, then sends a `compact` command.

At the end, three consecutive `try_recv()` calls pull out two user messages and then a command. The test stops just where Lua would pick up the input. Trace backward and you’ll find the Rust scheduling and delivery code we explored in this chapter. Take the next step forward and you’re in the `listen()` function you wrote in Chapter 11.

---

[Previous: Message Storage and Redirect-on-Write (RoW)](13-data.md) · [Contents](README.md) · [WebSocket API](reference-websocket.md) · [Lua Driver Reference](reference-driver.md)
