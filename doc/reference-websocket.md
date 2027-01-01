# WebSocket API

[简体中文](zh-CN/reference-websocket.md)

## API index

```text
methods:
  command:
    xxx.custom_cmd.(result)
  req-res:
    xxx.req|res
  sync:
    xxx.sync

xxx.a|b     ->    xxx.a, xxx.b
xxx.a.(b)   ->    xxx.a, xxx.a.b

model                           - model
  config                        - model.config
    req|res                     * model.config.req|res
    sync                        * model.config.sync
    update.(result)             * model.config.update.(result)

resource                        - resource
  req|res                       * resource.req|res

workspace                       - workspace
  req|res                       * workspace.req|res
  sync                          * workspace.sync
  create.(result)               * workspace.create.(result)
  delete.(result)               * workspace.delete.(result)
  rename.(result)               * workspace.rename.(result)

connection.register.(result)    * connection.register.(result)

agent                           - agent
  req|res                       * agent.req|res
  sync                          * agent.sync
  start.(result)                * agent.start.(result)
  stop.(result)                 * agent.stop.(result)
  archive.(result)              * agent.archive.(result)
  database.upgrade.(result)     * agent.database.upgrade.(result)
  rename.(result)               * agent.rename.(result)
  ui                            - agent.ui
    req|res                     * agent.ui.req|res
    sync                        * agent.ui.sync
  turn                          - agent.turn
    req|res                     * agent.turn.req|res
    sync                        * agent.turn.sync
    abort.(result)              * agent.turn.abort.(result)
    start.(result)              * agent.turn.start.(result)
    finish.(result)             * agent.turn.finish.(result)
  task                          - agent.task
    req|res                     * agent.task.req|res
    sync                        * agent.task.sync
  usage                         - agent.usage
    req|res                     * agent.usage.req|res
    sync                        * agent.usage.sync
  driver                        - agent.driver
    send.(result)               * agent.driver.send.(result)
    notify                      * agent.driver.notify
  log                           - agent.log
    req|res                     * agent.log.req|res
    sync                        * agent.log.sync
  message                       - agent.message
    chunk.sync                  * agent.message.chunk.sync
    full.sync                   * agent.message.full.sync
    send.(result)               * agent.message.send.(result)
  evaluate.(result)             * agent.evaluate.(result)
  config                        - agent.config
    get.(result)                * agent.config.get.(result)
    set.(result)                * agent.config.set.(result)
    delete.(result)             * agent.config.delete.(result)
    read.(result)               * agent.config.read.(result)
    update.(result)             * agent.config.update.(result)
  wrapper                       - agent.wrapper
    set.(result)                * agent.wrapper.set.(result)
  model                         - agent.model
    set.(result)                * agent.model.set.(result)
  block                         - agent.block
    create.(result)             * agent.block.create.(result)
    read.(result)               * agent.block.read.(result)
    edit.(result)               * agent.block.edit.(result)
    set.(result)                * agent.block.set.(result)
    append.(result)             * agent.block.append.(result)
    snapshot.(result)           * agent.block.snapshot.(result)
    snapshots.(result)          * agent.block.snapshots.(result)
    restore.(result)            * agent.block.restore.(result)
    sync                        * agent.block.sync
  tool                          - agent.tool
    import.(result)             * agent.tool.import.(result)
    call.(result)               * agent.tool.call.(result)
```

## AgentMessage

The standard message format that Agents use to exchange and store messages. The `type` field determines which fields apply.

- `type` : string · required <br>
  `Possible values` : system, user, assistant, tool_call <br>
  Message type.

- `created_at_ms` : integer · optional · nullable <br>
  Time the message page was written, in milliseconds since the Unix epoch. The host sets this value when creating or replacing a page and preserves it when moving or restoring the page.

- `tag` : object · optional <br>
  Message tag defined by the Driver.

- `extension` : object · optional <br>
  Message extension data. Blocks and snapshots preserve it unchanged. Inference adapters parse it according to its source.

- `content` : string · required for system/user/tool_call; optional · nullable for assistant <br>
  Message body. When writing a message page, an `assistant` message must include a valid body, at least one tool call, or both.

- `data` : array · optional for user/tool_call <br>
  List of media items. Defaults to `[]`.

  - object

    - `media_type` : string · required <br>
      MIME type of the media.

    - `data` : string · required <br>
      Raw media bytes encoded using standard Base64.

- `request_id` : string · optional for assistant · nullable <br>
  ID of the associated inference request.

- `reasoning` : string · optional for assistant · nullable <br>
  Reasoning text accumulated so far.

- `tool_calls` : array · optional for assistant <br>
  List of tool calls. Defaults to `[]`. Each message can store up to 256 calls.

  - object

    - `id` : string · required <br>
      Call ID, unique within the message. Must be 1 to 256 bytes long and contain at least one visible character.

    - `tool_name` : string · required <br>
      Tool name. Must be 1 to 64 bytes long and contain at least one visible character.

    - `arguments` : string · required <br>
      JSON argument object encoded as a string.

- `usage` : object · optional for assistant · nullable <br>
  Token usage for this inference request.

  - `input_tokens` : integer · required <br>
    Number of input tokens.

  - `output_tokens` : integer · required <br>
    Number of output tokens.

  - `cache_hit_tokens` : integer · required · nullable <br>
    Number of tokens served from the cache. A value of `null` means the provider omitted this metric.

- `stop_reason` : string · optional for assistant <br>
  `Possible values` : completed, tool_calls, length, content_filter <br>
  Reason generation stopped. `tool_calls` means the message contains tool calls.

- `tool_call_id` : string · required for tool_call <br>
  The `id` of the corresponding entry in `tool_calls`.

- `tool_name` : string · required for tool_call <br>
  Name of the tool that executed the call.

- `failed` : boolean · required for tool_call <br>
  `true` if the tool failed, `false` if it succeeded.

example:

```json
{
  "type": "assistant",
  "content": "你好",
  "reasoning": "先分析问题。",
  "tool_calls": [],
  "stop_reason": "completed"
}
```

## model.config.req

Reads the global model configuration file.

client -> server

- `type` : string · required <br>
  `Possible values` : model.config.req <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  An empty object (`{}`).

example:

```json
{
  "type": "model.config.req",
  "id": "model-config-req-001",
  "message": {}
}
```

## model.config.res

Returns the original UTF-8 text of the model configuration file.

server -> client

- `type` : string · required <br>
  `Possible values` : model.config.res <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `content` : string · required when success=true <br>
  Full configuration text, including comments and credentials, in the original order.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "model.config.res",
  "id": "model-config-req-001",
  "success": true,
  "content": "[[models]]\nid = 'default/model'\nmodel = 'model-name'\nprovider = 'openai'\napi_type = 'responses'\nbase_url = 'https://api.example.com/v1'\napi_key = 'example-key'\ncontext_window = '128k'\n"
}
```

failure:

```json
{
  "type": "model.config.res",
  "id": "model-config-req-001",
  "success": false,
  "error": {
    "code": "InvalidModelRoute",
    "message": "模型配置文件读取失败"
  }
}
```

## model.config.sync

The server sends the latest configuration whenever the file contents or read status change. If parsing fails, the server keeps the original text and clears the list of available routes.

server -> client

- `type` : string · required <br>
  `Possible values` : model.config.sync <br>
  Message name.

- `content` : string · required · nullable <br>
  Original configuration file text, or `null` during the initial read or if the read fails.

- `error` : object · required · nullable <br>
  Error information if the read fails. Set to `null` during the initial read and after a successful read.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

example:

```json
{
  "type": "model.config.sync",
  "content": "[[models]]\nid = 'default/model'\nmodel = 'model-name'\nprovider = 'openai'\napi_type = 'responses'\nbase_url = 'https://api.example.com/v1'\napi_key = 'example-key'\ncontext_window = '128k'\n",
  "error": null
}
```

failure:

```json
{
  "type": "model.config.sync",
  "content": null,
  "error": {
    "code": "InvalidModelRoute",
    "message": "模型配置文件读取失败"
  }
}
```

## model.config.update

Validates and replaces the global model configuration file. The new configuration takes effect on the next inference request.

client -> server

- `type` : string · required <br>
  `Possible values` : model.config.update <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Request parameters.

  - `content` : string · required <br>
    Complete TOML document encoded in UTF-8, up to 1 MiB. For field definitions, see [Inference configuration](../crates/margatroid/inference/plugin/src/types.rs).

example:

```json
{
  "type": "model.config.update",
  "id": "model-config-update-001",
  "message": {
    "content": "[[models]]\nid = 'default/model'\nmodel = 'model-name'\nprovider = 'openai'\napi_type = 'responses'\nbase_url = 'https://api.example.com/v1'\napi_key = 'example-key'\ncontext_window = '128k'\n"
  }
}
```

## model.config.update.result

Returns the result of updating the model configuration.

server -> client

- `type` : string · required <br>
  `Possible values` : model.config.update.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "model.config.update.result",
  "id": "model-config-update-001",
  "success": true
}
```

failure:

```json
{
  "type": "model.config.update.result",
  "id": "model-config-update-001",
  "success": false,
  "error": {
    "code": "InvalidModelRoute",
    "message": "模型配置校验失败"
  }
}
```

## resource.req

Looks up resource entry points by type, scope, and name.

client -> server

- `type` : string · required <br>
  `Possible values` : resource.req <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  All supplied filters must match exactly. Use `{}` to list all resources.

  - `type` : string · optional <br>
    `Possible values` : driver, tool, message, wrapper <br>
    Resource type.

  - `scope` : string · optional <br>
    Resource scope, expressed as a single path segment. Leading and trailing spaces are preserved.

  - `name` : string · optional <br>
    Resource name, in the same format as `scope`.

