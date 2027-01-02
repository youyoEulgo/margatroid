# Lua host: task, file, HTTP and registration API

Use `local m = margatroid` in `execute(argument,binding)`. Verify the execution's installed callbacks, target Agent and selected wrapper. `configure` returns `{timeout_ms=...}` before execution, with 0 for long-lived tasks. Use `ctx=m.context` for `kind`, `task_id`, `resource_dir` and optional `project_root`, `call_id`, `alias`, `agent_info`, `workspace`, `turn`, `owner_agent`, `owner_task_id`. Tool inputs and registration binding are separate arguments. Methods below typically return direct Lua values or raise. `m.execution` constructs commands; submit them via `agent:run(command)` using a handle from `m:create_agent(options)` or `m:current_agent()`. Use `pcall` for recoverable failures. `to_table()` returns local data directly.

`ctx.platform` is a host snapshot available even during `configure`. Fields are `os` (e.g. `macos`), `arch` (e.g. `aarch64`), `family` (`unix` or `windows` on desktop) and `separator`. Join paths with `ctx.resource_dir .. ctx.platform.separator .. "main.lua"`.

## Tasks and replies

`target` is `{agent=address,task_id=id}` in this workspace, never a bare ID. Use `ctx.task_address` for this entity. Only tasks on this entity can be read or finished. Use host-issued peer references for replies to a specific execution.

- `m.task:return_result(value)` delivers once. Strings become text; other JSON values encode to text. Explicit `{ok=true,content="...",data={{media_type="image/png",data=base64}}}`; failures use `{ok=false,content="reason"}`. A long-lived task can continue after return. One-shot tools finish with `m.task:finish(m.task.self)`.
- `m.task:receive()` waits for `value,source`; nil source for network input. `m.task:send(target,value,source)` queues one value. Explicit third argument `nil` omits origin or `m.task.self` attaches host identity. Validate the actual peer before accepting a receipt. `m.task:wait_closed(peer)` waits for scope closure/cancel/exit. `m.task:finish(target)` triggers cleanup; references expire after removal.
- `m.task:append_output(value)` appends; `:replace_output(value)` resets the bounded window. `:read_output(target)` returns `{replaced,output,error}`, consumes replacement state and advances the shared cursor. `m.task:list(ctx.task_address)` lists returned and still-active tasks with `task_id,tool_name,has_unread_output,error`. For another entity in the workspace, `m.task:list(address)` returns only `task_id,tool_name`.
- `m.time:sleep(ms)` asynchronously waits for a nonnegative integer number of milliseconds in Driver or tool execution. It returns no values and needs no external process.
- `m:wait(address)` waits for a wake notification. `m:wait_any({input=function() return m.task:receive() end, ...})` takes named zero-argument functions and returns the first completed name and one value. Wrap multiple returns into a table as needed.
- `m:log(level,message,details?)`: debug/info/warn/error, optional object. Use IDs, stages and counts; redact sensitive inputs.

## Agent and registration

- `m.workspace:agents()` gives runtime summaries. `m.agent:info(address)` gives `address,workspace,parent,task_id,project_root,state,turn,inference,model,tools,wrappers,wrapper,data_dir`. Nullable data may be `m.data.null`. `m.agent:data_dir(address)` returns the storage path. `:creator(address)` gives a trusted same-workspace peer. `:stop(address)` requests shutdown; confirm completion with lifecycle state.
- Use `agent:run(m.execution.config:get())` for the current Agent’s effective configuration. `:set(path,value)` saves an override, `:delete(path)` masks a key and `:reset(path)` restores inheritance. Keep private values out of peer replies. Block restore does not roll back overrides.
- `agent:run(m.execution.tools:import(address,alias))` imports a static tool. Submit `import_wrapper` and `set_wrapper` through the same domain. `m.tools:register({agent=address,tools={definition}})` dynamically registers a whole batch. A definition requires `alias`, absolute `script_path`, one of `description`/absolute `description_path`, one of object `input_schema`/absolute `schema_path`. Optional `binding` is public metadata passed as the second callback argument. `lifetime={agent=address,task_id=id}` ties removal to that task; omission follows the Agent. Resolve alias conflicts before publishing. Example for a trusted resource directory:

```lua
local m = margatroid
local root = m.context.resource_dir
m.tools:register({tools={{alias="lookup",script_path=root.."/lookup.lua",
    description="Look up a local project note.",
    input_schema={type="object",properties={key={type="string"}},required={"key"}}}}})
```

## Files and data

Relative paths start at the working root. Check the wrapper and authorized scope. `m.files:info(path)` returns `path,kind,size` and optionally `resolved_path,modified_at_ns`. `:list(path)` returns immediate entries with `name`. `:read(path)` returns bytes, `:write(path,bytes)` writes content, `:create_directory(path,recursive)` creates directories. `:matches(path,pattern)` uses globset syntax. `m.text:search(pattern,content)` uses Rust byte regex; for each range use `content:sub(hit.start+1, hit["end"])`.

`m.data:encode(format,value)` / `:decode(format,content)` support json, yaml, toml and base64. Base64 converts bytes. Use contiguous Lua arrays starting at 1, string keys for objects, `m.data.null` for explicit null and `m.data:decode("json","{}")` for an empty object. `m.data:image_prepare(bytes,{max_dimension=1280,target_bytes=307200,quality=80})` returns bytes `data`, `media_type`, `width,height,original_width,original_height,original_bytes`. Use `data` for images, audio, video and PDF. Encode the bytes as plain standard Base64 without a data URL prefix (10 MiB encoded per item, 8 items and 20 MiB decoded per inference message).

## Processes and HTTP

`m.process:start(program,arguments)` takes an executable path and argv array, relative to the project or absolute. `p:write(bytes)` writes stdin. Drain `p:read()` and `p:read_stderr()` concurrently for large output. Each returns `{data,eof}` up to 8192 bytes. `p:wait()` returns `{exit_code,signal}` with the relevant field set. `p:close()` requests termination and waits for cleanup.

`m.http:request({url=...,method="GET",headers={{name="Accept",value="application/json"}},timeout_ms=30000,max_response_bytes=8388608})` returns `{status,headers,body}` including 3xx/4xx/5xx. Handle redirects and compression explicitly. Methods GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS. Body bytes allowed for POST/PUT/PATCH/DELETE/OPTIONS. Max 8 concurrent requests per execution, 8 MiB body, 128 headers and 64 KiB each direction, response up to 16 MiB. Timeout 1–120000 ms bounded by task deadline. Transport errors and limit violations raise Lua errors.
