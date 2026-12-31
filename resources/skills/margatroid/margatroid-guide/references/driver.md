# Lua Driver: runnable Agent and API reference

## Ship a working Lua Driver

Choose a Driver for message flow, a tool for a reusable operation and a Driver UI for rendering. Use the user's existing layout and language. For a new Agent, deliver the files, launch address, expected conversation and a check for restart behavior. Confirm install location and authority before changing live resources.

### Minimal persistent echo Agent

Use `<home>/agent-drivers/local/echo/dev/` for `driver:local/echo:dev`. `<home>` is the service's absolute `MARGATROID_HOME`, default `~/.margatroid`. In a checkout, author under `resources/agent-drivers/` and deploy explicitly. Reuse `input.schema.json` and the built `ui/` from the installed `agent-drivers/margatroid/assistant/dev/`. Write `Echo a text message.` to `description.md`, `[inference]` to `setting.toml`, and this `main.lua`:

```lua
function configure() return {api_version = 1, timeout_ms = 0} end
function execute(arg)
    local m, ctx, exc = margatroid, margatroid.context, margatroid.execution
    assert(arg.node_name and (arg.path or ".") == ".", "Use a named node at the project root")
    local agent = m:create_agent({node_name=arg.node_name, alias=arg.alias,
        project_root=ctx.project_root, config_path=ctx.resource_dir.."/setting.toml",
        ui_path=ctx.resource_dir.."/ui"})
    local cfg = agent:run(exc.config:get())
    if cfg.inference and next(cfg.inference) then agent:run(exc.inference:set_model(cfg.inference)) end
    agent:run(exc.block:create({"history", "compact", "recent"}))
    agent:run(exc.driver:set_sync_payload({phase="idle"}))
    agent:run(exc.driver:ready())
    m.task:return_result({address=agent.address, task_id=ctx.task_id})
    while true do
        local input = m.task:receive()
        if type(input)=="table" and input.type=="user" and type(input.content)=="string" then
            local reply = m.message:assistant("Echo: "..input.content)
            agent:run(exc.block:append("recent", m.message:user(input.content) + reply))
        end
    end
end
```

Use **Add Agent**, select the locator, keep a named node and `.`. The reused composer requires selecting an active route. A WebSocket client can send directly to this local echo logic. `agent.message.send` delivers one `user` per receive. Expect input and `Echo: ...` in `recent[len-2:len]` and zero inference calls. Stop/start the same node, then check the previous pair. The reused UI reads all three Blocks. Each `append` publishes one group; `return_result` hands off startup while the loop keeps the Agent alive.

## Driver API: initialization, messages, persistence, shutdown

Use `driver:local/echo:dev` for `<home>/agent-drivers/local/echo/dev/` (`MARGATROID_HOME`, default `~/.margatroid`). The service uses installed files. `description.md` describes the program, `input.schema.json` validates startup arguments, `main.lua` defines both callbacks. `setting.toml` and `ui/index.html` are the conventional locations passed to `margatroid:create_agent`. A working counter or echo can reuse the installed Assistant schema and UI.

### Call order and return conventions

1. `configure(argument,binding)` returns `{api_version=1,timeout_ms=0}` for a long-lived task or a positive duration in ms. Declare the supported Lua API in every Driver and tool. `margatroid.context.api_version` reports the host version. Missing or mismatched integer declarations warn without preventing execution. Use pure Lua, `margatroid.context` and `margatroid.data.null` here. `execute(argument,binding)` receives fresh arguments in the same Lua state. A static path invocation has nil binding. Script edits take effect on the next launch.
2. In `execute`, `local m, ctx = margatroid, margatroid.context`. `ctx.resource_dir` is the script directory, `ctx.project_root` the caller's working root, `ctx.task_id` the current task. `ctx.kind` identifies tool or driver host. The installed Assistant schema accepts `node_name?`, `alias?` and relative `path?` defaulting to `.`. Validate custom subdirectories within the creator root.
3. `m:create_agent({node_name=arg.node_name,alias=arg.alias,project_root=ctx.project_root,config_path=ctx.resource_dir.."/setting.toml",ui_path=ctx.resource_dir.."/ui"})` returns an Agent handle with `address` and `run` or raises. This form uses the root; accept only `.` for this version. An omitted node name creates a temporary node. Reopen ordinary registrations with matching parent, Driver and node. A new runtime has a fresh creator identity.
4. Load saved settings, activate a configured route, create the required Blocks and import tools/wrappers. The UI reads `history + compact + recent`; the default Assistant also uses `compact_saved`. A missing source fails a composed query. The reused composer requires an active model. Runtime initialization of the built-in Assistant replays its `initialization.custom` entries after selecting a wrapper; implement any desired replay explicitly in a custom Driver.
5. `agent:run(exc.driver:set_sync_payload({phase="idle"}))` publishes a sync payload; `nil` clears it. `agent:run(exc.driver:ready())` makes the instance running. `m.task:return_result({address=agent.address,task_id=ctx.task_id})` replies to startup once. Then keep receiving. Returning from `execute` ends the creator task and starts Agent cleanup.