example:

```json
{
  "type": "resource.req",
  "id": "resource-1",
  "message": {
    "type": "driver",
    "scope": "margatroid",
    "name": "assistant"
  }
}
```

## resource.res

Returns matching resources sorted in ascending order by `type`, then `scope`, `name`, and `tag`.

server -> client

- `type` : string · required <br>
  `Possible values` : resource.res <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `resources` : array · required when success=true <br>
  List of matching resources, or `[]` if none match.

  - object

    - `address` : string · required <br>
      Resource identifier in the format `type:scope/name:tag`, for example `driver:margatroid/assistant:dev`.

    - `type` : string · required <br>
      `Possible values` : driver, tool, message, wrapper <br>
      Resource type.

    - `scope` : string · required <br>
      Resource scope.

    - `name` : string · required <br>
      Resource name.

    - `tag` : string · required <br>
      Resource version tag.

    - `path` : string · required <br>
      Absolute path to the entry file. Both `driver` and `tool` use `main.lua`. A `message` resource uses `message.toml`. A `wrapper` uses `main.cmd` on Windows and `main.sh` on Unix.

    - `tool_path` : string · required · nullable <br>
      Launch path for `driver` and `tool` resources, identical to `path`. Set to `null` for `message` and `wrapper` resources.

- `error` : object · required when success=false <br>
  Query error.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "resource.res",
  "id": "resource-1",
  "success": true,
  "resources": [
    {
      "address": "driver:margatroid/assistant:dev",
      "type": "driver",
      "scope": "margatroid",
      "name": "assistant",
      "tag": "dev",
      "path": "/srv/margatroid/agent-drivers/margatroid/assistant/dev/main.lua",
      "tool_path": "/srv/margatroid/agent-drivers/margatroid/assistant/dev/main.lua"
    }
  ]
}
```

failure:

```json
{
  "type": "resource.res",
  "id": "resource-1",
  "success": false,
  "error": {
    "code": "ReadFailed",
    "message": "资源目录读取失败"
  }
}
```

## workspace.req

Lists loaded Workspaces and their Agent registrations.

client -> server

- `type` : string · required <br>
  `Possible values` : workspace.req <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  An empty object (`{}`).

example:

```json
{
  "type": "workspace.req",
  "id": "workspace-req-001",
  "message": {}
}
```

## workspace.res

Returns the list of Workspaces and their Agent registrations.

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.res <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `workspaces` : array · required when success=true <br>
  List of currently loaded Workspaces.

  - object

    - `address` : string · required <br>
      Absolute Workspace address, for example `/demo`.

    - `alias` : string · required <br>
      Workspace display name.

    - `project_root` : string · required <br>
      Absolute path to the project root directory.

    - `status` : string · required <br>
      `Possible values` : running, deleting, error <br>
      Workspace runtime status.

    - `agents` : array · required <br>
      All Agent registrations in this Workspace, including normal, temporary, and archived records.

      - object

        - `id` : string · required <br>
          Agent registration ID. This ID stays the same after archiving.

        - `parent_node` : string · required <br>
          Address of the creator, either the parent Workspace or the parent Agent.

        - `node_name` : string · required · nullable <br>
          Node name within the Workspace. Set to `null` for temporary and archived records.

        - `alias` : string · required · nullable <br>
          Display alias. Aliases need not be unique.

        - `category` : string · required <br>
          `Possible values` : normal, temporary, archived <br>
          Registration type. For runtime status, see [agent.res](#agentres).

        - `tool_path` : string · required <br>
          Absolute path to the entry file of the Driver that created this Agent.

        - `tool_arguments` : object · required <br>
          Driver arguments recorded at the last start. On restart, `node_name` and `alias` come from the current registration.

        - `database` : object · required <br>
          `version` is the stored integer version (`null` if unreadable); `current_version` is the host’s required integer version. `status`: `compatible`, `upgrade_required`, `newer`, `unsupported`, `unavailable`.

        - `previous_node_name` : string · required · nullable <br>
          Node name before archiving. Defaults to `null`.

        - `previous_alias` : string · required · nullable <br>
          Alias before archiving. Defaults to `null`.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "workspace.res",
  "id": "workspace-req-001",
  "success": true,
  "workspaces": [
    {
      "address": "/demo",
      "alias": "示例项目",
      "project_root": "/srv/projects/demo",
      "status": "running",
      "agents": [
        {
          "id": "agent-001",
          "parent_node": "/demo",
          "node_name": "coder",
          "alias": "开发助手",
          "category": "normal",
          "tool_path": "/srv/margatroid/tools/margatroid/coder/dev/main.lua",
          "tool_arguments": {
            "node_name": "coder",
            "alias": "开发助手",
            "path": "."
          },
          "previous_node_name": null,
          "previous_alias": null,
          "database": {"version": 12, "current_version": 12, "status": "compatible"}
        }
      ]
    }
  ]
}
```

failure:

```json
{
  "type": "workspace.res",
  "id": "workspace-req-001",
  "success": false,
  "error": {
    "code": "WorkspaceReadFailed",
    "message": "Workspace 状态读取失败"
  }
}
```

## workspace.sync

The server sends the full list whenever a Workspace changes state or an Agent registration changes.

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.sync <br>
  Message name.

- `workspaces` : array · required <br>
  List of currently loaded Workspaces.

  - object

    - `address` : string · required <br>
      Absolute Workspace address, for example `/demo`.

    - `alias` : string · required <br>
      Workspace display name.

    - `project_root` : string · required <br>
      Absolute path to the project root directory.

    - `status` : string · required <br>
      `Possible values` : running, deleting, error <br>
      Workspace runtime status.

    - `agents` : array · required <br>
      All Agent registrations in this Workspace, including normal, temporary, and archived records.

      - object

        - `id` : string · required <br>
          Agent registration ID. This ID stays the same after archiving.

        - `parent_node` : string · required <br>
          Address of the creator, either the parent Workspace or the parent Agent.

        - `node_name` : string · required · nullable <br>
          Node name within the Workspace. Set to `null` for temporary and archived records.

        - `alias` : string · required · nullable <br>
          Display alias. Aliases need not be unique.

        - `category` : string · required <br>
          `Possible values` : normal, temporary, archived <br>
          Registration type. For runtime status, see [agent.res](#agentres).

        - `tool_path` : string · required <br>
          Absolute path to the entry file of the Driver that created this Agent.

        - `tool_arguments` : object · required <br>
          Driver arguments recorded at the last start. On restart, `node_name` and `alias` come from the current registration.

        - `database` : object · required <br>
          `version` is the stored integer version (`null` if unreadable); `current_version` is the host’s required integer version. `status`: `compatible`, `upgrade_required`, `newer`, `unsupported`, `unavailable`.

        - `previous_node_name` : string · required · nullable <br>
          Node name before archiving. Defaults to `null`.

        - `previous_alias` : string · required · nullable <br>
          Alias before archiving. Defaults to `null`.

example:

```json
{
  "type": "workspace.sync",
  "workspaces": [
    {
      "address": "/demo",
      "alias": "示例项目",
      "project_root": "/srv/projects/demo",
      "status": "running",
      "agents": [
        {
          "id": "agent-001",
          "parent_node": "/demo",
          "node_name": "coder",
          "alias": "开发助手",
          "category": "normal",
          "tool_path": "/srv/margatroid/tools/margatroid/coder/dev/main.lua",
          "tool_arguments": {
            "node_name": "coder",
            "alias": "开发助手",
            "path": "."
          },
          "previous_node_name": null,
          "previous_alias": null,
          "database": {"version": 12, "current_version": 12, "status": "compatible"}
        }
      ]
    }
  ]
}
```

## workspace.create

Creates the Workspace management directory and database, then mounts the Workspace.

client -> server

- `type` : string · required <br>
  `Possible values` : workspace.create <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Request parameters.

  - `address` : string · required <br>
    Absolute Workspace address consisting of a single path segment under the root, for example `/demo`.

  - `alias` : string · required <br>
    Workspace display alias.

  - `project_root` : string · required <br>
    Absolute path to an existing project root directory.

example:

```json
{
  "type": "workspace.create",
  "id": "workspace-create-001",
  "message": {
    "address": "/demo",
    "alias": "示例项目",
    "project_root": "/srv/projects/demo"
  }
}
```

## workspace.create.result

Returns the result of creating the Workspace.

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.create.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "workspace.create.result",
  "id": "workspace-create-001",
  "success": true
}
```

failure:

```json
{
  "type": "workspace.create.result",
  "id": "workspace-create-001",
  "success": false,
  "error": {
    "code": "DuplicateWorkspace",
    "message": "Workspace 地址或管理目录已存在"
  }
}
```

## workspace.delete

Stops the tasks and Agents in the Workspace and deletes its management directory, leaving project files intact.

client -> server

- `type` : string · required <br>
  `Possible values` : workspace.delete <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Request parameters.

  - `address` : string · required <br>
    Address of the Workspace to delete.

example:

```json
{
  "type": "workspace.delete",
  "id": "workspace-delete-001",
  "message": {
    "address": "/demo"
  }
}
```

## workspace.delete.result

Returns the result of deleting the Workspace.

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.delete.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "workspace.delete.result",
  "id": "workspace-delete-001",
  "success": true
}
```

failure:

