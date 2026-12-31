# WebSocket API: requests, replies and pushes

## WebSocket: connect, discover, start, configure and display

Use the injected `window.__MARGATROID_DRIVER__.endpoint` in a Driver page, or a trusted `/ws` endpoint (default `ws://127.0.0.1:3939/ws`). The shell and embedded page use separate connections. Confirm authority for lifecycle or configuration changes. Model files and registration arguments may contain credentials.

### Envelope

```json
{"type":"connection.register","id":"r1","message":{"client_type":"webui","name":"example-window"}}
```

```json
{"type":"connection.register.result","id":"r1","success":true,"client":{"name":"example-window","client_type":"webui"}}
```

Register first on every connection. Omit `name` for an assigned name. Match `{type,id,message}` to one reply with the same `id`. IDs are visible strings up to 512 UTF-8 bytes, unique while pending per socket. `X.req` returns `X.res`; operation `X` returns `X.result`. Successful queries expose fields at the top level. A failed response carries `success:false,error:{code,message,details?}`. Syncs and notifications are independent, may interleave and have their own targets. Verify actual state before repeating a write after a timeout. In signatures below `?` means optional and `|null` means explicitly nullable.

### Resolve the four identifiers

- `workspace.req {}` → `workspace.res.workspaces[]`: `{address,alias,project_root,status,agents}`. A registration's `id` is persistent. Its `category` is `normal`, `temporary` or `archived`; use `agent_id` for renaming. `workspace.sync` replaces the whole list. Check `agents[].database` (`version`, `current_version`, `status`) before starting. Only `compatible` can start. For `upgrade_required`, obtain explicit permission, then send `agent.database.upgrade {workspace,agent_id,from_version,to_version}` for the stopped normal Agent. Check `.result.success` and refresh before starting.
- `agent.req {}` → `agent.res.agents[]`: `{address,workspace,status,creator,sync_payload,model,tools,wrappers,wrapper,error}`. `status`: starting/running/closing. `agent.sync` replaces this runtime list. Bind the running node's absolute `address` (e.g. `/project/assistant`) and `creator:{address,task_id}`. Discard old requests on a new identity.
- `resource.req {type?,scope?,name?}` → `resource.res.resources[]` with `address,type,scope,name,tag,path,tool_path`. Exact filters combine. Kinds: driver/tool/message/wrapper. Resource locators look like `driver:local/counter:dev`. For a new Driver launch use the returned absolute `tool_path` for the chosen tag.
- `node_name` is the single local segment, e.g. `counter`. Alias is a label. `workspace.create {address,alias,project_root}` uses one root segment and an existing absolute project path on the server.

### Lifecycle writes

Check `success` on each matching `.result` and confirm the appropriate list separately.

```json
{"type":"agent.start","id":"a1","message":{"mode":"new","workspace":"/project","tool_path":"/srv/margatroid/agent-drivers/local/counter/dev/main.lua","arguments":{"node_name":"counter","alias":"Counter","path":"."}}}
```

```json
{"type":"agent.start","id":"a2","message":{"mode":"existing","workspace":"/project","node_name":"counter"}}
```

These are alternative shapes. `new` takes arguments defined by the Driver schema. `existing` uses the saved Driver and current registration. Start success confirms the Driver call. Wait for the active instance's `running` state before sending. `agent.stop {address}` closes the creator and bound Agents. Restart with `existing` after closure. `agent.archive {workspace,node_name}` closes and archives the ordinary registration, releasing the name. `workspace.delete {address}` removes management data including archives, leaving project files. Obtain explicit scope confirmation before destructive actions.

`workspace.rename {address,alias}` and `agent.rename {workspace,agent_id,alias}` update labels only. Agent alias `null` clears it. Read the new state from `workspace.sync` or a fresh query.

### UI delivery

`agent.ui.req {address}` → `agent.ui.res` with `address,ui`. `ui:null` means missing directory on success. `AgentUiNotReady` means initial read pending. `agent.ui.sync` carries `address,ui,error`; a recovery can repeat a prior content hash. Bundle `ui = {entry:"index.html",revision,files:[{path,media_type,data}]}`. Paths are relative, bytes standard Base64. Compare `revision` for equality. Load only trusted content. In the body read `const {endpoint,address}=window.__MARGATROID_DRIVER__`. A fresh frame registers its own socket. Asset changes remount the page; preserve needed state outside the frame.

### Configuration

- `model.config.req {}` → `model.config.res.content` is shared TOML. `model.config.update {content}` replaces the entire document (UTF-8 ≤1 MiB). `model.config.sync` provides current `content,error`. Preserve unrelated routes and provider tables. Keep raw values and credential-bearing errors out of logs.
- The following `agent.*` operations all take `message.address` and return `success:true,data` or a structured error. `agent.config.get` → effective object (Driver defaults merged with saved overrides). `agent.config.set {path,value}` saves an override at a dotted path. `agent.config.delete {path}` masks the path, including any default. Both return true. Use Lua `exc.config:reset(path)` to restore inheritance.
- `agent.config.read` → `{content,revision}` generated from effective TOML. `agent.config.update {content,revision}` → true. Send the entire edited document (UTF-8 ≤1 MiB) with the returned revision. Only field changes persist; removing a field masks it. Formatting and comments are discarded. On `ConfigConflict` preserve the draft, reload and reconcile first.
- `agent.model.set {parameters}` → true, runtime only. `parameters.model` is a configured route ID. Optional temperature 0–2, top_p 0–1, positive max_output_tokens and stop string array. To persist: set `inference.model`, read full `data.inference`, then activate it. Check `agent.res` for the effective model.
- `agent.wrapper.set {alias}` → true. Choose from registered `wrappers`; `alias:null` clears the runtime choice. Persist separately via `execution.wrapper` set/delete. Report activation and persistence individually.

