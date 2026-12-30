# Margatroid documentation

English · [简体中文](../README.md) · [Project overview](../../README.en.md)

## Get started

If you're new to Margatroid, start with Chapter 1. For installation commands, updates, or data directory locations, go straight to the [installation guide](install.md).

1. [Start your first Assistant](01-first-assistant.md) — Install the app, configure a model, and start a conversation.
2. [Get to know Margatroid](02-overview.md) — Follow a file read to see how the assistant works.
3. [Server configuration and access control](03-server.md) — Change the listening port and allow connections from other devices.
4. [Manage workspaces and Agents](04-workspace.md) — Assign project directories and manage multiple assistants.
5. [Models and inference](05-models.md) — Switch routes, configure thinking, and check usage.
6. [Tools and execution permissions](06-tools.md) — Inspect calls and choose a sandbox.
7. [Memory and snapshots](07-memory.md) — Save, restore, and compact conversations.
8. [Multi-Agent collaboration](08-collaboration.md) — Delegate tasks and use temporary subagents.
9. [Skills and MCP](09-extensions.md) — Add guides and external tools.

## Developer guide

These tutorials use a running Margatroid server and a separate test workspace. The Lua and frontend examples assume you're familiar with the respective languages.

| Tutorial | What you'll build or explore | Prerequisites |
| --- | --- | --- |
| [10. Messages, Blocks, and expressions](10-message-expressions.md) | Reconstruct a tool call and distinguish displayed history from model input. | An Assistant with an existing conversation |
| [11. Write a Driver in Lua](11-lua-driver.md) | Build a restartable counter, [write a tool](11-lua-driver.md#write-a-tool-for-the-counter), and [call a model](11-lua-driver.md#have-the-counter-call-a-model). | Lua and message sequences |
| [12. WebSocket API and custom UIs](12-driver-ui.md) | Connect to the counter, handle asynchronous delivery and invalidation, and refresh data. | Browser JavaScript; standalone clients can start with the protocol reference |
| [13. Message storage and redirect-on-write](13-data.md) | Track shared message pages through edits, deletion, and snapshot restoration. | Blocks and expressions; optional read-only SQLite queries |
| [14. Architecture overview](14-architecture.md) | Follow a message from the browser through Lua and storage to two views. | The counter example; Rust to run integration tests |

## API references

| Topic | Reference |
| --- | --- |
| Message fields, expression syntax, evaluation, inference, and tool calls | [Messages and expressions](reference-messages.md) |
| Driver entry points, tasks, tool imports, configuration, Blocks, snapshots, and turns | [Lua Driver](reference-driver.md) |
| The `margatroid` global, tasks, files, processes, and HTTP | [Lua host guide](../../resources/skills/margatroid/margatroid-guide/references/lua-host.md) · [Full API in Chinese](../../crates/margatroid/lua_runtime/README.md) |
| Client registration, requests, results, notifications, and version conflicts | [WebSocket API](reference-websocket.md#api-index) |
| Workbench integration, UI resources, and client state | [Driver UI](12-driver-ui.md#connecting-to-the-workbench) |

## References for assistants

Register [margatroid-guide](../../resources/skills/margatroid/margatroid-guide/SKILL.md) as shown in [Chapter 9](09-extensions.md). The assistant can then read [individual guides](../../resources/skills/margatroid/margatroid-guide/references) as needed: `references/driver.md` for a Lua Driver, `references/inference.md` for models and tools, or `references/websocket.md` for the protocol.