```json
{
  "type": "workspace.delete.result",
  "id": "workspace-delete-001",
  "success": false,
  "error": {
    "code": "DeleteFailed",
    "message": "Workspace 管理目录删除失败"
  }
}
```

## workspace.rename

Changes the display alias of a running Workspace.

client -> server

- `type` : string · required <br>
  `Possible values` : workspace.rename <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Parameters for changing the alias.

  - `address` : string · required <br>
    Absolute Workspace address, for example `/demo`.

  - `alias` : string · required <br>
    New alias. Use printable characters, including at least one visible character. Leading and trailing spaces are preserved. Aliases need not be unique.

example:

```json
{
  "type": "workspace.rename",
  "id": "workspace.rename-001",
  "message": {
    "address": "/demo",
    "alias": "我的项目"
  }
}
```

## workspace.rename.result

Returns the result of changing the alias.

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.rename.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "workspace.rename.result",
  "id": "workspace.rename-001",
  "success": true
}
```

failure:

```json
{
  "type": "workspace.rename.result",
  "id": "workspace.rename-001",
  "success": false,
  "error": {
    "code": "WorkspaceMissing",
    "message": "目标记录查找失败"
  }
}
```

## connection.register

Registers the current WebSocket connection. Register each connection once and wait for registration to succeed before sending application requests.

client -> server

- `type` : string · required <br>
  `Possible values` : connection.register <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Connection registration details.

  - `client_type` : string · required <br>
    `Possible values` : webui <br>
    Client type used by the workbench or Driver UI.

  - `name` : string · optional <br>
    Name of the current connection. Must be unique among registered connections. The server assigns a name if omitted.

example:

```json
{
  "type": "connection.register",
  "id": "register-001",
  "message": {
    "client_type": "webui",
    "name": "platform-window-001"
  }
}
```

## connection.register.result

Returns the registration result and connection identity.

server -> client

- `type` : string · required <br>
  `Possible values` : connection.register.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `client` : object · required when success=true <br>
  Identity of the current connection.

  - `name` : string · required <br>
    Connection name confirmed by the server.

  - `client_type` : string · required <br>
    `Possible values` : webui <br>
    Client type.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "connection.register.result",
  "id": "register-001",
  "success": true,
  "client": {
    "name": "platform-window-001",
    "client_type": "webui"
  }
}
```

failure:

```json
{
  "type": "connection.register.result",
  "id": "register-001",
  "success": false,
  "error": {
    "code": "ConnectionRegisterFailed",
    "message": "连接名称已被使用"
  }
}
```

## agent.req

Lists currently active Agent instances.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.req <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  An empty object (`{}`).

example:

```json
{
  "type": "agent.req",
  "id": "agent-list-001",
  "message": {}
}
```

## agent.res

Returns the list of currently active Agent instances.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.res <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.
- `agents` : array · required when success=true <br>
  All active instances.

  - object

    - `address` : string · required <br>
      Absolute Agent address.

    - `workspace` : string · required <br>
      Absolute address of the Workspace that owns the Agent.

    - `sync_payload` : JSON · required · nullable <br>
      Sync payload published by the Driver. It is `null` initially and after being cleared.

    - `creator` : object · required <br>
      Task that created the Agent.

      - `address` : string · required <br>
        Workspace or Agent address of the creator.

      - `task_id` : string · required <br>
        ID of the task that created the Agent, as assigned by the parent node.

    - `status` : string · required <br>
      `Possible values` : starting, running, closing <br>
      Instance status. The status is `closing` during cleanup. The server removes the instance from the list when cleanup finishes.

    - `tools` : array · required <br>
      List of imported and dynamically registered tools.

      - object

        - `alias` : string · required <br>
          Alias used to call the tool.

        - `script_path` : string · required <br>
          Absolute path to the tool's entry file, `main.lua`.

        - `description` : string · required <br>
          Tool description.

        - `input_schema` : object · required <br>
          JSON Schema for the tool arguments.

        - `owner_task_id` : string · required · nullable <br>
          ID of the task that owns the tool. The tool is removed when the task ends. Set to `null` for static tools.

        - `binding` : JSON · required · nullable <br>
          JSON data bound to the tool. Defaults to `null`.

    - `wrappers` : array · required <br>
      List of registered wrappers.

      - object

        - `alias` : string · required <br>
          Wrapper resource alias.

        - `path` : string · required <br>
          Absolute path to the wrapper entry file (`main.cmd` on Windows or `main.sh` on Unix).

    - `wrapper` : string · required · nullable <br>
      Alias of the currently selected wrapper. Defaults to `null`.

    - `model` : object · required · nullable <br>
      Current model route information. Set to `null` until the route is ready.

      - `id` : string · required <br>
        Model route ID.

      - `model` : string · required <br>
        Model name.

      - `provider` : string · required <br>
        Model provider.

      - `api_type` : string · required <br>
        API type used by the route.

      - `context_window_tokens` : integer · required <br>
        Context window size in tokens.

      - `thinking` : string · required · nullable <br>
        Thinking mode. Defaults to `null`.

      - `reasoning_effort` : string · required · nullable <br>
        Reasoning effort. Defaults to `null`.

    - `error` : object · required · nullable <br>
      Error information for the task that created the Agent, or `null` if no error occurred.

      - `code` : string · required <br>
        Error code.

      - `message` : string · required <br>
        Error description.

      - `details` : object · optional <br>
        Structured error details.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.res",
  "agents": [
    {
      "address": "/demo/coder",
      "workspace": "/demo",
      "sync_payload": null,
      "creator": {
        "address": "/demo",
        "task_id": "task-001"
      },
      "status": "running",
      "tools": [
        {
          "alias": "read_file",
          "script_path": "/srv/margatroid/tools/margatroid/read-file/dev/main.lua",
          "description": "读取指定文件。",
          "input_schema": {
            "type": "object",
            "properties": {
              "path": {
                "type": "string"
              }
            },
            "required": [
              "path"
            ],
            "additionalProperties": false
          },
          "owner_task_id": null,
          "binding": null
        }
      ],
      "wrappers": [],
      "wrapper": null,
      "model": null,
      "error": null
    }
  ],
  "id": "agent-list-001",
  "success": true
}
```

failure:

```json
{
  "type": "agent.res",
  "id": "agent-list-001",
  "success": false,
  "error": {
    "code": "AgentReadFailed",
    "message": "Agent 状态读取失败"
  }
}
```

## agent.sync

The server sends the full list of instances whenever an Agent instance changes state.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.sync <br>
  Message name.

- `agents` : array · required <br>
  All active instances.

  - object

    - `address` : string · required <br>
      Absolute Agent address.

    - `workspace` : string · required <br>
      Absolute address of the Workspace that owns the Agent.

    - `sync_payload` : JSON · required · nullable <br>
      Sync payload published by the Driver. It is `null` initially and after being cleared.

    - `creator` : object · required <br>
      Task that created the Agent.

      - `address` : string · required <br>
        Workspace or Agent address of the creator.

      - `task_id` : string · required <br>
        ID of the task that created the Agent, as assigned by the parent node.

    - `status` : string · required <br>
      `Possible values` : starting, running, closing <br>
      Instance status. The status is `closing` during cleanup. The server removes the instance from the list when cleanup finishes.

    - `tools` : array · required <br>
      List of imported and dynamically registered tools.

      - object

        - `alias` : string · required <br>
          Alias used to call the tool.

        - `script_path` : string · required <br>
          Absolute path to the tool's entry file, `main.lua`.

        - `description` : string · required <br>
          Tool description.

        - `input_schema` : object · required <br>
          JSON Schema for the tool arguments.

        - `owner_task_id` : string · required · nullable <br>
          ID of the task that owns the tool. The tool is removed when the task ends. Set to `null` for static tools.

        - `binding` : JSON · required · nullable <br>
          JSON data bound to the tool. Defaults to `null`.

    - `wrappers` : array · required <br>
      List of registered wrappers.

      - object

        - `alias` : string · required <br>
          Wrapper resource alias.

        - `path` : string · required <br>
          Absolute path to the wrapper entry file (`main.cmd` on Windows or `main.sh` on Unix).

    - `wrapper` : string · required · nullable <br>
      Alias of the currently selected wrapper. Defaults to `null`.

    - `model` : object · required · nullable <br>
      Current model route information. Set to `null` until the route is ready.

      - `id` : string · required <br>
        Model route ID.

      - `model` : string · required <br>
        Model name.

      - `provider` : string · required <br>
        Model provider.

      - `api_type` : string · required <br>
        API type used by the route.

      - `context_window_tokens` : integer · required <br>
        Context window size in tokens.

      - `thinking` : string · required · nullable <br>
        Thinking mode. Defaults to `null`.

      - `reasoning_effort` : string · required · nullable <br>
        Reasoning effort. Defaults to `null`.

    - `error` : object · required · nullable <br>
      Error information for the task that created the Agent, or `null` if no error occurred.

      - `code` : string · required <br>
        Error code.

      - `message` : string · required <br>
        Error description.

      - `details` : object · optional <br>
        Structured error details.

example:

```json
{
  "type": "agent.sync",
  "agents": [
    {
      "address": "/demo/coder",
      "workspace": "/demo",
      "sync_payload": null,
      "creator": {
        "address": "/demo",
        "task_id": "task-001"
      },
      "status": "running",
      "tools": [
        {
          "alias": "read_file",
          "script_path": "/srv/margatroid/tools/margatroid/read-file/dev/main.lua",
          "description": "读取指定文件。",
          "input_schema": {
            "type": "object",
            "properties": {
              "path": {
                "type": "string"
              }
            },
            "required": [
              "path"
            ],
            "additionalProperties": false
          },
          "owner_task_id": null,
          "binding": null
        }
      ],
      "wrappers": [],
      "wrapper": null,
      "model": null,
      "error": null
    }
  ]
}
```

## agent.start

Starts an Agent. Use `existing` to start a registered Agent or `new` to use the specified Driver and arguments.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.start <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Startup parameters. The `mode` field determines which fields to supply.

  - `mode` : string · required <br>
    `Possible values` : existing, new <br>
    Startup mode.

  - `workspace` : string · required <br>
    Absolute address of the Workspace that owns the Agent.

  - `node_name` : string · required when mode=existing <br>
    Name of a registered normal node. To start a child Agent, its original parent node must be running.

  - `tool_path` : string · required when mode=new <br>
    Absolute path to the Driver entry file, taken from `tool_path` in [resource.res](#resourceres).

  - `arguments` : object · required when mode=new <br>
    Object matching the Driver's argument definitions. The built-in Assistant uses `node_name`, `alias`, and `path`. Omit `node_name` to create a temporary node.

example (existing):

```json
{
  "type": "agent.start",
  "id": "agent-start-001",
  "message": {
    "mode": "existing",
    "workspace": "/demo",
    "node_name": "coder"
  }
}
```

example (new):

```json
{
  "type": "agent.start",
  "id": "agent-start-002",
  "message": {
    "mode": "new",
    "workspace": "/demo",
    "tool_path": "/srv/margatroid/tools/margatroid/coder/dev/main.lua",
    "arguments": {
      "node_name": "coder",
      "alias": "开发助手",
      "path": "."
    }
  }
}
```

## agent.start.result

Returns the result of the Driver startup call. When the instance is ready, `status` in [agent.sync](#agentsync) is `running`.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.start.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.start.result",
  "id": "agent-start-001",
  "success": true
}
```

