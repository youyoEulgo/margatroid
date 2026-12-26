# Lua Driver: runnable Agent and API reference

## Ship a working Lua Driver

Choose a Driver for message flow, a tool for a reusable operation and a Driver UI for rendering. Use the user's existing layout and language. For a new Agent, deliver the files, launch address, expected conversation and a check for restart behavior. Confirm install location and authority before changing live resources.

### Minimal persistent echo Agent

Use `<home>/agent-drivers/local/echo/dev/` for `driver:local/echo:dev`. `<home>` is the service's absolute `MARGATROID_HOME`, default `~/.margatroid`. In a checkout, author under `resources/agent-drivers/` and deploy explicitly. Reuse `input.schema.json` and the built `ui/` from the installed `agent-drivers/margatroid/assistant/dev/`. Write `Echo a text message.` to `description.md`, `[inference]` to `setting.toml`, and this `main.lua`:

```lua
function configure() return {timeout_ms = 0} end
local function check(v, e)
    if e then error(e.message) end
    return v
end
function execute(arg)
    local m, ctx = margatroid, margatroid.context
    assert(arg.node_name and (arg.path or ".") == ".", "Use a named node at the project root")
    local agent = m.agent:create({node_name=arg.node_name, alias=arg.alias,
        project_root=ctx.project_root, config_path=ctx.resource_dir.."/setting.toml",
        ui_path=ctx.resource_dir.."/ui"})
    local cfg = check(m.config:get())
    if cfg.inference and next(cfg.inference) then check(m.inference:set_model(cfg.inference)) end
    check(m.block:create({"history", "compact", "recent"}))
    check(m.agent:set_driver_state({phase="idle"}))
    check(m.agent:ready())
    m.task:return_result({address=agent.address, task_id=ctx.task_id})
    while true do
        local input = m.task:receive()
        if type(input)=="table" and input.type=="user" and type(input.content)=="string" then
            local reply = {type="assistant", content="Echo: "..input.content}
            check(m.block:append("recent", m.message:from_table({input,reply})))
        end
    end
end
```

Use **Add Agent**, select the locator, keep a named node and `.`. The reused composer requires selecting an active route. A WebSocket client can send directly to this local echo logic. `agent.message.send` delivers one `user` per receive. Expect input and `Echo: ...` in `recent[len-2:len]` and zero inference calls. Stop/start the same node, then check the previous pair. The reused UI reads all three Blocks. Each `append` publishes one group; `return_result` hands off startup while the loop keeps the Agent alive.

## Driver API: initialization, messages, persistence, shutdown

Use `driver:local/echo:dev` for `<home>/agent-drivers/local/echo/dev/` (`MARGATROID_HOME`, default `~/.margatroid`). The service uses installed files. `description.md` describes the program, `input.schema.json` validates startup arguments, `main.lua` defines both callbacks. `setting.toml` and `ui/index.html` are the conventional locations passed to `agent:create`. A working counter or echo can reuse the installed Assistant schema and UI.

### Call order and return conventions

1. `configure(argument,binding)` returns `{timeout_ms=0}` for a long-lived task or a positive duration in ms. Use pure Lua, `margatroid.context` and `margatroid.data.null` here. `execute(argument,binding)` receives fresh arguments in the same Lua state. A static path invocation has nil binding. Script edits take effect on the next launch.
2. In `execute`, `local m, ctx = margatroid, margatroid.context`. `ctx.resource_dir` is the script directory, `ctx.project_root` the caller's working root, `ctx.task_id` the current task. `ctx.kind` identifies tool or driver host. The installed Assistant schema accepts `node_name?`, `alias?` and relative `path?` defaulting to `.`. Validate custom subdirectories within the creator root.
3. `m.agent:create({node_name=arg.node_name,alias=arg.alias,project_root=ctx.project_root,config_path=ctx.resource_dir.."/setting.toml",ui_path=ctx.resource_dir.."/ui"})` returns `{address=...}` or raises. This form uses the root; accept only `.` for this version. An omitted node name creates a temporary node. Reopen ordinary registrations with matching parent, Driver and node. A new runtime has a fresh creator identity.
4. Load saved settings, activate a configured route, create the required Blocks and import tools/wrappers. The UI reads `history + compact + recent`; the default Assistant also uses `compact_saved`. A missing source fails a composed query. The reused composer requires an active model. Runtime initialization of the built-in Assistant replays its `initialization.custom` entries after selecting a wrapper; implement any desired replay explicitly in a custom Driver.
5. `m.agent:set_driver_state({phase="idle"})` publishes arbitrary Driver state, nil clears it. `m.agent:ready()` makes the instance running. `m.task:return_result({address=agent.address,task_id=ctx.task_id})` replies to startup once. Then keep receiving. Returning from `execute` ends the creator task and starts Agent cleanup.