## Messages, Blocks, tools, turns and diagnostics

All operations below take `message.address` plus the listed fields. Named operations return `data` on success.

### Send and refresh

```json
{"type":"agent.message.send","id":"s1","message":{"address":"/project/counter","messages":[{"type":"user","content":"Hello"}]}}
```

```json
{"type":"agent.message.send.result","id":"s1","success":true,"data":true}
```

```json
{"type":"agent.block.sync","address":"/project/counter","revision":5}
```

```json
{"type":"agent.evaluate","id":"e1","message":{"address":"/project/counter","expression":"recent[len-2:len]"}}
```

```json
{"type":"agent.evaluate.result","id":"e1","success":true,"data":[{"type":"user","content":"Hello"},{"type":"assistant","content":"Echo: Hello","tool_calls":[]}]}
```

A nonempty `user` batch is delivered in order to the creator. `agent.driver.send {value}` delivers one arbitrary JSON value; the built-in Assistant accepts `{type:"continue"}` and `{type:"compact"}`. Success means queued. Driver logic controls persistence and inference. `agent.driver.notify` sends one transient `{address,value}`. For durable history, reevaluate after `agent.block.sync` for this address. Its numeric `revision` is an instance change counter. Coalesce reads and discard results invalidated mid-read.

`agent.evaluate {expression}` is read-only. Text limit 16 KiB; sources total ≤65,536 messages before slicing. Use `(history + compact + recent)[len-50:len]` for the Assistant, `[len-100:len-50]` on the same parenthesized sequence for the previous page. Positions are zero-based integer N ≥0, len or len±N. Supply both endpoints; slices clamp and exclude the end. Keep duplicates. `recent[len-1:len]` tolerates an empty source. Preserve tool groups when constructing model context.

### Message shapes and explicit tools

`type` is system/user/assistant/tool_call. `content` is a string required on system/user/tool_call. User and tool result `data` may carry `{media_type,data}` media with Base64 bytes. Preserve optional `tag` and `extension` objects. Persisted assistant needs meaningful text or valid calls. Optional `reasoning`, `usage`, `request_id`, `stop_reason`. Use array order. The host assigns page `created_at_ms`. `sequence` belongs to stream/log envelopes only.

`agent.tool.import {alias,locator}` → true. Alias matches `[A-Za-z_][A-Za-z0-9_-]*`; locator example `tool:local/text-length:dev`. For a permitted explicit call use exactly one assistant, JSON-string arguments, optional `turn` (omit for independent execution):

```json
{"type":"agent.tool.call","id":"t1","message":{"address":"/project/counter","messages":[{"type":"assistant","tool_calls":[{"id":"c1","tool_name":"text_length","arguments":"{\"text\":\"Lua!\"}"}]}]}}
```

The result's `data` is an ordered array of `tool_call` messages. Pair `tool_call_id` with `id` and inspect `tool_name,content,failed` for each item. The caller handles any persistence. Tool-level failure can accompany request success.

### Edit and restore

- `agent.block.create {block}` → true. Names follow alias syntax. `agent.block.read {block}` → `{messages,revision}` full ordered array, 64 lowercase hex version.
- `agent.block.edit {block,index,revision,messages}` → true. Use an existing zero-based index and version from the same full read. One replacement row, or `[]` for deletion. `BlockConflict`: preserve draft, reread and confirm the intended row. A sliced view's positions and sync counters serve other purposes.
- `agent.block.set {block,messages}` replaces the whole list, `[]` clears. `agent.block.append {block,messages}` appends directly. Both return true; the Driver mailbox is separate.
- `agent.block.snapshot {name?}` → true. `agent.block.snapshots {}` → `{timeline,snapshots}`, entries have `snapshot_id,name,file_name,upstream_id`. `agent.block.restore {id}` takes a positive snapshot ID inside message and returns true. Restoration archives the current timeline and switches all Blocks. Confirm authority, scope and active writes first.

### Observe and control

- `agent.turn.req` → `agent.turn.res.state:{address,turn}`. `agent.turn.sync` carries `{address,turn}`. Idle turn is null. `agent.turn.start` returns the current/new turn string. `agent.turn.finish {turn}` → true after cleanup. `agent.turn.abort {turn}` checks the captured target and turn; inspect `.result.success` and refresh state. The Assistant manages ordinary chat turns itself.
- `agent.message.chunk.sync` carries address, nullable turn and tag, generation, strictly increasing positive sequence and cumulative content/reasoning. Replace previews by generation. `agent.message.full.sync` has address, turn, tag, generation and complete assistant message. Finalize preview; reload history from Blocks. Preserve identical rows and ignore late chunks for completed generations.
- `agent.task.req` → `agent.task.res.tasks`, updated by `agent.task.sync`. Replace the list and each output window. `returned` means result delivered; task can still run.
- `agent.usage.req` → `agent.usage.res` and `agent.usage.sync` supply address, revision and cumulative usage. Replace on newer revisions for the same instance. `inference_count` counts commits. Cache hit rate uses `cache_hit_tokens / cache_reported_input_tokens` when denominator is positive.
- `agent.log.req {limit?,before_sequence?,after_sequence?}` → `agent.log.res` with address, records, next_before_sequence and next_after_sequence. Default 50, bounds exclusive, rows ascending. `agent.log.sync` adds records. Merge by target and log sequence. Check Activity, `agent.driver.notify` and Driver phase for failures after delivery.