failure:

```json
{
  "type": "agent.start.result",
  "id": "agent-start-001",
  "success": false,
  "error": {
    "code": "DuplicateNode",
    "message": "节点已登记，请使用 existing 启动"
  }
}
```

## agent.stop

Stops the task that created the Agent and all Agents bound to that task. Node registrations and persistent data are preserved.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.stop <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Request parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent, for example `/demo/coder`.

example:

```json
{
  "type": "agent.stop",
  "id": "agent-stop-001",
  "message": {
    "address": "/demo/coder"
  }
}
```

## agent.stop.result

Returns the result of stopping the task that created the Agent and its associated instances.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.stop.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.stop.result",
  "id": "agent-stop-001",
  "success": true
}
```

failure:

```json
{
  "type": "agent.stop.result",
  "id": "agent-stop-001",
  "success": false,
  "error": {
    "code": "CleanupFailed",
    "message": "目标任务正在清理中"
  }
}
```

## agent.database.upgrade

client -> server

Explicitly upgrade a stopped normal Agent marked `upgrade_required`. Use its registration ID and the versions the user confirmed. Stale versions, a busy node or an incomplete migration path cause rejection. This does not start the Agent.

```json
{"type":"agent.database.upgrade","id":"upgrade-1","message":{"workspace":"/demo","agent_id":"0123456789abcdef0123456789abcdef","from_version":11,"to_version":12}}
```

## agent.database.upgrade.result

server -> client

Failures include `success:false` and `error`. Check `workspace.sync` or request `workspace.req` for the new status.

```json
{"type":"agent.database.upgrade.result","id":"upgrade-1","success":true}
```

## agent.archive

Archives the specified normal node. If the node is running, the server first stops the task that created it, then moves the directory and updates the registration.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.archive <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Request parameters.

  - `workspace` : string · required <br>
    Absolute address of the Workspace that owns the Agent.

  - `node_name` : string · required <br>
    Name of the normal node to archive.

example:

```json
{
  "type": "agent.archive",
  "id": "agent-archive-001",
  "message": {
    "workspace": "/demo",
    "node_name": "coder"
  }
}
```

## agent.archive.result

Returns the result of archiving the Agent.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.archive.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.archive.result",
  "id": "agent-archive-001",
  "success": true
}
```

failure:

```json
{
  "type": "agent.archive.result",
  "id": "agent-archive-001",
  "success": false,
  "error": {
    "code": "ArchivePending",
    "message": "目录已移动，数据库归档等待恢复"
  }
}
```

## agent.rename

Changes the display alias of a normal, temporary, or archived Agent by registration ID.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.rename <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Parameters for changing the alias.

  - `workspace` : string · required <br>
    Absolute address of the Workspace that owns the Agent, for example `/demo`.

  - `agent_id` : string · required <br>
    Agent registration ID from `workspace.res`, 1 to 512 bytes long. The value must match exactly.

  - `alias` : string · required · nullable <br>
    New alias. The same string rules apply as in [workspace.rename](#workspacerename). Pass `null` to clear the alias.

example:

```json
{
  "type": "agent.rename",
  "id": "agent.rename-001",
  "message": {
    "workspace": "/demo",
    "agent_id": "agent-001",
    "alias": "代码助手"
  }
}
```

example:

```json
{
  "type": "agent.rename",
  "id": "clear-alias",
  "message": {
    "workspace": "/demo",
    "agent_id": "agent-001",
    "alias": null
  }
}
```

## agent.rename.result

Returns the result of changing the alias.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.rename.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.rename.result",
  "id": "agent.rename-001",
  "success": true
}
```

failure:

```json
{
  "type": "agent.rename.result",
  "id": "agent.rename-001",
  "success": false,
  "error": {
    "code": "AgentRecordMissing",
    "message": "目标记录查找失败"
  }
}
```

## agent.ui.req

Requests the Driver UI resources for the specified Agent.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.ui.req <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Request parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

example:

```json
{
  "type": "agent.ui.req",
  "id": "agent-ui-001",
  "message": {
    "address": "/demo/coder"
  }
}
```

## agent.ui.res

Returns the current UI resources. Returns `AgentUiNotReady` while the initial read is in progress.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.ui.res <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `address` : string · required <br>
  Absolute address of the target Agent.

- `ui` : object · required when success=true · nullable <br>
  Complete set of UI resources, or `null` if the directory is missing.

  - `revision` : string · required <br>
    Digest of resource paths, media types, and file contents, formatted as `sha256:` followed by 64 lowercase hexadecimal digits.

  - `entry` : string · required <br>
    `Possible values` : index.html <br>
    Name of the entry file. Must match a file in `files`.

  - `files` : array · required <br>
    Complete list of files sorted by `path` in ascending order. Each path is unique.

    - object

      - `path` : string · required <br>
        File path relative to the UI root directory, with `/` as the separator.

      - `media_type` : string · required <br>
        File Content-Type, including the charset where applicable.

      - `data` : string · required <br>
        File contents encoded using standard Base64.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.ui.res",
  "id": "agent-ui-001",
  "success": true,
  "address": "/demo/coder",
  "ui": {
    "revision": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "entry": "index.html",
    "files": [
      {
        "path": "index.html",
        "media_type": "text/html; charset=utf-8",
        "data": "PGh0bWw+PC9odG1sPg=="
      }
    ]
  }
}
```

failure:

```json
{
  "type": "agent.ui.res",
  "id": "agent-ui-001",
  "success": false,
  "error": {
    "code": "DriverUiReadFailed",
    "message": "Driver UI 读取失败"
  },
  "address": "/demo/coder"
}
```

## agent.ui.sync

The server sends the complete set of resources when UI files or directories change. It batches consecutive changes and sends them once the files have been stable for 100 ms.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.ui.sync <br>
  Message name.

- `address` : string · required <br>
  Absolute address of the Agent that owns the UI.

- `ui` : object · required · nullable <br>
  Complete set of UI resources, or `null` if the directory is missing or the read fails.

  - `revision` : string · required <br>
    Digest of resource paths, media types, and file contents, formatted as `sha256:` followed by 64 lowercase hexadecimal digits.

  - `entry` : string · required <br>
    `Possible values` : index.html <br>
    Name of the entry file. Must match a file in `files`.

  - `files` : array · required <br>
    Complete list of files sorted by `path` in ascending order. Each path is unique.

    - object

      - `path` : string · required <br>
        File path relative to the UI root directory, with `/` as the separator.

      - `media_type` : string · required <br>
        File Content-Type, including the charset where applicable.

      - `data` : string · required <br>
        File contents encoded using standard Base64.

- `error` : object · required · nullable <br>
  Error information if the read fails, otherwise `null`. The server sends the complete set of resources when reads resume successfully.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

example:

```json
{
  "type": "agent.ui.sync",
  "address": "/demo/coder",
  "ui": {
    "revision": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "entry": "index.html",
    "files": [
      {
        "path": "index.html",
        "media_type": "text/html; charset=utf-8",
        "data": "PGh0bWw+PC9odG1sPg=="
      }
    ]
  },
  "error": null
}
```

failure:

```json
{
  "type": "agent.ui.sync",
  "address": "/demo/coder",
  "ui": null,
  "error": {
    "code": "DriverUiReadFailed",
    "message": "UI 目录读取失败"
  }
}
```

## agent.turn.req

Requests the Agent's current turn.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.turn.req <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Query parameters.

  - `address` : string · required <br>
    Absolute Agent address.

example:

```json
{
  "type": "agent.turn.req",
  "id": "turn-query-001",
  "message": {
    "address": "/demo/coder"
  }
}
```

## agent.turn.res

