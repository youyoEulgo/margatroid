---
name: margatroid-guide
description: >-
  Use Margatroid, build Lua Drivers and tools, implement a WebSocket UI, or diagnose Agent behavior.
  Choose one path from the enum directly. Use {} for orientation.
  references/server.md covers bind and LAN; references/workspace.md covers Agents and delegation;
  references/models.md covers routes; references/tools.md covers sandbox and Lua tools;
  references/extensions.md covers Skill and MCP; references/storage.md covers memory and snapshots;
  references/messages.md covers expressions and message types; references/driver.md is the runnable Driver and lifecycle API;
  references/inference.md runs a model and tools; references/lua-host.md covers Lua host APIs;
  references/driver-ui.md has a working page; references/websocket.md covers wire fields;
  references/architecture.md traces Rust execution.
---

# Margatroid

Answer in the user's language. For an implementation, deliver the smallest working change and an observable check. For guidance, lead with the requested action. Use existing context before asking for missing values. Respect the user's file scope, sandbox, model choice and approval for state changes.

## Choose one domain

Call `margatroid-guide` with the exact path, for example `{"path":"references/inference.md"}`. Every file is a standalone working guide. Pick the file that solves the immediate task. Fetch a second file only for a separate concern.

| Task | Path |
| --- | --- |
| Ports, IP allowlist, phone access, 403, Offline | [references/server.md](references/server.md) |
| Create, resume, rename, delegate, collect and close children | [references/workspace.md](references/workspace.md) |
| Provider, route ID, thinking, persistence, usage | [references/models.md](references/models.md) |
| Choose a sandbox, package a Lua tool, import and invoke it | [references/tools.md](references/tools.md) |
| Skill frontmatter, resource inventory, startup replay, MCP | [references/extensions.md](references/extensions.md) |
| Inspect memory, compact, restore, understand RoW and backups | [references/storage.md](references/storage.md) |
| Select messages, page history, pair tool results, submit Agent commands | [references/messages.md](references/messages.md) |
| Build an echo Agent, manage lifecycle, settings and Blocks | [references/driver.md](references/driver.md) |
| Build a complete model and tool loop with bounded history | [references/inference.md](references/inference.md) |
| Lua files, HTTP, processes, task messaging, dynamic tools | [references/lua-host.md](references/lua-host.md) |
| Implement an embedded page, handle live updates and drafts | [references/driver-ui.md](references/driver-ui.md) |
| Look up WebSocket fields, operations, replies and pushes | [references/websocket.md](references/websocket.md) |
| Find the responsible Rust module and a targeted test | [references/architecture.md](references/architecture.md) |

## Fast checks

- **Setup:** start the service, open the displayed address, add a model route in Settings → Models, create a workspace from a server-side directory, add `driver:margatroid/assistant:dev`, then select its route. Keep credentials in the local settings UI.
- **Resource vs instance:** `driver:local/echo:dev` resolves under `<home>/agent-drivers/local/echo/dev/`; `/project/echo` addresses an Agent. `<home>` is the service's `MARGATROID_HOME` or `~/.margatroid`. A checkout's `resources/` is the deployment source.
- **Stale answer:** a successful send confirms queuing. Compare Activity, the actual Block, `agent.block.sync` and the view query. `recent[len-1:len]` is an empty-safe read. Confirm the target before any repeat write.

## Explain a turn

### Pick the right observation

- **Which assistant?** Select the sidebar row and open **Info**. `/project/assistant` identifies a running node under workspace `/project`. Its alias is a display label. **Model** shows a local route ID. Each Agent has its own conversation and settings.
- **Where did a file come from?** A workspace points at a project directory on the server. The Agent's subdirectory sets the starting point for relative paths. Compare it with the returned path and line numbers. A file read can send its contents to the selected model service; use a small, shareable fixture for demonstrations.
- **Who decided to read it?** The Assistant Driver sends context to the model. The model can request a tool. The Driver runs that request and sends the result back for another inference. Custom Drivers can answer locally.

### Demonstrate with a file

For a tutorial, have the user put `Margatroid` in `note.txt` and ask “What does note.txt say?” For a request to actually read the file, use `read_file` with `{"path":"note.txt"}` and answer from the returned text. Mention tool names when explaining the trace. The user can describe the goal in ordinary language.

Expand **1 tool call → read_file**. Compare **Info → Usage → Inferences** before and after. A tool request and final answer often mean two calls in one turn. Report the observed delta; other calls also contribute. A follow-up can reuse the previous result. For current file contents, read the file again.
