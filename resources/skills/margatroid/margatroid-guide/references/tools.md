# Tools: execution policy, authoring and testing

## Match the operation to its execution environment

Resolve the user's goal, Agent, working directory and approved scope from context. Choose the tool yourself unless the user has specified one. Preserve the user's sandbox choice. For a walkthrough, start with ordinary language, then explain the recorded call.

Use the exposed pair: `bash_exec` / `bash` on Unix or `pwsh_exec` / `pwsh` on Windows. Use PowerShell syntax on Windows. If a command depends on the version, check `$PSVersionTable.PSVersion` first. Single commands take `{"cmd":"..."}`; interactive tools take `{}` and return a task ID for `task_send`, `task_read` and `task_finish`. The Assistant loads `[tools]` and the local `[platform_tools.<family>]` group. Package export omits the platform groups; import restores the destination Driver defaults.

### Inspect before writing

- `list_dir` lists one level, `glob` matches names, `grep` searches contents, and `read_file` returns numbered text. Example: `{"path":"note.txt"}`. Resolve relative paths from the Agent directory. Tool results may reach the configured model provider.
- For an authorized edit, read the target, match one exact span with `edit`, then check the changed text. `write_file` replaces the whole target. For a demonstration, confirm a fresh path and harmless content first. Verify the returned `path`, `bytes` and actual contents.

### Diagnose Permission denied

**Driver → Resources Panel → Tools** lists registered aliases. **Sandbox** chooses how newly launched tools execute. **Info → Wrapper** shows the active selection. A listed write tool can still hit a read-only policy.

- `read_only`: review allowed files; writes and networking are restricted.
- `workspace_write`: edit inside the current working directory and permitted temporary locations such as `/tmp`; network access follows the policy. Both built-in wrappers allow some reads outside the project.
- `No Sandbox`: use the service account's operating-system permissions directly. Leave this choice to the user after explaining the scope.

Wrapper locators are portable. Unix resolves `main.sh`; Windows resolves `main.cmd` under the same tag. The Windows CMD wrapper uses Microsoft MXC ProcessContainer. Check `bin/wxc-exec.exe --probe`, the local policy and the actual tool in a desktop session. SSH sessions can fail during DLL initialization even when the capability probe succeeds. Keep the selected isolation boundary on failure. Job Objects track process lifetime only.

Check the path, OS permissions, wrapper policy and task launch time. Existing terminals keep their launch policy. Ask before closing an active task or retrying a write. A checkmark confirms the active choice. `saved for restart` confirms persistence. If saving fails, compare the active wrapper with `execution.wrapper`; selecting the same entry retries the save. Report the concrete result and the smallest next check.

## Create a reusable Lua tool

Use a tool for an individual capability. The Driver decides when to run it and which results enter the conversation. Example: `<home>/tools/local/text-length/dev/` gives `tool:local/text-length:dev`; `<home>` defaults to `~/.margatroid`. A checkout uses `resources/tools/` before deployment. Use the actual authorized resource root.

`description.md` (plain UTF-8 text):

```text
Count Unicode code points and UTF-8 bytes in text, including punctuation and spaces. Use to check title length.
```

`input.schema.json`:

```json
{"type":"object","properties":{"text":{"type":"string","minLength":1,"description":"Text to measure"}},"required":["text"],"additionalProperties":false}
```

`main.lua`:

```lua
function configure() return {timeout_ms=5000} end
function execute(argument, binding)
    local m, text = margatroid, argument.text
    local n, pos = utf8.len(text)
    if n then
        m.task:return_result({ok=true,content=string.format("%d code points, %d bytes",n,#text)})
    else
        m.task:return_result({ok=false,content="Check UTF-8 at byte "..pos})
    end
    m.task:finish(m.context.task_id)
end
```

**Test first:** In a trusted test Agent, Advanced → Tools → Import tool, set Alias `text_length` and Locator `tool:local/text-length:dev`. Call with `{"text":"Lua!"}` → `4 code points, 4 bytes`. `{"text":"café"}` with precomposed é yields `4 code points, 5 bytes`. Test omitted `text` against the schema. Manual calls show tool results directly. For an Assistant, a normal user question allows the model to select the tool.

**Driver integration:** after `agent:create` and before `agent:ready`, import once per instance. Approve tool scope and wrapper first. Trigger the helper only after successful import.

```lua
local m = margatroid
local ok, err = m.tools:import("tool:local/text-length:dev", "text_length")
if err then error(err.message) end
local function measure(text, callId)
    local request = m.message:from_table({{type="assistant",tool_calls={{
        id=callId, tool_name="text_length", arguments=m.data:encode("json",{text=text})
    }}}})
    local results, failure = request:run(m.mcl:effect("toolcall")):unwrap()
    if failure then return nil, failure.message end
    local rows, exportError = results:to_table():unwrap()
    if exportError then return nil, exportError.message end
    if rows[1].failed then return nil, rows[1].content end
    return rows[1].content, nil
end
```

The example runs independently of any turn. Inside a turn, pass `{turn=turn}` as effect options. Each `arguments` is JSON text. Match `tool_call_id` to the request ID. Tool results preserve input order. Inspect `failed` even for a successful batch. A tool task returns once; a server tool can keep receiving after `return_result`, while a one-shot tool finishes. Import captures description and schema; execution reads the current script. Refresh metadata via a fresh registration on restart. A previous execution may have changed files even when its reply was lost.
