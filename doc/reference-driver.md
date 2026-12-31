# Lua Driver Reference

[简体中文](zh-CN/reference-driver.md)

## API index

```text
Driver                          - Driver
  resources                     * Driver resources
  configure                     * configure
  execute                       * execute
margatroid                      - margatroid
  context                       * margatroid.context
  create_agent                  * margatroid:create_agent
  execution                     * Agent:run and Block transactions
  current_agent                 * margatroid:current_agent
  task                          - margatroid.task
    return_result / receive / send
Agent                           - address / run
margatroid.execution            - exc
  message                       - eval / materialize
  driver                        - ready / set_sync_payload / notify
  config                        - get / set / delete / reset
  inference                     - set_model / call
  tools                         - import / import_wrapper / set_wrapper / call
  block                         - create / append / set / insert / remove / clear / move / take / transaction
  snapshot                      - create / list / restore
  turn                          - start / finish
HostError                       * HostError
```

[Message construction, expression evaluation, and calls](reference-messages.md#api-index) · [Tools, processes, and file operations](../crates/margatroid/lua_runtime/README.md#接口目录) · [Complete Driver example](11-lua-driver.md)

## Agent:run and Block transactions

`margatroid:create_agent(options)` returns an Agent handle with a read-only `address` and a `run` method. The host still checks the actual task, target, and execution instance. You cannot use a handle to specify an arbitrary address. The host currently rejects execution if a task has more than one candidate target.

In a standalone Lua VM or a tool running in an existing Agent, use `margatroid:current_agent()` to get a handle to the Agent that originated the current execution. This method takes no address, creates no Agent, and leaves the host binding unchanged. In a Driver started by the Workspace, use the handle returned by `create_agent` instead.

Methods under `margatroid.execution` only build commands. `agent:run(command)` submits the command to the target queue once, waits for it to finish, and returns the result directly. Host failures raise structured errors. Use `pcall(agent.run, agent, command)` to catch them if needed. Invalid arguments may raise an error as early as command construction.

```lua
local agent = margatroid:create_agent(options)
local msg, exc = margatroid.message, margatroid.execution
agent:run(exc.block:create({"recent", "history"}))
local archive = exc.block:transaction()
    :append("history", msg:expression("recent"))
    :clear("recent")

agent:run(exc.snapshot:create())
agent:run(archive)
```

`exc.block:transaction()` returns a builder that lets you chain statements. You can use `create`, `set`, `append`, `insert`, `remove`, `clear`, and `move` either individually or in a transaction. Message arguments can be sequences you already have or expressions that refer only to Blocks. Each expression is evaluated when its statement runs, so it can see earlier writes. Each submission must contain 1 to 256 statements. The combined length of all message argument sequences must not exceed 65,536 messages.

A transaction covers only the current Block index. It rolls back in full on failure and returns no intermediate results. Snapshots are committed separately and survive a rollback. Other commands can run between a snapshot and a transaction. The transaction also does not protect the input while you generate a summary beforehand. Do not automatically replay a transaction after `CommitUnknown`.

Other supported commands are `exc.block:take`, `exc.snapshot:create/list/restore`, `exc.driver:ready/set_sync_payload/notify`, `exc.config:get/set/delete/reset`, `exc.turn:start/finish`, `exc.inference:set_model`, and `exc.tools:import/import_wrapper/set_wrapper`. You cannot include these operations in a Block transaction.

Throughout this reference, `exc` stands for `margatroid.execution`. The result listed for each command is what `agent:run` returns. For evaluation and materialization, see [Message references](reference-messages.md#message-references).

## Inference and tool calls

```lua
local exc, msg = margatroid.execution, margatroid.message
local input = msg:expression("compact + compact_saved + recent")
local reply = agent:run(exc.inference:call(input, {turn = turn}))
if reply:has_tool_calls() then
    local results = agent:run(exc.tools:call(reply, {turn = turn}))
    agent:run(exc.block:transaction()
        :append("recent", reply)
        :append("recent", results))
else
    agent:run(exc.block:append("recent", reply))
end
```

`inference:call` accepts a message value, a fixed reference, or an expression and returns a single Assistant message. `tools:call` requires a single Assistant message, a single-message reference, or an expression that selects one message by index. It returns a sequence in call order. Both methods accept an optional options table with a `turn` field. Inference also accepts `tag`.

Expressions are evaluated as part of the same submission. Once the input is fixed and the request has been submitted, the queue can process the next command. Neither call automatically appends its result to a Block. A tool may report a failure by returning a message with `failed=true`. Host failures raise errors. Do not automatically replay tool calls.

## Driver resources

The resource ID `driver:scope/name:tag` maps to `$MARGATROID_HOME/agent-drivers/scope/name/tag/`. The application root defaults to `~/.margatroid`.

- `main.lua` : Lua <br>
  The entry script loaded at startup. Restart the node to use an updated script.

- `description.md` : Markdown <br>
  Describes what the launch tool does.

- `input.schema.json` : JSON Schema <br>
  Defines the startup arguments that `configure` and `execute` accept.

- `setting.toml` : TOML <br>
  The Driver defaults. Each time the Agent opens, the host loads `config_path` and applies the node’s saved overrides.

- `ui/index.html` : HTML <br>
  The entry page for the example Driver. The workbench reloads the UI when the contents of the `ui_path` directory change.

Example:

```text
driver:local/counter:dev
~/.margatroid/agent-drivers/local/counter/dev/main.lua
```

## configure

Sets the execution time limit for this task.

host -> Lua

- `argument` : object · required <br>
  Startup arguments that passed the Driver’s validation checks.

- `binding` : JSON · nullable <br>
  Data bound to the registered tool. This is `nil` when launching by script path.

Returns: object

- `api_version` : integer <br>
  Drivers and tools should declare the Lua API they target, currently `1`. Missing or mismatched integer versions produce a warning but execution continues. Non-integers fail configuration. This version is independent of the Agent database schema.

- `timeout_ms` : integer · required <br>
  The time limit in milliseconds. With `0`, the task runs until it exits on its own or the host shuts down.

Example:

```lua
function configure(argument, binding)
    return {api_version = 1, timeout_ms = 0}
end
```

## execute

Runs the Driver’s main program. The host supplies the startup arguments and binding data again for this phase.

host -> Lua

- `argument` : object · required <br>
  The current Driver’s `input.schema.json` defines the fields. The built-in Assistant accepts the following startup arguments:

  - `node_name` : string · optional · nullable <br>
    The name of a regular node. Omit this field or pass `null` to create a temporary node.

  - `alias` : string · optional · nullable <br>
    The alias shown in the workbench.

  - `path` : string · optional <br>
    An existing subdirectory relative to the creator’s working directory. Defaults to `.`.

- `binding` : JSON · nullable <br>
  Same as `binding` in [configure](#configure).

Returns: Use [task:return_result](#margatroidtaskreturn_result) to deliver the startup result. When `execute` ends, the host cleans up the Agent bound to the task that created it.

Example:

```lua
function execute(argument, binding)
    local ctx = margatroid.context
    local agent = margatroid:create_agent({
        node_name = argument.node_name,
        alias = argument.alias,
        project_root = ctx.project_root,
        config_path = ctx.resource_dir .. "/setting.toml",
        ui_path = ctx.resource_dir .. "/ui",
    })
    local exc = margatroid.execution
    agent:run(exc.driver:ready())
    margatroid.task:return_result({address = agent.address, task_id = ctx.task_id})
    while true do
        local value = margatroid.task:receive()
        if type(value) == "table" and value.type == "ping" then
            agent:run(exc.driver:notify({type = "pong"}))
        end
    end
end
```

This example uses the workspace root. Send `{"type":"ping"}` via [agent.driver.send](reference-websocket.md#agentdriversend) and receive `pong` via [agent.driver.notify](reference-websocket.md#agentdrivernotify).

## margatroid.context

Provides a snapshot of the current execution context.

host -> Lua

- `api_version` : integer · required <br>
  The host Lua API version, available during `configure`.

- `kind` : string · required <br>
  `Possible values` : tool, driver <br>
  The type of host running the code.

- `task_address` : string · required <br>
  The current entity address for `margatroid.task:list(ctx.task_address)`.

- `task_id` : string · required <br>
  The current task ID.

- `resource_dir` : string · required <br>
  The directory containing the entry script.

- `project_root` : string · optional <br>
  The absolute path to the creator’s working directory.

Example:

```lua
local ctx = margatroid.context
local settings = ctx.resource_dir .. "/setting.toml"
```

For other host fields, see [margatroid.context](../crates/margatroid/lua_runtime/README.md#margatroidcontext).

## margatroid:create_agent

Creates an Agent or opens an existing regular node. To reuse a node, the node, its parent, and the source of the Driver script must all match.

Lua -> host

- `options` : object · required <br>
  Node settings and resource paths.

  - `node_name` : string · optional <br>
    The name of a regular node in the current workspace. Omit this field to create a temporary node.

  - `alias` : string · optional <br>
    The display alias.

  - `project_root` : string · required <br>
    The absolute path to a directory within the creator’s working area. The Driver resolves the relative `argument.path` to this path.

  - `config_path` : string · required <br>
    The absolute path to the Driver’s default TOML file.

  - `ui_path` : string · required <br>
    The absolute path to the Driver UI directory.

Returns: An Agent handle. Creation failures raise a Lua error.

- `address` : string · required <br>
  The Agent’s full node address, for example `/project/counter`.

Example:

```lua
local ctx = margatroid.context
local agent = margatroid:create_agent({
    node_name = "counter",
    project_root = ctx.project_root,
    config_path = ctx.resource_dir .. "/setting.toml",
    ui_path = ctx.resource_dir .. "/ui",
})
```

## exc.driver:set_sync_payload

The task that created the Agent uses this command to publish its current sync payload. Clients read `sync_payload` from [agent.res](reference-websocket.md#agentres) and [agent.sync](reference-websocket.md#agentsync).

Lua -> host

- `payload` : table · required · nullable <br>
  Replaces the entire payload. Pass `nil` to clear it.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.driver:set_sync_payload({phase = "idle"}))
```

## exc.driver:ready

Signals that initialization is complete. The Agent starts accepting input when it enters the `running` state.

Lua -> host

Arguments: None.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.driver:ready())
```

## exc.driver:notify

The task that created the Agent uses this command to send a one-time [agent.driver.notify](reference-websocket.md#agentdrivernotify) event to the UI.

Lua -> host

- `value` : object · required <br>
  A Driver-defined notification. Clients read its contents from the `value` field.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.driver:notify({type = "pong"}))
```

## margatroid.task:return_result

Delivers a single result to the caller that launched the task. The task can continue receiving input afterward.

Lua -> host

- `value` : JSON · required <br>
  A result value or [ToolResult](../crates/margatroid/lua_runtime/README.md#toolresult). The built-in Assistant returns `address` and `task_id`.

Returns: Execution continues after delivery. A second attempt to deliver a result raises `AlreadyReturned`.

Example:

```lua
margatroid.task:return_result({address = agent.address, task_id = margatroid.context.task_id})
```

## margatroid.task:receive

Waits for the next input in the current task’s queue.

Lua -> host

Arguments: None.

Returns: `value, source`. Raises a Lua error if the input stream closes or the task is canceled.

- `value` : JSON · required · nullable <br>
  `agent.message.send` delivers one user message at a time. `agent.driver.send` and `task:send` each deliver one value at a time. JSON `null` maps to `margatroid.data.null`.

- `source` : Peer · nullable <br>
  For input delivered over the network, this is `nil`. Input from another task may include a read-only source reference supplied by the host. Use it to reply to the sending task.

Example:

```lua
local value, source = margatroid.task:receive()
```

## margatroid.task:send

Sends a value to a task in the same workspace.

Lua -> host

- `target` : Peer | TaskReference · required <br>
  A trusted peer or an explicit `{agent=address, task_id=id}` [TaskReference](../crates/margatroid/lua_runtime/README.md#taskreference).

- `value` : JSON · required · nullable <br>
  The input value for the target task to interpret.

- `source` : nil | margatroid.task.self · required <br>
  Explicitly pass `nil` to omit the source, or `margatroid.task.self` to have the host attach the sending task’s identity.

Returns: On success, the input has been queued. Delivery failures raise a Lua error.

Example:

```lua
local value, source = margatroid.task:receive()
if source then
    margatroid.task:send(source, {received = true}, nil)
end
```

## exc.config:get

Reads the current Agent’s effective configuration.

Lua -> host

Arguments: None.

Result: `config`. Raises [HostError](#hosterror) on failure.

- `config` : object · required on success <br>
  Driver defaults merged with private Agent overrides. Tables merge recursively; arrays and scalar values replace their defaults.

Example:

```lua
local config = agent:run(exc.config:get())
```

## exc.config:set

Saves an explicit override at a dotted path, even if it equals the current default. Use `inference:set_model` to activate the model at runtime.

Lua -> host

- `path` : string · required <br>
  A dot-separated configuration key path, such as `inference.model`.

- `value` : JSON · required <br>
  A configuration value that can be converted to TOML.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.config:set("inference.model", "deepseek"))
```

## exc.config:delete

Masks the path, even if the Driver supplies a default. Use `reset` to inherit it again.

Lua -> host

- `path` : string · required <br>
  A dot-separated configuration key path, such as `inference.model`.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.config:delete("inference.model"))
```

## exc.config:reset

Removes the override or mask at this path. The Agent inherits the Driver default again. If there is no default, the key is absent.

Lua -> host

- `path` : string · required <br>
  A dot-separated configuration key path, such as `inference.model`.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.config:reset("inference.model"))
```

## exc.inference:set_model

Activates the model route and inference parameters for the current Agent. Use `config:set` to persist the settings.

Lua -> host

- `parameters` : object · required <br>
  Inference settings.

  - `model` : string · required <br>
    The ID of a configured route.

  - `temperature` : number · optional <br>
    Sampling temperature, from 0 to 2.

  - `top_p` : number · optional <br>
    Nucleus sampling probability, from 0 to 1.

  - `max_output_tokens` : integer · optional <br>
    The maximum number of output tokens. Must be a positive integer.

  - `stop` : array · optional <br>
    A list of stop strings.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.inference:set_model({model = "deepseek"}))
```

## exc.tools:import

Imports a tool into the current Agent by resource address. The host reads the description and argument schema at import time and loads the script when the tool is called. The Driver imports tools during initialization and repeats this step whenever the node restarts.

Lua -> host

- `address` : string · required <br>
  The tool resource address, in the form `tool:scope/name:tag`. The resource directory `$MARGATROID_HOME/tools/scope/name/tag/` contains `description.md`, `input.schema.json`, and `main.lua`.

- `alias` : string · required <br>
  The `tool_name` used in calls. It must match `[A-Za-z_][A-Za-z0-9_-]*`. Tools and wrappers share the same alias namespace.

Result: `true`. Raises an exception on failure. If the alias is already in use, the error kind is `AliasConflict`.

Example:

```lua
agent:run(exc.tools:import("tool:local/text-length:dev", "text_length"))
```

[Tool authoring example](11-lua-driver.md#write-a-tool-for-the-counter) · [Running tool calls](#inference-and-tool-calls) · [ToolResult fields](../crates/margatroid/lua_runtime/README.md#toolresult)

## exc.block:create

Creates one or more Blocks in a single batch. Existing Blocks with the requested names retain their contents.

Lua -> host

- `names` : string | string[] · required <br>
  A single name or a contiguous, one-based array of names. Names must match `[A-Za-z_][A-Za-z0-9_-]*`.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.block:create({"history", "compact", "recent"}))
```

## exc.block:append

Appends messages in order, committing the entire group at once.

Lua -> host

- `name` : string · required <br>
  The name of a Block belonging to the current Agent.

- `messages` : message value, reference, or Block expression · required <br>
  A message sequence obtained by [evaluation or construction](reference-messages.md#api-index).

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.block:append("recent", messages))
```

## exc.block:set

Replaces the entire contents of a Block. An empty sequence clears the Block.

Lua -> host

- `name` : string · required <br>
  The name of a Block belonging to the current Agent.

- `messages` : message value, reference, or Block expression · required <br>
  A message sequence obtained by [evaluation or construction](reference-messages.md#api-index).

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.block:set("compact", summary))
```

## exc.block:insert

Inserts messages at the specified position.

Lua -> host

- `name` : string · required <br>
  The name of a Block belonging to the current Agent.

- `index` : integer · required <br>
  The zero-based insertion position. Set it to the message count to insert at the end.

- `messages` : message value, reference, or Block expression · required <br>
  A message sequence obtained by [evaluation or construction](reference-messages.md#api-index).

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.block:insert("recent", 0, messages))
```

## exc.block:remove

Removes messages in the half-open interval `[start, finish)`. Returns `InvalidRange` if the range is out of bounds.

Lua -> host

- `name` : string · required <br>
  The name of a Block belonging to the current Agent.

- `start` : integer · required <br>
  The zero-based starting index.

- `finish` : integer · required <br>
  The exclusive end position. Its maximum value is the current message count.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.block:remove("recent", 0, 2))
```

## exc.block:clear

Clears the message list but keeps the Block name.

Lua -> host

- `name` : string · required <br>
  The name of a Block belonging to the current Agent.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.block:clear("recent"))
```

## exc.block:take

Atomically retrieves and removes the first message in a Block.

Lua -> host

- `name` : string · required <br>
  The name of a Block belonging to the current Agent.

Result: `messages`. Raises [HostError](#hosterror) on failure.

- `messages` : MessageSequenceRef · required on success <br>
  A sequence containing the first message, or an empty sequence if the Block is empty.

Example:

```lua
local messages = agent:run(exc.block:take("recent"))
```

## exc.block:move

Appends the source Block’s messages to the destination in their original order, then clears the source Block. Both steps run in a single transaction.

Lua -> host

- `from` : string · required <br>
  The source Block name.

- `to` : string · required <br>
  The destination Block name.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.block:move("recent", "history"))
```

## exc.snapshot:create

Creates a snapshot of all Blocks belonging to the current Agent. Use `block:snapshots()` to look up snapshot IDs.

Lua -> host

- `name` : string · optional <br>
  The snapshot name. If omitted, a name is generated automatically.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.snapshot:create("before_compact"))
```

## exc.snapshot:list

Retrieves the current timeline and all snapshots.

Lua -> host

Arguments: None.

Result: `catalog`. Raises [HostError](#hosterror) on failure.

- `catalog` : object · required on success <br>
  For the catalog structure, see [agent.block.snapshots.result](reference-websocket.md#agentblocksnapshotsresult).

  - `timeline` : object · required <br>
    The current timeline, whose ID is 0.

  - `snapshots` : array · required <br>
    The list of snapshots. Each entry contains `snapshot_id`, `name`, `file_name`, and `upstream_id`.

Example:

```lua
local catalog = agent:run(exc.snapshot:list())
```

## exc.snapshot:restore

Archives the current timeline, then restores all Blocks to the specified snapshot.

Lua -> host

- `id` : integer · required <br>
  A positive integer `snapshot_id` from the snapshot catalog.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.snapshot:restore(1))
```

## exc.turn:start

Gets the current turn or starts a new one if the Agent is idle.

Lua -> host

Arguments: None.

Result: `turn`. Raises [HostError](#hosterror) on failure.

- `turn` : string · required on success <br>
  The turn ID. Pass it as `turn` to associate [inference and tool calls](#inference-and-tool-calls) with this turn.

Example:

```lua
local turn = agent:run(exc.turn:start())
```

## exc.turn:finish

Waits for the associated inference operations to finish cleaning up, then ends the specified turn.

Lua -> host

- `turn` : string · required <br>
  The turn ID returned by `turn:start()`.

Result: `true`. Raises [HostError](#hosterror) on failure.

Example:

```lua
agent:run(exc.turn:finish(turn))
```

## HostError

The error object that `agent:run` raises on failure. Invalid arguments during command construction may raise ordinary Lua exceptions instead.

- `stage` : string · required <br>
  `Possible values` : host, eval, materialize, inference, toolcall <br>
  The stage of the host call where the error occurred.

- `kind` : string · required <br>
  The error category. `InvalidArguments` indicates invalid arguments. `CommitUnknown` means the outcome of the commit has yet to be confirmed.

- `message` : string · required <br>
  A description of the error.

- `retryable` : boolean · required <br>
  Whether a retry is recommended for this operation. For `CommitUnknown`, check the persisted state first.

- `request_id` : string · optional <br>
  The host request ID. Use it to correlate the error with inference logs.

- `details` : JSON · optional <br>
  Additional error details.

Example:

```lua
local ok, err = pcall(agent.run, agent, exc.block:append("recent", messages))
if not ok then
    margatroid:log("error", tostring(err))
    error(err, 0)
end
```