Returns the state of the current turn.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.res <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `state` : object · required when success=true <br>
  State of the current turn.

  - `address` : string · required <br>
    Absolute Agent address.

  - `turn` : string · required · nullable <br>
    Current turn ID, or `null` when idle.

- `error` : object · required when success=false <br>
  Query error.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.turn.res",
  "id": "turn-query-001",
  "success": true,
  "state": {
    "address": "/demo/coder",
    "turn": "turn-001"
  }
}
```

failure:

```json
{
  "type": "agent.turn.res",
  "id": "turn-query-001",
  "success": false,
  "error": {
    "code": "TargetChanged",
    "message": "Agent 实例已变化"
  }
}
```

## agent.turn.sync

The server sends the current turn state when a turn starts, changes, or ends.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.sync <br>
  Message name.

- `address` : string · required <br>
  Absolute Agent address.

- `turn` : string · required · nullable <br>
  Current turn ID, or `null` when idle.

example:

```json
{
  "type": "agent.turn.sync",
  "address": "/demo/coder",
  "turn": null
}
```

## agent.turn.abort

Aborts the specified turn of the specified Agent.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.turn.abort <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Target of the abort request.

  - `address` : string · required <br>
    Absolute Agent address.

  - `turn` : string · required <br>
    Target turn ID. The server returns `TargetChanged` if the active turn has changed.

example:

```json
{
  "type": "agent.turn.abort",
  "id": "turn-abort-001",
  "message": {
    "address": "/demo/coder",
    "turn": "turn-001"
  }
}
```

## agent.turn.abort.result

Returns the result of aborting the specified turn.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.abort.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.turn.abort.result",
  "id": "turn-abort-001",
  "success": true
}
```

failure:

```json
{
  "type": "agent.turn.abort.result",
  "id": "turn-abort-001",
  "success": false,
  "error": {
    "code": "TargetChanged",
    "message": "目标回合已变化"
  }
}
```

## agent.task.req

Requests the specified Agent's active tool tasks and their current output.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.task.req <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Query parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

example:

```json
{
  "type": "agent.task.req",
  "id": "tasks-001",
  "message": {
    "address": "/demo/coder"
  }
}
```

## agent.task.res

Returns the full list of active tasks.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.task.res <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `address` : string · required <br>
  Absolute address of the target Agent.

- `tasks` : array · required when success=true <br>
  All active tasks, including those still running after delivering a result.

  - object

    - `task_id` : string · required <br>
      Task ID within the current Agent.

    - `call_id` : string · required <br>
      ID of the original tool call that created the task.

    - `alias` : string · required <br>
      Tool alias at the time the task started.

    - `returned` : boolean · required <br>
      `true` if the task has delivered a result to the caller. The task can continue running after delivery.

    - `output` : array · required <br>
      Entire output window currently retained by the task. Reading it does not move the script's read cursor.

    - `error` : object · required · nullable <br>
      Task error information, or `null` if no error occurred.

      - `code` : string · required <br>
        Error code.

      - `message` : string · required <br>
        Error description.

      - `details` : object · optional <br>
        Structured error details.

- `error` : object · required when success=false <br>
  Query error.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.task.res",
  "id": "tasks-001",
  "success": true,
  "address": "/demo/coder",
  "tasks": [
    {
      "task_id": "tool-task-001",
      "call_id": "call-001",
      "alias": "bash",
      "returned": true,
      "output": [
        "bash ready\n"
      ],
      "error": null
    }
  ]
}
```

failure:

```json
{
  "type": "agent.task.res",
  "id": "tasks-001",
  "success": false,
  "address": "/demo/coder",
  "error": {
    "code": "TargetChanged",
    "message": "Agent 实例已变化"
  }
}
```

## agent.task.sync

The server sends all active tasks and their current output whenever a task's state or output changes.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.task.sync <br>
  Message name.

- `address` : string · required <br>
  Absolute address of the Agent that owns the task.

- `tasks` : array · required <br>
  All active tasks. An empty array means there are no active tasks.

  - object

    - `task_id` : string · required <br>
      Task ID within the current Agent.

    - `call_id` : string · required <br>
      ID of the original tool call that created the task.

    - `alias` : string · required <br>
      Tool alias at the time the task started.

    - `returned` : boolean · required <br>
      `true` if the task has delivered a result to the caller. The task can continue running after delivery.

    - `output` : array · required <br>
      Entire output window currently retained by the task. Reading it does not move the script's read cursor.

    - `error` : object · required · nullable <br>
      Task error information, or `null` if no error occurred.

      - `code` : string · required <br>
        Error code.

      - `message` : string · required <br>
        Error description.

      - `details` : object · optional <br>
        Structured error details.

example:

```json
{
  "type": "agent.task.sync",
  "address": "/demo/coder",
  "tasks": [
    {
      "task_id": "tool-task-001",
      "call_id": "call-001",
      "alias": "bash",
      "returned": true,
      "output": [
        "bash ready\n"
      ],
      "error": null
    }
  ]
}
```

example:

```json
{
  "type": "agent.task.sync",
  "address": "/demo/coder",
  "tasks": []
}
```

## agent.usage.req

Requests the Agent's cumulative inference usage.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.usage.req <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Query parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

example:

```json
{
  "type": "agent.usage.req",
  "id": "usage-001",
  "message": {
    "address": "/demo/coder"
  }
}
```

## agent.usage.res

Returns the Agent's cumulative inference usage.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.usage.res <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `address` : string · required <br>
  Absolute address of the target Agent.

- `revision` : integer · required when success=true <br>
  Usage revision. Starts at 0 and equals `usage.inference_count`.

- `usage` : object · required when success=true <br>
  Cumulative usage. All counters are u64 values and start at 0.

  - `input_tokens` : integer · required <br>
    Total number of input tokens.

  - `output_tokens` : integer · required <br>
    Total number of output tokens.

  - `cache_hit_tokens` : integer · required <br>
    Total number of input tokens served from the cache.

  - `cache_reported_input_tokens` : integer · required <br>
    Counts input tokens only for requests that report a cache hit count, including those that report zero hits.

  - `inference_count` : integer · required <br>
    Number of successful inference usage submissions.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

When the denominator is greater than 0, the cache hit rate is `cache_hit_tokens / cache_reported_input_tokens`.

success:

```json
{
  "type": "agent.usage.res",
  "id": "usage-001",
  "success": true,
  "address": "/demo/coder",
  "revision": 3,
  "usage": {
    "input_tokens": 150,
    "output_tokens": 30,
    "cache_hit_tokens": 40,
    "cache_reported_input_tokens": 100,
    "inference_count": 3
  }
}
```

failure:

```json
{
  "type": "agent.usage.res",
  "id": "usage-001",
  "success": false,
  "address": "/demo/coder",
  "error": {
    "code": "StorageMissing",
    "message": "Agent 存储连接已关闭"
  }
}
```

## agent.usage.sync

The server sends the latest totals after each inference usage submission.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.usage.sync <br>
  Message name.

- `address` : string · required <br>
  Absolute address of the target Agent.

- `revision` : integer · required <br>
  Usage revision. Starts at 0 and equals `usage.inference_count`.

- `usage` : object · required <br>
  Cumulative usage. All counters are u64 values and start at 0.

  - `input_tokens` : integer · required <br>
    Total number of input tokens.

  - `output_tokens` : integer · required <br>
    Total number of output tokens.

  - `cache_hit_tokens` : integer · required <br>
    Total number of input tokens served from the cache.

  - `cache_reported_input_tokens` : integer · required <br>
    Counts input tokens only for requests that report a cache hit count, including those that report zero hits.

  - `inference_count` : integer · required <br>
    Number of successful inference usage submissions.

example:

```json
{
  "type": "agent.usage.sync",
  "address": "/demo/coder",
  "revision": 4,
  "usage": {
    "input_tokens": 170,
    "output_tokens": 35,
    "cache_hit_tokens": 40,
    "cache_reported_input_tokens": 120,
    "inference_count": 4
  }
}
```

## agent.driver.notify

The server forwards a one-time notification from the Driver.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.driver.notify <br>
  Message name.

- `address` : string · required <br>
  Absolute address of the target Agent.

- `value` : JSON · required · nullable <br>
  Notification payload defined by the Driver.

example:

```json
{
  "type": "agent.driver.notify",
  "address": "/demo/coder",
  "value": {
    "type": "error",
    "code": "RequestBodyTooLarge",
    "message": "HTTP 413",
    "details": {
      "http_status": 413
    }
  }
}
```

## agent.block.sync

The server sends the current revision whenever the Agent's Blocks change.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.sync <br>
  Message name.

- `address` : string · required <br>
  Absolute address of the target Agent.

- `revision` : integer · required <br>
  Block change counter for the current instance (u64). Use [agent.evaluate](#agentevaluate) to retrieve message contents.

example:

```json
{
  "type": "agent.block.sync",
  "address": "/demo/coder",
  "revision": 8
}
```

## agent.log.req

Requests one page of session logs for the specified Agent. Results are sorted by `sequence` in ascending order.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.log.req <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  The default is the most recent page. Specify an upper bound to read backward or a lower bound to read forward from that bound.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `before_sequence` : integer · optional <br>
    Upper sequence bound, from 0 to 2⁶³−1. Only records with sequence numbers below this value are returned.

  - `after_sequence` : integer · optional <br>
    Lower sequence bound, from 0 to 2⁶³−1. Only records with sequence numbers above this value are returned. If both bounds are specified, the lower bound must be less than the upper bound.

  - `limit` : integer · optional <br>
    Maximum number of records per page. Must be a positive integer. Defaults to 50.

example:

```json
{
  "type": "agent.log.req",
  "id": "log-query-001",
  "message": {
    "address": "/demo/coder",
    "limit": 50
  }
}
```

## agent.log.res

Returns one page of log records sorted by `sequence` in ascending order.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.log.res <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `address` : string · required <br>
  Absolute address of the target Agent.

- `records` : array · required when success=true <br>
  Log records on the current page, or `[]` for an empty page.

  - object

    - `sequence` : integer · required <br>
      Agent log sequence number, from 1 to 2⁶³−1.

    - `created_at_ms` : integer · required <br>
      Time the record was saved, in milliseconds since the Unix epoch.

    - `level` : string · required <br>
      Log level: `debug`, `info`, `warn`, or `error`.

    - `source` : string · required <br>
      Log source: `driver`, `tool`, or `host`. The `host` source indicates execution diagnostics from the current Agent's host.

    - `stage` : string · required <br>
      Execution stage, for example `load`, `configure`, or `execute`.

    - `message` : string · required <br>
      Log message.

    - `details_json` : JSON · required · nullable <br>
      Additional log data.

    - `context_json` : JSON · required · nullable <br>
      Related context, such as the turn, task, call, and tool alias.

    - `origin` : string · required · nullable <br>
      Program origin.

    - `raw_error` : string · required · nullable <br>
      Original error text.

    - `traceback` : string · required · nullable <br>
      Lua call stack.

- `next_before_sequence` : integer · required when success=true · nullable <br>
  Cursor for fetching earlier records. Set to `null` at the start of the range.

- `next_after_sequence` : integer · required when success=true · nullable <br>
  Cursor for fetching later records. Set to `null` at the end of the range. Keep the original upper bound when requesting subsequent pages.

- `error` : object · required when success=false <br>
  Query error.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.log.res",
  "id": "log-query-001",
  "success": true,
  "address": "/demo/coder",
  "records": [
    {
      "sequence": 7,
      "created_at_ms": 1794230400000,
      "level": "error",
      "source": "tool",
      "stage": "execute",
      "message": "attempt to index a nil value",
      "details_json": {
        "class": "Runtime"
      },
      "context_json": {
        "turn": "turn-001",
        "task_id": "tool-task-001",
        "alias": "read_file"
      },
      "origin": "/srv/margatroid/tools/margatroid/read-file/dev/main.lua",
      "raw_error": "main.lua:12: attempt to index a nil value",
      "traceback": "stack traceback:\n  main.lua:12: in function execute"
    }
  ],
  "next_before_sequence": null,
  "next_after_sequence": null
}
```

