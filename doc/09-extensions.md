# Chapter 9: Skills and MCP

[简体中文](zh-CN/09-extensions.md)

To have the assistant review code against your project's standards, write those standards up as a Skill. To let it look up live data from a ticket tracker, calendar, or another system, connect an MCP server.

**MCP**: A communication protocol that lets assistants discover and call external tools. The program that provides those tools is called an MCP server.

## 1. Add a Skill to the assistant

**Skill**: A guide for the model that explains how to handle a particular kind of task.

Margatroid's user and developer guides come packaged as an English-language Skill named `margatroid-guide`. Open `~/.margatroid/skills/margatroid/` and copy the entire `margatroid-guide` folder into the `project` directory from Chapter 1. If you use a custom application directory, start at `$MARGATROID_HOME/skills/margatroid/` instead.

Here's the entry file and a selection of frequently used reference files:

```text
project/
└── margatroid-guide/
    ├── SKILL.md
    └── references/
        ├── server.md
        ├── models.md
        ├── tools.md
        ├── driver.md
        └── …
```

In the workbench, select the `assistant` whose working directory is `project` and send:

> Please register this Skill for the current assistant: margatroid-guide/SKILL.md

Expand the `skill_register` call and check the returned `alias` and `files`. The `alias` is the tool name, `margatroid-guide`. The `files` list includes the entry file and references for each topic. You'll find the tool under **Resources Panel → Tools**.

You can also supply the absolute path of the installed `SKILL.md` directly. Keep the whole directory in place after registration. The assistant reads the files from the registered location.

## 2. Ask the assistant to walk you through a task

You can ask in Chinese as usual. Here's an example in English:

> I want to access Margatroid on my computer from my phone. What should I do first?

The model can see the description of `margatroid-guide` and the list of available files. It can read the server configuration guide directly and answer your question in Chinese. Expand the tool call to see its arguments. For example:

```json
{"path":"references/server.md"}
```

Now ask, “Help me write a Lua tool that measures the length of a text.” The same tool can take `{"path":"references/tools.md"}` to read about the tool directory, parameter definitions, implementation code, and testing procedures.

Each call reads one file. Pass `{}` to read the topic index and common procedures in `SKILL.md`, or pass `path` to read a specific reference directly. After adding reference files, restart the assistant with the saved registration settings to refresh the file list.

## 3. Connect an MCP server

First, find the connection method and address for your MCP server. This example uses a local time server that provides a `now` tool for looking up the current time in a specified time zone.

| What you need | Example |
| --- | --- |
| Connection method | HTTP |
| Server URL | `http://127.0.0.1:8307/mcp` |
| Tool name prefix | `time_` (you choose the prefix) |

`8307` is the port for the demo time server. To follow along, start your own MCP server first and replace the URL below with the one it provides. `127.0.0.1` refers to the computer running Margatroid.

> Please connect the current assistant to an HTTP MCP server at http://127.0.0.1:8307/mcp using time_ as the tool name prefix.

Expand `mcp_register` and check the returned `aliases`. In this example, there are two names:

- `time_now`: The time server's `now` tool with your chosen prefix.
- `time_update`: A tool Margatroid provides to update the connection. For example, use it to reconnect if the server address changes.

![mcp_register returns the connection task ID and two tool names](images/09/mcp.png)

Some MCP servers provide a startup command instead. This connection method is called **stdio**. Once you've verified the program's source and startup arguments, give the assistant the provider's command and say, “Please connect to this MCP server using stdio.”

## 4. Try the new tool

Once the time server is connected, ask:

> What time is it in Shanghai now?

Expand the tool call above the answer. In the screenshot, the assistant passed `Asia/Shanghai` to `time_now`, and the server returned the local time at the moment of the query.

![time_now looks up the Shanghai time zone and returns 21:53:49](images/09/time.png)

If you connected a different server, start by asking, “What tools does the server we just connected to provide?” Then pick a lookup tool to try.

## 5. What happens at the next startup?

Once registration succeeds and the startup settings are saved, the assistant reloads the Skill and reconnects to the MCP server the next time it starts. Check the tool names under **Resources Panel → Tools**.

<img src="images/09/restart.png" width="368" alt="The tool list still includes time_now and time_update after restarting the assistant">

The Assistant runs `initialization.builtin` first, then `initialization.custom`. Both lists use the same entry format and are overridden independently. Built-in MCP, Skill and introduction entries are not copied into `custom`. Updating a built-in MCP connection explicitly overrides the Agent’s `builtin` list.

The server prepends `MARGATROID_HOME/bin` to its own `PATH`. A stdio MCP server installed there can be started by name even without a wrapper. This does not change the system `PATH`.

In **Advanced → Configuration**, you edit the effective TOML, not the Driver’s file. Saving keeps only changes to field values, not comments or formatting. `initialization.custom` is an array: editing it replaces the whole list. Keep the entries you still need. [Exported packages](04-workspace.md) carry these overrides, including any credentials in startup arguments.

If you run into problems at startup, check the following:

- Skill: Verify the location of `SKILL.md`.
- HTTP MCP: Verify the server address and make sure the server is running.
- If the registration result says it applies only to the current session, check `initialization.custom` under **Advanced → Configuration**.

---

[Previous: Multi-Agent Collaboration](08-collaboration.md) · [Contents](../README.md) · [Developer docs: Messages, Blocks, and Expressions](10-message-expressions.md)