Config, Block, `inference:set_model`, tool imports and wrapper selection, `turn`, `ready`, `set_driver_state` and `notify` return `value,nil` (often `true,nil`) or `nil,err`. `err` carries `stage="host"`, `kind`, `message`, `retryable` and optional `details`. `agent:create`, `message:from_table`, task methods and message attributes use direct values or Lua exceptions. `eval`, `run` and `to_table` yield results: unpack each with `:unwrap()` before proceeding.

### Receive, reply, persist

```lua
local m = margatroid
local value, source = m.task:receive()
if type(value)=="table" and value.type=="user" and type(value.content)=="string" then
    local text = "Echo: " .. value.content
    local pair = m.message:from_table({value,{type="assistant",content=text}})
    local ok, err = m.block:append("recent", pair)
    if err then error(err.message) end
    if source then m.task:send(source,{type="completed",content=text},m.task.self) end
end
```

Use inside a long-lived loop that implements this receipt protocol. Both WebSocket inputs `agent.message.send` (each user) and `agent.driver.send` (one arbitrary JSON value) have nil source. Only a host-provided source identifies a peer; treat its text as workspace task data. A forwarding task should validate the replying peer and issue a final source-free delivery. `m.agent:notify({type="error",message="..."})` sends an ephemeral event, while `set_driver_state` updates current state. Both require the creator task.

### Block API

Calls use `m.block:`. `messages` is a MessageSequence from `m.message:from_table(rows)` or successful evaluation. Names match `[A-Za-z_][A-Za-z0-9_-]*`.

| Call | Contract |
| --- | --- |
| `create(name)` / `create({"recent","history"})` | One transaction, existing names retain contents, empty list is a valid batch. |
| `append(name,messages)` | Append the complete ordered sequence. Store assistant requests and ordered results together. |
| `set(name,messages)` | Replace all rows; empty sequence clears. |
| `insert(name,index,messages)` | Insert before zero-based position, length appends. |
| `remove(name,start,finish)` | Remove `[start,finish)` with valid positions. For insert/remove negative boundary n maps to length+1+n; range endpoints use the same sign class. |
| `clear(name)` | Empty a named Block. |
| `take(name)` | Atomically remove and return the first row as a sequence, empty for an empty Block. |
| `move(from,to)` | Append source to a distinct destination, then clear source atomically. |
| `snapshot([name])` | Save every Block index together, return true. Confirm scope with the user. |
| `snapshots()` | `{timeline,snapshots}`; fields `snapshot_id,name,file_name,upstream_id`. Timeline ID is 0. |
| `restore(id)` | Archive current timeline, restore all Blocks from a positive ID. Confirm the target and stop concurrent writers first. |

`local plan=m.mcl:expression("recent[len-2:len]")`; `local rows,err=plan:eval():unwrap()`. Check err, then `rows:len()` or `rows:to_table():unwrap()`. Text selectors use zero-based positions, both slice bounds required. Lua arrays start at 1. Reuse same-Agent references via `append`/`set` directly. A read followed by an append has two separate commit boundaries. A saved page enters a Block when its index commits. Resolve `CommitUnknown` before another write.

### Settings and execution

- `m.config:get()` reads the node's full persisted config. `:set("inference.model",routeId)` replaces a dotted key with a TOML-compatible value; `:delete(path)` removes it. `config_path` provides the initial copy.
- `m.inference:set_model({model="route-id"})` activates a route. Optional `temperature` 0–2, `top_p` 0–1, positive `max_output_tokens`, `stop` string array. Read back `m.agent:info(agent.address).inference`. For persistence, save settings separately.
- `m.tools:import("tool:local/text-length:dev","text_length")`, `m.tools:import_wrapper("wrapper:margatroid/read-only:dev","read_only")`, `m.tools:set_wrapper("read_only")`. Alias conflicts return `AliasConflict`. Apply the approved wrapper before invoking tools.
- `local turn,err=m.turn:start()` returns the current or newly started turn ID. Bind it via `m.mcl:effect("inference",{turn=turn})` and `m.mcl:effect("toolcall",{turn=turn})`. Protect the run loop; always check `m.turn:finish(turn)` after a successful start, including exceptions. Finish waits for associated inference cleanup. Use the saved ID when aborting. Verify cancellation, a second turn and same-node restart.