failure:

```json
{
  "type": "agent.log.res",
  "id": "log-query-001",
  "success": false,
  "address": "/demo/coder",
  "error": {
    "code": "LogReadFailed",
    "message": "会话日志读取失败"
  }
}
```

## agent.log.sync

The server sends newly added log records after they are committed.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.log.sync <br>
  Message name.

- `address` : string · required <br>
  Absolute address of the target Agent.

- `records` : array · required <br>
  New log records sorted by `sequence` in ascending order. The combination of `address` and `sequence` identifies each record.

  - object

    - `sequence` : integer · required <br>
      Agent log sequence number, from 1 to 2⁶³−1.

    - `created_at_ms` : integer · required <br>
      Time the record was saved, in milliseconds since the Unix epoch.

    - `level` : string · required <br>
      Log level: `debug`, `info`, `warn`, or `error`.

    - `source` : string · required <br>
      Log source: `driver`, `tool`, or `host`. The `host` source indicates execution diagnostics from the current Agent's host.

    - `stage` : string · required <br>
      Execution stage, for example `load`, `configure`, or `execute`.

    - `message` : string · required <br>
      Log message.

    - `details_json` : JSON · required · nullable <br>
      Additional log data.

    - `context_json` : JSON · required · nullable <br>
      Related context, such as the turn, task, call, and tool alias.

    - `origin` : string · required · nullable <br>
      Program origin.

    - `raw_error` : string · required · nullable <br>
      Original error text.

    - `traceback` : string · required · nullable <br>
      Lua call stack.

example:

```json
{
  "type": "agent.log.sync",
  "address": "/demo/coder",
  "records": [
    {
      "sequence": 7,
      "created_at_ms": 1794230400000,
      "level": "error",
      "source": "tool",
      "stage": "execute",
      "message": "attempt to index a nil value",
      "details_json": {
        "class": "Runtime"
      },
      "context_json": {
        "turn": "turn-001",
        "task_id": "tool-task-001",
        "alias": "read_file"
      },
      "origin": "/srv/margatroid/tools/margatroid/read-file/dev/main.lua",
      "raw_error": "main.lua:12: attempt to index a nil value",
      "traceback": "stack traceback:\n  main.lua:12: in function execute"
    }
  ]
}
```

## agent.message.chunk.sync

The server sends the message body and reasoning text accumulated so far in this generation. At least one must be nonempty.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.message.chunk.sync <br>
  Message name.

- `address` : string · required <br>
  Absolute address of the Agent that owns the message.

- `turn` : string · required · nullable <br>
  Associated turn ID, or `null` for a standalone call.

- `tag` : object · required · nullable <br>
  Tag supplied by the Driver. It stays the same throughout a generation and defaults to `null`.

- `generation` : string · required <br>
  Unique identifier for this generation.

- `sequence` : integer · required <br>
  Streaming snapshot sequence number. Must be a positive integer and strictly increase for each `address` and `generation` pair.

- `content` : string · required <br>
  Message body accumulated so far. Initially `""`.

- `reasoning` : string · required <br>
  Reasoning text accumulated so far. Initially `""`.

example:

```json
{
  "type": "agent.message.chunk.sync",
  "address": "/demo/coder",
  "turn": "turn-001",
  "generation": "generation-001",
  "sequence": 1,
  "content": "你好",
  "reasoning": "先分析问题。",
  "tag": null
}
```

## agent.message.full.sync

