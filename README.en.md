# Margatroid

English · [简体中文](README.md)

Margatroid is a framework for running AI assistants on your computer. Choose a project directory and connect a model, then ask an assistant to read code, edit files, or run commands from your browser or the desktop app.

## Features

- Export an Agent as an `.mga` file and resume the conversation on another computer.
- Take snapshots of message history and restore an earlier version.
- Let several Agents work on the same project, each with its own settings and conversation.
- Choose a model and tool permissions for each Agent.
- Extend assistants with MCP servers and Skills.
- Write a Lua Driver to decide how an assistant works.
- Connect to the same server from a browser or the desktop app on Windows, macOS, or Linux.

## Get started

1. [Install and start Margatroid](doc/en/install.md). Open **Settings → Models** in the upper-right corner of the workbench and add a model.
2. Click **+** next to **Workspaces** and enter the full path to your project directory.
3. Click **+** next to the workspace name and start **Assistant**. Select a model below the message box and ask, “Which file is the entry point for this project?”

New to model configuration? The [illustrated walkthrough](doc/en/01-first-assistant.md) takes you from creating a DeepSeek API key to getting your first reply.

To switch between English and Simplified Chinese, open **Settings → Connection → Language**. This changes the interface, not the language of your conversations.

## Documentation

- [User guide](doc/en/README.md#get-started): Manage workspaces, set tool permissions, and coordinate Agents.
- [Developer guide](doc/en/README.md#developer-guide): Write Lua Drivers or connect your own client over WebSocket.
- [API references](doc/en/README.md#api-references): Look up message formats, Lua methods, and the WebSocket protocol.

## License

[Code: MIT](LICENSE) · [Third-party notices](NOTICE) · [Icons and artwork](licenses/ARTWORK.md)

The character icon is unofficial fan art of Alice Margatroid from Touhou Project, drawn by youyoEulgo. Original work by ZUN / Team Shanghai Alice.