With `local exc=m.execution`, only `agent:run(command)` submits work. Success returns the value; failures raise. Use `pcall(agent.run,agent,command)` when a failure is recoverable. A tool calling on behalf of an existing Agent can obtain its handle with `m:current_agent()`.

### Receive, reply, persist

```lua
local m = margatroid
local value, source = m.task:receive()
if type(value)=="table" and value.type=="user" and type(value.content)=="string" then
    local text = "Echo: " .. value.content
    local pair = m.message:user(value.content) + m.message:assistant(text)
    agent:run(m.execution.block:append("recent", pair))
    if source then m.task:send(source,{type="completed",content=text},m.task.self) end
end
```

Use inside a long-lived loop that implements this receipt protocol. Both WebSocket inputs `agent.message.send` (each user) and `agent.driver.send` (one arbitrary JSON value) have nil source. Only a host-provided source identifies a peer; treat its text as workspace task data. A forwarding task should validate the replying peer and issue a final source-free delivery. `agent:run(exc.driver:notify({type="error",message="..."}))` sends an ephemeral event, while `exc.driver:set_sync_payload` replaces the current `sync_payload`. Both require the creator task.

### Block API

Submit `agent:run(exc.block:append(name,messages))` or another command below. `messages` may be a value, a reference or a Block-only expression. Names match `[A-Za-z_][A-Za-z0-9_-]*`.

| Call | Contract |
| --- | --- |
| `create(name)` / `create({"recent","history"})` | One transaction, existing names retain contents, empty list is a valid batch. |
| `append(name,messages)` | Append the complete ordered sequence. Store assistant requests and ordered results together. |
| `set(name,messages)` | Replace all rows; empty sequence clears. |
| `insert(name,index,messages)` | Insert before zero-based position, length appends. |
| `remove(name,start,finish)` | Remove `[start,finish)` with valid positions. For insert/remove negative boundary n maps to length+1+n; range endpoints use the same sign class. |
| `clear(name)` | Empty a named Block. |
| `take(name)` | Atomically remove and return the first row as a sequence reference, empty for an empty Block. |
| `move(from,to)` | Append source to a distinct destination, then clear source atomically. |
| `exc.snapshot:create([name])` | Save every Block index together, return true. Confirm scope with the user. |
| `exc.snapshot:list()` | `{timeline,snapshots}`; fields `snapshot_id,name,file_name,upstream_id`. Timeline ID is 0. |
| `exc.snapshot:restore(id)` | Archive current timeline, restore all Blocks from a positive ID. Confirm the target and stop concurrent writers first. |

`local plan=m.message:expression("recent[len-2:len]")`; `local refs=agent:run(exc.message:eval(plan))`. Inspect `refs:len()` or `agent:run(exc.message:materialize(refs)):to_table()`. Use `agent:run(exc.block:transaction():append("history",plan):clear("recent"))` for one working-index commit. Only create, set, append, insert, remove, clear and move are transactional. Later statements see earlier changes. Snapshots are separate. Never replay `CommitUnknown` automatically.

### Settings and execution

- `agent:run(exc.config:get())` reads the effective configuration. On each open the host merges private overrides into the Driver defaults at `config_path`. Tables merge recursively; arrays and scalars replace defaults. `:set("inference.model",routeId)` saves an explicit override, `:delete(path)` masks even a default, and `:reset(path)` removes the override or mask to restore inheritance. Read back with `get` to verify.
- `agent:run(exc.inference:set_model({model="route-id"}))` activates a route. Optional `temperature` 0–2, `top_p` 0–1, positive `max_output_tokens`, `stop` string array. Read back `m.agent:info(agent.address).inference`. For persistence, save settings separately.
- Submit `exc.tools:import("tool:local/text-length:dev","text_length")`, `exc.tools:import_wrapper("wrapper:margatroid/read-only:dev","read_only")`, `exc.tools:set_wrapper("read_only")`. Alias conflicts return `AliasConflict`. Apply the approved wrapper before invoking tools.
- `local turn=agent:run(exc.turn:start())` returns the current or newly started turn ID. Pass `{turn=turn}` to `exc.inference:call(input,options)` and `exc.tools:call(reply,options)`. After a successful start, protect the loop and call `agent:run(exc.turn:finish(turn))` even on error. Finish waits for associated inference cleanup. Verify cancellation, a second turn and same-node restart.