The server sends the complete `assistant` message when generation finishes. It reports Block changes separately via [agent.block.sync](#agentblocksync).

server -> client

- `type` : string · required <br>
  `Possible values` : agent.message.full.sync <br>
  Message name.

- `address` : string · required <br>
  Absolute address of the Agent that owns the message.

- `turn` : string · required · nullable <br>
  Associated turn ID, or `null` for a standalone call.

- `tag` : object · required · nullable <br>
  Tag supplied by the Driver. It stays the same throughout a generation and defaults to `null`.

- `generation` : string · required <br>
  Unique identifier for this generation, shared with the corresponding `chunk`.

- `message` : object · required <br>
  An [AgentMessage](#agentmessage) of type `assistant`. If the top-level `tag` is an object, `message.tag` has the same value. If it is `null`, the server omits `message.tag`.

example:

```json
{
  "type": "agent.message.full.sync",
  "address": "/demo/coder",
  "turn": "turn-001",
  "generation": "generation-001",
  "message": {
    "type": "assistant",
    "request_id": "generation-001",
    "content": "你好",
    "reasoning": "先分析问题。",
    "tool_calls": [],
    "stop_reason": "completed"
  },
  "tag": null
}
```

## agent.message.send

Delivers user messages to a running Agent.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.message.send <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Message delivery parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `messages` : array · required <br>
    List of one or more [AgentMessage](#agentmessage) objects of type `user`, delivered in order.

example:

```json
{
  "type": "agent.message.send",
  "id": "message-send-001",
  "message": {
    "address": "/demo/coder",
    "messages": [
      {
        "type": "user",
        "content": "请检查项目状态。"
      }
    ]
  }
}
```

## agent.message.send.result

Returns the message delivery result.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.message.send.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The messages have entered the receive queue of the task that created the Agent.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.message.send.result",
  "id": "message-send-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.message.send.result",
  "id": "message-send-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.evaluate

Retrieves messages using a message expression.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.evaluate <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Expression evaluation parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `expression` : string · required <br>
    A [message expression](reference-messages.md#expression-syntax) of up to 16 KiB. For example, `recent[len-10:len]` reads up to the last 10 messages.

example:

```json
{
  "type": "agent.evaluate",
  "id": "evaluate-001",
  "message": {
    "address": "/demo/coder",
    "expression": "history + compact + recent"
  }
}
```

## agent.evaluate.result

Returns the result of evaluating the expression.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.evaluate.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : array · required when success=true <br>
  List of [AgentMessage](#agentmessage) objects in expression order, or `[]` for an empty sequence.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.evaluate.result",
  "id": "evaluate-001",
  "success": true,
  "data": [
    {
      "type": "user",
      "content": "请检查项目状态。"
    }
  ]
}
```

failure:

```json
{
  "type": "agent.evaluate.result",
  "id": "evaluate-001",
  "success": false,
  "error": {
    "code": "InvalidRequest",
    "message": "消息表达式解析失败"
  }
}
```

## agent.config.get

Reads the effective configuration: Driver defaults merged with the Agent’s saved overrides.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.get <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Configuration query parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

example:

```json
{
  "type": "agent.config.get",
  "id": "config-get-001",
  "message": {
    "address": "/demo/coder"
  }
}
```

## agent.config.get.result

Returns the configuration query result.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.get.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : object · required when success=true <br>
  Complete configuration object.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.config.get.result",
  "id": "config-get-001",
  "success": true,
  "data": {
    "display": {
      "language": "zh"
    }
  }
}
```

failure:

```json
{
  "type": "agent.config.get.result",
  "id": "config-get-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.config.set

Sets an explicit override. Tables merge recursively; arrays and scalars replace their defaults.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.set <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Parameters for writing a configuration entry.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `path` : string · required <br>
    Dot-separated configuration key path, for example `display.language`. Maximum length: 4096 bytes.

  - `value` : JSON · required <br>
    A configuration value that can be converted to TOML. To delete an entry, use [agent.config.delete](#agentconfigdelete).

example:

```json
{
  "type": "agent.config.set",
  "id": "config-set-001",
  "message": {
    "address": "/demo/coder",
    "path": "display.language",
    "value": "zh"
  }
}
```

## agent.config.set.result

Returns the result of writing the configuration entry.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.set.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The configuration entry has been saved.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.config.set.result",
  "id": "config-set-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.config.set.result",
  "id": "config-set-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.config.delete

Masks the path even if the Driver provides a default. To restore inheritance, use the Driver command [exc.config:reset](reference-driver.md#excconfigreset).

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.delete <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Parameters for deleting a configuration entry.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `path` : string · required <br>
    Dot-separated configuration key path, for example `display.language`. Maximum length: 4096 bytes.

example:

```json
{
  "type": "agent.config.delete",
  "id": "config-delete-001",
  "message": {
    "address": "/demo/coder",
    "path": "display.language"
  }
}
```

## agent.config.delete.result

Returns the result of deleting the configuration entry.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.delete.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The path is masked.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.config.delete.result",
  "id": "config-delete-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.config.delete.result",
  "id": "config-delete-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.config.read

Returns TOML generated from the effective configuration and its revision.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.read <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Parameters for reading the effective configuration as TOML.

  - `address` : string · required <br>
    Absolute address of the target Agent.

example:

```json
{
  "type": "agent.config.read",
  "id": "config-read-001",
  "message": {
    "address": "/demo/coder"
  }
}
```

## agent.config.read.result

Returns the result of reading the effective configuration as TOML.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.read.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : object · required when success=true <br>
  Generated TOML and revision from the same read.

  - `content` : string · required <br>
    Effective configuration in UTF-8 TOML. Comments and formatting are not preserved.

  - `revision` : string · required <br>
    SHA-256 digest of the UTF-8 bytes of `content`, expressed as 64 lowercase hexadecimal digits.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.config.read.result",
  "id": "config-read-001",
  "success": true,
  "data": {
    "content": "[display]\nlanguage = \"zh\"\n",
    "revision": "68d7549817d66fb801cbbff5ba381fc0c61c9bbbf8b7d192302f81c36c399bb0"
  }
}
```

failure:

```json
{
  "type": "agent.config.read.result",
  "id": "config-read-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.config.update

Submit the complete edited TOML with the revision from the last read. If it matches, the server saves only field changes relative to the effective configuration. Omitted fields are masked. Unchanged overrides and masks remain intact. Comments and formatting are discarded. Read again before the next edit.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.update <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Configuration update parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `content` : string · required <br>
    Complete TOML document encoded in UTF-8, up to 1 MiB. An empty string is allowed.

  - `revision` : string · required <br>
    The `data.revision` value returned by [agent.config.read.result](#agentconfigreadresult).

example:

```json
{
  "type": "agent.config.update",
  "id": "config-update-001",
  "message": {
    "address": "/demo/coder",
    "content": "[display]\nlanguage = \"en\"\n",
    "revision": "68d7549817d66fb801cbbff5ba381fc0c61c9bbbf8b7d192302f81c36c399bb0"
  }
}
```

## agent.config.update.result

Returns the configuration update result.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.update.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The configuration has been saved. Use [agent.model.set](#agentmodelset) to activate the model at runtime.

- `error` : object · required when success=false <br>
  On a revision conflict, the server returns `ConfigConflict` and leaves the current configuration unchanged.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.config.update.result",
  "id": "config-update-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.config.update.result",
  "id": "config-update-001",
  "success": false,
  "error": {
    "code": "ConfigConflict",
    "message": "配置版本冲突"
  }
}
```

## agent.wrapper.set

Switches the runtime wrapper for the current Agent.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.wrapper.set <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Wrapper selection parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `alias` : string · required · nullable <br>
    Use a `wrappers[].alias` value from `agent.res`. Pass `null` to clear the selection.

example (select):

```json
{
  "type": "agent.wrapper.set",
  "id": "wrapper-set-001",
  "message": {
    "address": "/demo/coder",
    "alias": "isolated"
  }
}
```

example (clear):

```json
{
  "type": "agent.wrapper.set",
  "id": "wrapper-set-clear",
  "message": {
    "address": "/demo/coder",
    "alias": null
  }
}
```

## agent.wrapper.set.result

Returns the wrapper selection result.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.wrapper.set.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The selection has taken effect. The `wrapper` field in `agent.sync` shows the current selection.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.wrapper.set.result",
  "id": "wrapper-set-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.wrapper.set.result",
  "id": "wrapper-set-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.model.set

Sets runtime inference parameters for the current Agent.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.model.set <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Model settings.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `parameters` : object · required <br>
    Model route and inference options.

    - `model` : string · required <br>
      ID of a configured model route.

    - `temperature` : number · optional <br>
      Sampling temperature, from 0 to 2.

    - `top_p` : number · optional <br>
      Nucleus sampling probability, from 0 to 1.

    - `max_output_tokens` : integer · optional <br>
      Maximum number of output tokens. Must be a positive integer.

    - `stop` : array · optional <br>
      List of stop strings.

example:

```json
{
  "type": "agent.model.set",
  "id": "model-set-001",
  "message": {
    "address": "/demo/coder",
    "parameters": {
      "model": "demo",
      "temperature": 0.5
    }
  }
}
```

## agent.model.set.result

Returns the result of applying the model settings.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.model.set.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The inference parameters have taken effect. The `model` field in `agent.res` and `agent.sync` provides current model information.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.model.set.result",
  "id": "model-set-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.model.set.result",
  "id": "model-set-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.block.create

Creates a Block by name. If a Block with that name already exists, its contents are preserved.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.create <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Block creation parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `block` : string · required <br>
    Block name in the format `[A-Za-z_][A-Za-z0-9_-]*`.

example:

```json
{
  "type": "agent.block.create",
  "id": "block-create-001",
  "message": {
    "address": "/demo/coder",
    "block": "notes"
  }
}
```

## agent.block.create.result

Returns the result of creating the Block.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.create.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The Block is ready.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.block.create.result",
  "id": "block-create-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.block.create.result",
  "id": "block-create-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.block.read

Reads all messages in the specified Block and the revision to use for edits.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.read <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Parameters for reading a Block.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `block` : string · required <br>
    Block name in the format `[A-Za-z_][A-Za-z0-9_-]*`.

example:

```json
{
  "type": "agent.block.read",
  "id": "block-read-001",
  "message": {
    "address": "/demo/coder",
    "block": "recent"
  }
}
```

## agent.block.read.result

Returns the result of reading the Block.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.read.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : object · required when success=true <br>
  Message list and revision from the same read.

  - `messages` : array · required <br>
    List of [AgentMessage](#agentmessage) objects in their original order, or `[]` for an empty Block.

  - `revision` : string · required <br>
    Revision of the complete message list, expressed as 64 lowercase hexadecimal digits.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.block.read.result",
  "id": "block-read-001",
  "success": true,
  "data": {
    "messages": [
      {
        "type": "user",
        "content": "检查状态"
      },
      {
        "type": "user",
        "content": "检查项目状态"
      }
    ],
    "revision": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
  }
}
```

failure:

```json
{
  "type": "agent.block.read.result",
  "id": "block-read-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.block.edit

Replaces or deletes one message in a Block if the revision matches.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.edit <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Block editing parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `block` : string · required <br>
    Block name in the format `[A-Za-z_][A-Za-z0-9_-]*`.

  - `index` : integer · required <br>
    Zero-based index (u64) of the original message in the full Block.

  - `revision` : string · required <br>
    The `data.revision` value returned by [agent.block.read.result](#agentblockreadresult).

  - `messages` : array · required <br>
    Supply a single [AgentMessage](#agentmessage) in the array to replace the message in place, or `[]` to delete it.

example (replace):

```json
{
  "type": "agent.block.edit",
  "id": "block-edit-001",
  "message": {
    "address": "/demo/coder",
    "block": "recent",
    "index": 0,
    "revision": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    "messages": [
      {
        "type": "user",
        "content": "检查项目状态"
      }
    ]
  }
}
```

example (delete):

```json
{
  "type": "agent.block.edit",
  "id": "block-edit-delete",
  "message": {
    "address": "/demo/coder",
    "block": "recent",
    "index": 1,
    "revision": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    "messages": []
  }
}
```

## agent.block.edit.result

Returns the result of editing the Block.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.edit.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The edit has been committed. Deleting a message decreases the index of each subsequent message by 1.

- `error` : object · required when success=false <br>
  On a revision conflict, the server returns `BlockConflict` and leaves the current Block unchanged.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.block.edit.result",
  "id": "block-edit-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.block.edit.result",
  "id": "block-edit-delete",
  "success": false,
  "error": {
    "code": "BlockConflict",
    "message": "Block 版本冲突"
  }
}
```

## agent.block.set

Replaces the entire message list in a Block.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.set <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Block replacement parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `block` : string · required <br>
    Block name in the format `[A-Za-z_][A-Za-z0-9_-]*`.

  - `messages` : array · required <br>
    New list of [AgentMessage](#agentmessage) objects. Use `[]` to clear the Block.

example:

```json
{
  "type": "agent.block.set",
  "id": "block-set-001",
  "message": {
    "address": "/demo/coder",
    "block": "notes",
    "messages": [
      {
        "type": "user",
        "content": "请检查项目状态。"
      }
    ]
  }
}
```

## agent.block.set.result

Returns the result of replacing the Block contents.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.set.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The Block contents have been replaced.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.block.set.result",
  "id": "block-set-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.block.set.result",
  "id": "block-set-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.block.append

Appends messages to the end of a Block in array order.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.append <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Parameters for appending messages.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `block` : string · required <br>
    Block name in the format `[A-Za-z_][A-Za-z0-9_-]*`.

  - `messages` : array · required <br>
    List of [AgentMessage](#agentmessage) objects to append.

example:

```json
{
  "type": "agent.block.append",
  "id": "block-append-001",
  "message": {
    "address": "/demo/coder",
    "block": "notes",
    "messages": [
      {
        "type": "user",
        "content": "请检查项目状态。"
      }
    ]
  }
}
```

## agent.block.append.result

Returns the result of appending the messages.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.append.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The messages have been written to the Block.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.block.append.result",
  "id": "block-append-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.block.append.result",
  "id": "block-append-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.block.snapshot

Creates a single snapshot of all Blocks belonging to the current Agent.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.snapshot <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Snapshot creation parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `name` : string · optional <br>
    Unique name, 1 to 200 bytes long. Use letters, digits, `_`, and `-`. A `.` is also allowed except at the beginning or end. If omitted, the name is generated automatically.

example:

```json
{
  "type": "agent.block.snapshot",
  "id": "block-snapshot-001",
  "message": {
    "address": "/demo/coder",
    "name": "before_compact"
  }
}
```

## agent.block.snapshot.result

Returns the result of creating the snapshot.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.snapshot.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The snapshot has been created. For its ID, see [agent.block.snapshots](#agentblocksnapshots).

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.block.snapshot.result",
  "id": "block-snapshot-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.block.snapshot.result",
  "id": "block-snapshot-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.block.snapshots

Lists the Agent's current timeline and all Block snapshots.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.snapshots <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Snapshot query parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

example:

```json
{
  "type": "agent.block.snapshots",
  "id": "block-snapshots-001",
  "message": {
    "address": "/demo/coder"
  }
}
```

## agent.block.snapshots.result

Returns the snapshot query result.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.snapshots.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : object · required when success=true <br>
  Timeline and snapshot catalog.

  - `timeline` : object · required <br>
    Current timeline.

    - `snapshot_id` : integer · required <br>
      ID of the current timeline. Always 0.

    - `name` : string · required <br>
      Name of the current timeline.

    - `file_name` : string · required <br>
      Name of the corresponding index file.

    - `upstream_id` : integer · required · nullable <br>
      Parent snapshot ID, or `null` for the root node.

  - `snapshots` : array · required <br>
    List of saved snapshots.

    - object

      - `snapshot_id` : integer · required <br>
        Snapshot ID. Must be a positive integer.

      - `name` : string · required <br>
        Snapshot name.

      - `file_name` : string · required <br>
        Name of the corresponding index file.

      - `upstream_id` : integer · required · nullable <br>
        Parent snapshot ID, or `null` for the root node.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.block.snapshots.result",
  "id": "block-snapshots-001",
  "success": true,
  "data": {
    "timeline": {
      "snapshot_id": 0,
      "name": "@",
      "file_name": "@.sqlite",
      "upstream_id": 1
    },
    "snapshots": [
      {
        "snapshot_id": 1,
        "name": "before_compact",
        "file_name": "before_compact.sqlite",
        "upstream_id": null
      }
    ]
  }
}
```

failure:

```json
{
  "type": "agent.block.snapshots.result",
  "id": "block-snapshots-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.block.restore

Archives the current timeline and restores all Blocks to the specified snapshot.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.restore <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Snapshot restore parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `id` : integer · required <br>
    The positive integer `snapshot_id` returned by [agent.block.snapshots](#agentblocksnapshots).

example:

```json
{
  "type": "agent.block.restore",
  "id": "block-restore-001",
  "message": {
    "address": "/demo/coder",
    "id": 1
  }
}
```

## agent.block.restore.result

Returns the result of restoring the snapshot.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.restore.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The snapshot has been restored.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.block.restore.result",
  "id": "block-restore-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.block.restore.result",
  "id": "block-restore-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.turn.start

Starts a turn for the specified Agent.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.turn.start <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Parameters for starting a turn.

  - `address` : string · required <br>
    Absolute address of the target Agent.

example:

```json
{
  "type": "agent.turn.start",
  "id": "turn-start-001",
  "message": {
    "address": "/demo/coder"
  }
}
```

## agent.turn.start.result

Returns the result of starting the turn.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.start.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : string · required when success=true <br>
  ID of the new turn. Use it to finish or abort the turn or to associate tool calls with it.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.turn.start.result",
  "id": "turn-start-001",
  "success": true,
  "data": "turn-001"
}
```

failure:

```json
{
  "type": "agent.turn.start.result",
  "id": "turn-start-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.turn.finish

Waits for cleanup of the associated inference to finish, then ends the specified turn.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.turn.finish <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Parameters for finishing a turn.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `turn` : string · required <br>
    Turn ID returned by [agent.turn.start.result](#agentturnstartresult).

example:

```json
{
  "type": "agent.turn.finish",
  "id": "turn-finish-001",
  "message": {
    "address": "/demo/coder",
    "turn": "turn-001"
  }
}
```

## agent.turn.finish.result

Returns the result of finishing the turn.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.finish.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The specified turn has ended.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.turn.finish.result",
  "id": "turn-finish-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.turn.finish.result",
  "id": "turn-finish-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.driver.send

Delivers a JSON value to the task that created the Agent.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.driver.send <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Driver input delivery parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `value` : JSON · required · nullable <br>
    Input read by `task:receive()`. The built-in Assistant supports `{"type":"continue"}` and `{"type":"compact"}`.

example:

```json
{
  "type": "agent.driver.send",
  "id": "driver-send-001",
  "message": {
    "address": "/demo/coder",
    "value": {
      "type": "compact"
    }
  }
}
```

## agent.driver.send.result

Returns the Driver input delivery result.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.driver.send.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The input has entered the receive queue of the task that created the Agent.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.driver.send.result",
  "id": "driver-send-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.driver.send.result",
  "id": "driver-send-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.tool.import

Imports a tool for an Agent.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.tool.import <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Tool import parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `alias` : string · required <br>
    Alias used to call the tool. It shares a namespace with existing tools and wrappers and must match `[A-Za-z_][A-Za-z0-9_-]*`.

  - `locator` : string · required <br>
    Tool resource identifier in the format `tool:scope/name:tag`.

example:

```json
{
  "type": "agent.tool.import",
  "id": "tool-import-001",
  "message": {
    "address": "/demo/coder",
    "alias": "lookup",
    "locator": "tool:margatroid/lookup:dev"
  }
}
```

## agent.tool.import.result

Returns the result of importing the tool.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.tool.import.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  The tool has been imported. For its definition, see `tools` in `agent.res` or `agent.sync`.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.tool.import.result",
  "id": "tool-import-001",
  "success": true,
  "data": true
}
```

failure:

```json
{
  "type": "agent.tool.import.result",
  "id": "tool-import-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```

## agent.tool.call

Executes the tool calls in a single assistant message.

client -> server

- `type` : string · required <br>
  `Possible values` : agent.tool.call <br>
  Message name.

- `id` : string · required <br>
  Request ID, 1 to 512 bytes long. Must be unique among requests in flight on this connection.

- `message` : object · required <br>
  Tool call parameters.

  - `address` : string · required <br>
    Absolute address of the target Agent.

  - `messages` : array · required <br>
    Contains one [AgentMessage](#agentmessage) of type `assistant`. Each `tool_calls[].arguments` value is a JSON string.

  - `turn` : string · optional <br>
    Associated turn ID. If omitted, the calls run independently of any turn.

example:

```json
{
  "type": "agent.tool.call",
  "id": "tool-call-001",
  "message": {
    "address": "/demo/coder",
    "messages": [
      {
        "type": "assistant",
        "tool_calls": [
          {
            "id": "call-1",
            "tool_name": "lookup",
            "arguments": "{}"
          }
        ]
      }
    ],
    "turn": "turn-001"
  }
}
```

## agent.tool.call.result

Returns the tool call results.

server -> client

- `type` : string · required <br>
  `Possible values` : agent.tool.call.result <br>
  Message name.

- `id` : string · required <br>
  The `id` of the original request.

- `success` : boolean · required <br>
  `true` on success, `false` on failure.

- `data` : array · required when success=true <br>
  List of [AgentMessage](#agentmessage) objects of type `tool_call` in call order. Each `tool_call_id` links the result to its request, and `failed` indicates whether that individual call failed.

- `error` : object · required when success=false <br>
  Error information.

  - `code` : string · required <br>
    Error code.

  - `message` : string · required <br>
    Error description.

  - `details` : object · optional <br>
    Structured error details.

success:

```json
{
  "type": "agent.tool.call.result",
  "id": "tool-call-001",
  "success": true,
  "data": [
    {
      "type": "tool_call",
      "tool_call_id": "call-1",
      "tool_name": "lookup",
      "content": "done",
      "data": [],
      "failed": false
    }
  ]
}
```

failure:

```json
{
  "type": "agent.tool.call.result",
  "id": "tool-call-001",
  "success": false,
  "error": {
    "code": "TargetMissing",
    "message": "目标地址解析失败"
  }
}
```
