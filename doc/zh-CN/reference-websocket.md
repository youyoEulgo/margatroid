# WebSocket API

[English](../reference-websocket.md) · 简体中文

## 接口目录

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

Agent 之间交换和存储的标准消息。字段由 `type` 决定。

- `type` : string · required <br>
  `Possible values` : system、user、assistant、tool_call <br>
  消息类型。

- `created_at_ms` : integer · optional · nullable <br>
  消息页写入时间，单位为 Unix 毫秒。新建和替换消息页时由宿主赋值，移动和恢复时沿用原值。

- `tag` : object · optional <br>
  Driver 定义的消息标签。

- `extension` : object · optional <br>
  消息扩展数据。Block 和快照原样保存，推理适配器按来源解析。

- `content` : string · required for system/user/tool_call; optional · nullable for assistant <br>
  消息正文。写入消息页时，`assistant` 至少提供一项：有效正文或工具调用。

- `data` : array · optional for user/tool_call <br>
  媒体列表，默认值为 `[]`。

  - object

    - `media_type` : string · required <br>
      媒体 MIME 类型。

    - `data` : string · required <br>
      媒体原始字节的标准 Base64 编码。

- `request_id` : string · optional for assistant · nullable <br>
  关联的推理请求 ID。

- `reasoning` : string · optional for assistant · nullable <br>
  累计思考文本。

- `tool_calls` : array · optional for assistant <br>
  工具调用列表，默认值为 `[]`。每条消息最多保存 256 个调用。

  - object

    - `id` : string · required <br>
      调用 ID，单条消息内唯一，长度为 1 至 256 字节，至少含一个可见字符。

    - `tool_name` : string · required <br>
      工具名称，长度为 1 至 64 字节，至少含一个可见字符。

    - `arguments` : string · required <br>
      编码为字符串的 JSON 参数对象。

- `usage` : object · optional for assistant · nullable <br>
  本次推理的 token 用量。

  - `input_tokens` : integer · required <br>
    输入 token 数。

  - `output_tokens` : integer · required <br>
    输出 token 数。

  - `cache_hit_tokens` : integer · required · nullable <br>
    缓存命中 token 数。`null` 表示服务商省略了该统计项。

- `stop_reason` : string · optional for assistant <br>
  `Possible values` : completed、tool_calls、length、content_filter <br>
  生成结束原因。`tool_calls` 表示本条消息含工具调用。

- `tool_call_id` : string · required for tool_call <br>
  对应 `tool_calls` 项的 `id`。

- `tool_name` : string · required for tool_call <br>
  执行调用的工具名称。

- `failed` : boolean · required for tool_call <br>
  `true` 表示工具执行失败，`false` 表示执行成功。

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

读取全局模型配置文件。

client -> server

- `type` : string · required <br>
  `Possible values` : model.config.req <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  空对象 `{}`。

example:

```json
{
  "type": "model.config.req",
  "id": "model-config-req-001",
  "message": {}
}
```

## model.config.res

返回模型配置文件的 UTF-8 原文。

server -> client

- `type` : string · required <br>
  `Possible values` : model.config.res <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `content` : string · required when success=true <br>
  完整配置文本，保留注释、顺序和凭据。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

模型配置文件内容或读取状态变化时，推送最新配置。解析失败时，服务端保留原文并清空可用路由。

server -> client

- `type` : string · required <br>
  `Possible values` : model.config.sync <br>
  消息名称。

- `content` : string · required · nullable <br>
  配置文件原文。初次读取期间或读取失败时为 `null`。

- `error` : object · required · nullable <br>
  读取失败时的错误信息。初次读取期间和读取成功时为 `null`。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

校验并替换全局模型配置文件。新配置从下一次推理生效。

client -> server

- `type` : string · required <br>
  `Possible values` : model.config.update <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  本次请求参数。

  - `content` : string · required <br>
    完整 TOML 文本，UTF-8 编码，最大 1 MiB。字段见[推理配置](../../crates/margatroid/inference/plugin/src/types.rs)。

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

返回模型配置更新结果。

server -> client

- `type` : string · required <br>
  `Possible values` : model.config.update.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

按类别、作用域和名称查询资源入口。

client -> server

- `type` : string · required <br>
  `Possible values` : resource.req <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  各筛选条件同时精确匹配。`{}` 查询全部资源。

  - `type` : string · optional <br>
    `Possible values` : driver、tool、message、wrapper <br>
    资源类别。

  - `scope` : string · optional <br>
    资源作用域，使用单个路径段，保留首尾空格。

  - `name` : string · optional <br>
    资源名称，格式同 `scope`。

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

返回匹配的资源，按 `type`、`scope`、`name`、`tag` 依次升序排列。

server -> client

- `type` : string · required <br>
  `Possible values` : resource.res <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `resources` : array · required when success=true <br>
  匹配的资源列表。匹配数量为零时返回 `[]`。

  - object

    - `address` : string · required <br>
      资源标识，格式为 `type:scope/name:tag`，例如 `driver:margatroid/assistant:dev`。

    - `type` : string · required <br>
      `Possible values` : driver、tool、message、wrapper <br>
      资源类别。

    - `scope` : string · required <br>
      资源作用域。

    - `name` : string · required <br>
      资源名称。

    - `tag` : string · required <br>
      资源版本标签。

    - `path` : string · required <br>
      入口文件的绝对路径。`driver` 和 `tool` 使用 `main.lua`，`message` 使用 `message.toml`，`wrapper` 在 Windows 使用 `main.cmd`，在 Unix 使用 `main.sh`。

    - `tool_path` : string · required · nullable <br>
      `driver` 和 `tool` 的启动路径，值同 `path`。`message` 和 `wrapper` 取 `null`。

- `error` : object · required when success=false <br>
  查询错误。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

查询已加载的 Workspace 及其 Agent 登记。

client -> server

- `type` : string · required <br>
  `Possible values` : workspace.req <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  空对象 `{}`。

example:

```json
{
  "type": "workspace.req",
  "id": "workspace-req-001",
  "message": {}
}
```

## workspace.res

返回 Workspace 列表及其 Agent 登记。

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.res <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `workspaces` : array · required when success=true <br>
  当前已加载的 Workspace 列表。

  - object

    - `address` : string · required <br>
      Workspace 绝对地址，例如 `/demo`。

    - `alias` : string · required <br>
      Workspace 展示名称。

    - `project_root` : string · required <br>
      项目根目录的绝对路径。

    - `status` : string · required <br>
      `Possible values` : running、deleting、error <br>
      Workspace 运行状态。

    - `agents` : array · required <br>
      该 Workspace 的全部 Agent 登记，含普通、临时和归档记录。

      - object

        - `id` : string · required <br>
          Agent 登记 ID，归档后沿用原值。

        - `parent_node` : string · required <br>
          创建者地址，指向父 Workspace 或 Agent。

        - `node_name` : string · required · nullable <br>
          Workspace 内的节点名。临时和归档记录取 `null`。

        - `alias` : string · required · nullable <br>
          展示别名，允许重名。

        - `category` : string · required <br>
          `Possible values` : normal、temporary、archived <br>
          登记类别。运行状态见 [agent.res](#agentres)。

        - `tool_path` : string · required <br>
          创建该 Agent 的 Driver 入口文件绝对路径。

        - `tool_arguments` : object · required <br>
          上次启动时登记的 Driver 参数。再次启动时，`node_name` 和 `alias` 取当前登记值。

        - `database` : object · required <br>
          `version` 为实际版本（不可读时为 `null`），`current_version` 为宿主要求的整数版本。`status`: `compatible`, `upgrade_required`, `newer`, `unsupported`, `unavailable`.

        - `previous_node_name` : string · required · nullable <br>
          归档前的节点名，默认值为 `null`。

        - `previous_alias` : string · required · nullable <br>
          归档前的别名，默认值为 `null`。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

Workspace 状态或 Agent 登记变化时，推送完整列表。

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.sync <br>
  消息名称。

- `workspaces` : array · required <br>
  当前已加载的 Workspace 列表。

  - object

    - `address` : string · required <br>
      Workspace 绝对地址，例如 `/demo`。

    - `alias` : string · required <br>
      Workspace 展示名称。

    - `project_root` : string · required <br>
      项目根目录的绝对路径。

    - `status` : string · required <br>
      `Possible values` : running、deleting、error <br>
      Workspace 运行状态。

    - `agents` : array · required <br>
      该 Workspace 的全部 Agent 登记，含普通、临时和归档记录。

      - object

        - `id` : string · required <br>
          Agent 登记 ID，归档后沿用原值。

        - `parent_node` : string · required <br>
          创建者地址，指向父 Workspace 或 Agent。

        - `node_name` : string · required · nullable <br>
          Workspace 内的节点名。临时和归档记录取 `null`。

        - `alias` : string · required · nullable <br>
          展示别名，允许重名。

        - `category` : string · required <br>
          `Possible values` : normal、temporary、archived <br>
          登记类别。运行状态见 [agent.res](#agentres)。

        - `tool_path` : string · required <br>
          创建该 Agent 的 Driver 入口文件绝对路径。

        - `tool_arguments` : object · required <br>
          上次启动时登记的 Driver 参数。再次启动时，`node_name` 和 `alias` 取当前登记值。

        - `database` : object · required <br>
          `version` 为实际版本（不可读时为 `null`），`current_version` 为宿主要求的整数版本。`status`: `compatible`, `upgrade_required`, `newer`, `unsupported`, `unavailable`.

        - `previous_node_name` : string · required · nullable <br>
          归档前的节点名，默认值为 `null`。

        - `previous_alias` : string · required · nullable <br>
          归档前的别名，默认值为 `null`。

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

创建 Workspace 管理目录和数据库，挂载工作区。

client -> server

- `type` : string · required <br>
  `Possible values` : workspace.create <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  本次请求参数。

  - `address` : string · required <br>
    Workspace 绝对地址，根节点下的单段路径，例如 `/demo`。

  - `alias` : string · required <br>
    Workspace 展示别名。

  - `project_root` : string · required <br>
    已有项目根目录的绝对路径。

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

返回 Workspace 创建结果。

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.create.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

关闭工作区内的任务与 Agent，删除管理目录，保留项目文件。

client -> server

- `type` : string · required <br>
  `Possible values` : workspace.delete <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  本次请求参数。

  - `address` : string · required <br>
    待删除的 Workspace 地址。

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

返回 Workspace 删除结果。

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.delete.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

修改运行中 Workspace 的展示别名。

client -> server

- `type` : string · required <br>
  `Possible values` : workspace.rename <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  别名修改参数。

  - `address` : string · required <br>
    Workspace 绝对地址，例如 `/demo`。

  - `alias` : string · required <br>
    新别名。使用可打印字符，至少含一个可见字符，保留首尾空格，允许重名。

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

返回别名修改结果。

server -> client

- `type` : string · required <br>
  `Possible values` : workspace.rename.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

注册当前 WebSocket 连接。每条连接注册一次，注册成功后发送业务请求。

client -> server

- `type` : string · required <br>
  `Possible values` : connection.register <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  连接注册信息。

  - `client_type` : string · required <br>
    `Possible values` : webui <br>
    工作台与 Driver UI 使用的客户端类型。

  - `name` : string · optional <br>
    当前连接名称，在已注册连接中唯一。省略时由服务端分配。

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

返回注册结果和连接身份。

server -> client

- `type` : string · required <br>
  `Possible values` : connection.register.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `client` : object · required when success=true <br>
  当前连接身份。

  - `name` : string · required <br>
    服务端确认的连接名称。

  - `client_type` : string · required <br>
    `Possible values` : webui <br>
    客户端类型。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

查询当前活动的 Agent 实例。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.req <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  空对象 `{}`。

example:

```json
{
  "type": "agent.req",
  "id": "agent-list-001",
  "message": {}
}
```

## agent.res

返回当前活动的 Agent 实例列表。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.res <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。
- `agents` : array · required when success=true <br>
  全部活动实例。

  - object

    - `address` : string · required <br>
      Agent 绝对地址。

    - `workspace` : string · required <br>
      所属 Workspace 的绝对地址。

    - `sync_payload` : JSON · required · nullable <br>
      Driver 发布的同步载荷。初始值和清空后的值为 `null`。

    - `creator` : object · required <br>
      创建该 Agent 的任务。

      - `address` : string · required <br>
        创建者的 Workspace 或 Agent 地址。

      - `task_id` : string · required <br>
        创建任务在父节点中的 ID。

    - `status` : string · required <br>
      `Possible values` : starting、running、closing <br>
      实例状态。清理期间为 `closing`，清理完成后移出列表。

    - `tools` : array · required <br>
      已导入和动态注册的工具列表。

      - object

        - `alias` : string · required <br>
          工具调用别名。

        - `script_path` : string · required <br>
          工具入口 `main.lua` 的绝对路径。

        - `description` : string · required <br>
          工具说明。

        - `input_schema` : object · required <br>
          工具参数的 JSON Schema。

        - `owner_task_id` : string · required · nullable <br>
          持有该工具的任务 ID。任务结束时移除工具，静态工具取 `null`。

        - `binding` : JSON · required · nullable <br>
          工具绑定的 JSON 数据，默认值为 `null`。

    - `wrappers` : array · required <br>
      已登记的 wrapper 列表。

      - object

        - `alias` : string · required <br>
          wrapper 资源别名。

        - `path` : string · required <br>
          wrapper 入口的绝对路径（Windows 为 `main.cmd`，Unix 为 `main.sh`）。

    - `wrapper` : string · required · nullable <br>
      当前选中的 wrapper 别名，默认值为 `null`。

    - `model` : object · required · nullable <br>
      当前模型路由信息。路由就绪前为 `null`。

      - `id` : string · required <br>
        模型路由 ID。

      - `model` : string · required <br>
        模型名称。

      - `provider` : string · required <br>
        模型服务商。

      - `api_type` : string · required <br>
        路由使用的 API 类型。

      - `context_window_tokens` : integer · required <br>
        上下文窗口大小，单位为 token。

      - `thinking` : string · required · nullable <br>
        思考模式，默认值为 `null`。

      - `reasoning_effort` : string · required · nullable <br>
        推理强度，默认值为 `null`。

    - `error` : object · required · nullable <br>
      创建任务的错误信息，正常时为 `null`。

      - `code` : string · required <br>
        错误码。

      - `message` : string · required <br>
        错误说明。

      - `details` : object · optional <br>
        结构化错误详情。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

Agent 实例状态变化时，推送完整实例列表。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.sync <br>
  消息名称。

- `agents` : array · required <br>
  全部活动实例。

  - object

    - `address` : string · required <br>
      Agent 绝对地址。

    - `workspace` : string · required <br>
      所属 Workspace 的绝对地址。

    - `sync_payload` : JSON · required · nullable <br>
      Driver 发布的同步载荷。初始值和清空后的值为 `null`。

    - `creator` : object · required <br>
      创建该 Agent 的任务。

      - `address` : string · required <br>
        创建者的 Workspace 或 Agent 地址。

      - `task_id` : string · required <br>
        创建任务在父节点中的 ID。

    - `status` : string · required <br>
      `Possible values` : starting、running、closing <br>
      实例状态。清理期间为 `closing`，清理完成后移出列表。

    - `tools` : array · required <br>
      已导入和动态注册的工具列表。

      - object

        - `alias` : string · required <br>
          工具调用别名。

        - `script_path` : string · required <br>
          工具入口 `main.lua` 的绝对路径。

        - `description` : string · required <br>
          工具说明。

        - `input_schema` : object · required <br>
          工具参数的 JSON Schema。

        - `owner_task_id` : string · required · nullable <br>
          持有该工具的任务 ID。任务结束时移除工具，静态工具取 `null`。

        - `binding` : JSON · required · nullable <br>
          工具绑定的 JSON 数据，默认值为 `null`。

    - `wrappers` : array · required <br>
      已登记的 wrapper 列表。

      - object

        - `alias` : string · required <br>
          wrapper 资源别名。

        - `path` : string · required <br>
          wrapper 入口的绝对路径（Windows 为 `main.cmd`，Unix 为 `main.sh`）。

    - `wrapper` : string · required · nullable <br>
      当前选中的 wrapper 别名，默认值为 `null`。

    - `model` : object · required · nullable <br>
      当前模型路由信息。路由就绪前为 `null`。

      - `id` : string · required <br>
        模型路由 ID。

      - `model` : string · required <br>
        模型名称。

      - `provider` : string · required <br>
        模型服务商。

      - `api_type` : string · required <br>
        路由使用的 API 类型。

      - `context_window_tokens` : integer · required <br>
        上下文窗口大小，单位为 token。

      - `thinking` : string · required · nullable <br>
        思考模式，默认值为 `null`。

      - `reasoning_effort` : string · required · nullable <br>
        推理强度，默认值为 `null`。

    - `error` : object · required · nullable <br>
      创建任务的错误信息，正常时为 `null`。

      - `code` : string · required <br>
        错误码。

      - `message` : string · required <br>
        错误说明。

      - `details` : object · optional <br>
        结构化错误详情。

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

启动 Agent。`existing` 使用已有登记，`new` 使用指定的 Driver 和参数。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.start <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  启动参数。`mode` 决定字段组合。

  - `mode` : string · required <br>
    `Possible values` : existing、new <br>
    启动方式。

  - `workspace` : string · required <br>
    所属 Workspace 的绝对地址。

  - `node_name` : string · required when mode=existing <br>
    已登记的普通节点名。子 Agent 启动时原父节点处于运行状态。

  - `tool_path` : string · required when mode=new <br>
    Driver 入口文件的绝对路径，取自 [resource.res](#resourceres) 的 `tool_path`。

  - `arguments` : object · required when mode=new <br>
    符合 Driver 参数定义的对象。内置助手使用 `node_name`、`alias`、`path`，省略 `node_name` 时创建临时节点。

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

返回 Driver 启动调用的结果。实例就绪时，[agent.sync](#agentsync) 中的 `status` 为 `running`。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.start.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

关闭创建任务及其绑定的全部 Agent，保留节点登记和持久数据。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.stop <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  本次请求参数。

  - `address` : string · required <br>
    目标 Agent 绝对地址，例如 `/demo/coder`。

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

返回创建任务及绑定实例的关闭结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.stop.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

仅允许对已停止且状态为 `upgrade_required` 的普通 Agent 显式升级。使用登记 ID 和用户确认的版本区间，不是运行时地址。版本不符、节点忙或无完整迁移路径时拒绝。升级不会启动 Agent。

```json
{"type":"agent.database.upgrade","id":"upgrade-1","message":{"workspace":"/demo","agent_id":"0123456789abcdef0123456789abcdef","from_version":11,"to_version":12}}
```

## agent.database.upgrade.result

server -> client

失败时返回 `success:false` 和 `error`。成功后通过 `workspace.sync` 或 `workspace.req` 确认新状态。

```json
{"type":"agent.database.upgrade.result","id":"upgrade-1","success":true}
```

## agent.archive

归档指定的普通节点。运行中的节点先关闭创建任务，再移动目录并更新登记。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.archive <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  本次请求参数。

  - `workspace` : string · required <br>
    所属 Workspace 的绝对地址。

  - `node_name` : string · required <br>
    待归档的普通节点名。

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

返回 Agent 归档结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.archive.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

按登记 ID 修改普通、临时或归档 Agent 的展示别名。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.rename <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  别名修改参数。

  - `workspace` : string · required <br>
    所属 Workspace 绝对地址，例如 `/demo`。

  - `agent_id` : string · required <br>
    `workspace.res` 中的 Agent 登记 ID，长度为 1 至 512 字节，按原值匹配。

  - `alias` : string · required · nullable <br>
    新别名。字符串规则同 [workspace.rename](#workspacerename)，传 `null` 清除别名。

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

返回别名修改结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.rename.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

查询指定 Agent 的 Driver UI 资源。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.ui.req <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  本次请求参数。

  - `address` : string · required <br>
    目标 Agent 绝对地址。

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

返回当前 UI 资源。首次读取期间返回 `AgentUiNotReady`。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.ui.res <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `address` : string · required <br>
  目标 Agent 的绝对地址。

- `ui` : object · required when success=true · nullable <br>
  完整 UI 资源。目录缺失时为 `null`。

  - `revision` : string · required <br>
    资源路径、媒体类型和文件内容的摘要，格式为 `sha256:` 加 64 位小写十六进制字符串。

  - `entry` : string · required <br>
    `Possible values` : index.html <br>
    入口文件名，对应 `files` 中的一个文件。

  - `files` : array · required <br>
    完整文件列表，按 `path` 升序排列，路径唯一。

    - object

      - `path` : string · required <br>
        相对 UI 根目录的文件路径，分隔符为 `/`。

      - `media_type` : string · required <br>
        文件的 Content-Type，包含适用字符集。

      - `data` : string · required <br>
        文件内容的标准 Base64 编码。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

UI 文件或目录变化时，推送完整资源。连续变化合并至文件稳定 100 ms 后发布。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.ui.sync <br>
  消息名称。

- `address` : string · required <br>
  UI 所属 Agent 的绝对地址。

- `ui` : object · required · nullable <br>
  完整 UI 资源。目录缺失或读取失败时为 `null`。

  - `revision` : string · required <br>
    资源路径、媒体类型和文件内容的摘要，格式为 `sha256:` 加 64 位小写十六进制字符串。

  - `entry` : string · required <br>
    `Possible values` : index.html <br>
    入口文件名，对应 `files` 中的一个文件。

  - `files` : array · required <br>
    完整文件列表，按 `path` 升序排列，路径唯一。

    - object

      - `path` : string · required <br>
        相对 UI 根目录的文件路径，分隔符为 `/`。

      - `media_type` : string · required <br>
        文件的 Content-Type，包含适用字符集。

      - `data` : string · required <br>
        文件内容的标准 Base64 编码。

- `error` : object · required · nullable <br>
  读取失败时的错误信息，其他情况为 `null`。读取恢复时推送完整资源。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

查询 Agent 的当前回合。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.turn.req <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  查询参数。

  - `address` : string · required <br>
    Agent 绝对地址。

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

返回当前回合状态。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.res <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `state` : object · required when success=true <br>
  当前回合状态。

  - `address` : string · required <br>
    Agent 绝对地址。

  - `turn` : string · required · nullable <br>
    当前回合 ID。空闲时为 `null`。

- `error` : object · required when success=false <br>
  查询错误。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

回合开始、切换或结束时，推送当前回合状态。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.sync <br>
  消息名称。

- `address` : string · required <br>
  Agent 绝对地址。

- `turn` : string · required · nullable <br>
  当前回合 ID。空闲时为 `null`。

example:

```json
{
  "type": "agent.turn.sync",
  "address": "/demo/coder",
  "turn": null
}
```

## agent.turn.abort

中止指定 Agent 的指定回合。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.turn.abort <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  中止目标。

  - `address` : string · required <br>
    Agent 绝对地址。

  - `turn` : string · required <br>
    目标回合 ID。回合已切换时返回 `TargetChanged`。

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

返回指定回合的中止结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.abort.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

查询指定 Agent 的活跃工具任务和当前输出。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.task.req <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  查询参数。

  - `address` : string · required <br>
    目标 Agent 绝对地址。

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

返回活跃任务的完整列表。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.task.res <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `address` : string · required <br>
  目标 Agent 的绝对地址。

- `tasks` : array · required when success=true <br>
  全部活跃任务，含已交付结果且仍在运行的任务。

  - object

    - `task_id` : string · required <br>
      当前 Agent 内的任务 ID。

    - `call_id` : string · required <br>
      创建该任务的原工具调用 ID。

    - `alias` : string · required <br>
      任务启动时的工具别名。

    - `returned` : boolean · required <br>
      `true` 表示任务已向调用方交付结果。交付后任务可以继续运行。

    - `output` : array · required <br>
      任务当前保留的完整输出窗口。脚本的读取游标保持原位。

    - `error` : object · required · nullable <br>
      任务错误信息，正常时为 `null`。

      - `code` : string · required <br>
        错误码。

      - `message` : string · required <br>
        错误说明。

      - `details` : object · optional <br>
        结构化错误详情。

- `error` : object · required when success=false <br>
  查询错误。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

任务状态或输出变化时，推送全部活跃任务及其当前输出。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.task.sync <br>
  消息名称。

- `address` : string · required <br>
  任务所属 Agent 的绝对地址。

- `tasks` : array · required <br>
  全部活跃任务。空数组表示任务数为零。

  - object

    - `task_id` : string · required <br>
      当前 Agent 内的任务 ID。

    - `call_id` : string · required <br>
      创建该任务的原工具调用 ID。

    - `alias` : string · required <br>
      任务启动时的工具别名。

    - `returned` : boolean · required <br>
      `true` 表示任务已向调用方交付结果。交付后任务可以继续运行。

    - `output` : array · required <br>
      任务当前保留的完整输出窗口。脚本的读取游标保持原位。

    - `error` : object · required · nullable <br>
      任务错误信息，正常时为 `null`。

      - `code` : string · required <br>
        错误码。

      - `message` : string · required <br>
        错误说明。

      - `details` : object · optional <br>
        结构化错误详情。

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

查询 Agent 的累计推理用量。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.usage.req <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  查询参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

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

返回 Agent 的累计推理用量。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.usage.res <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `address` : string · required <br>
  目标 Agent 的绝对地址。

- `revision` : integer · required when success=true <br>
  用量版本，初始值为 0，等于 `usage.inference_count`。

- `usage` : object · required when success=true <br>
  累计用量。各项均为 u64，初始值为 0。

  - `input_tokens` : integer · required <br>
    累计输入 token 数。

  - `output_tokens` : integer · required <br>
    累计输出 token 数。

  - `cache_hit_tokens` : integer · required <br>
    累计命中的输入 token 数。

  - `cache_reported_input_tokens` : integer · required <br>
    仅累计报告缓存命中数的请求所用的输入 token，命中数为 0 时也计入。

  - `inference_count` : integer · required <br>
    成功提交推理用量的次数。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

分母大于 0 时，缓存命中率为 `cache_hit_tokens / cache_reported_input_tokens`。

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

推理用量提交后，推送最新累计值。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.usage.sync <br>
  消息名称。

- `address` : string · required <br>
  目标 Agent 的绝对地址。

- `revision` : integer · required <br>
  用量版本，初始值为 0，等于 `usage.inference_count`。

- `usage` : object · required <br>
  累计用量。各项均为 u64，初始值为 0。

  - `input_tokens` : integer · required <br>
    累计输入 token 数。

  - `output_tokens` : integer · required <br>
    累计输出 token 数。

  - `cache_hit_tokens` : integer · required <br>
    累计命中的输入 token 数。

  - `cache_reported_input_tokens` : integer · required <br>
    仅累计报告缓存命中数的请求所用的输入 token，命中数为 0 时也计入。

  - `inference_count` : integer · required <br>
    成功提交推理用量的次数。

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

推送 Driver 发出的一次性通知。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.driver.notify <br>
  消息名称。

- `address` : string · required <br>
  目标 Agent 的绝对地址。

- `value` : JSON · required · nullable <br>
  Driver 自定义的通知内容。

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

Agent 的 Block 发生变化时，推送当前版本。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.sync <br>
  消息名称。

- `address` : string · required <br>
  目标 Agent 的绝对地址。

- `revision` : integer · required <br>
  当前实例的 Block 变更计数（u64）。消息内容通过 [agent.evaluate](#agentevaluate) 查询。

example:

```json
{
  "type": "agent.block.sync",
  "address": "/demo/coder",
  "revision": 8
}
```

## agent.log.req

查询指定 Agent 的一页会话日志。结果按 `sequence` 升序排列。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.log.req <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  默认读取最近一页。指定上界时向前读取；指定下界时从下界向后读取。

  - `address` : string · required <br>
    目标 Agent 绝对地址。

  - `before_sequence` : integer · optional <br>
    序号上界，范围为 0 至 2⁶³−1。返回序号小于该值的记录。

  - `after_sequence` : integer · optional <br>
    序号下界，范围为 0 至 2⁶³−1。返回序号大于该值的记录。双边查询时下界小于上界。

  - `limit` : integer · optional <br>
    每页条数上限，取正整数，默认值为 50。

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

返回一页按 `sequence` 升序排列的日志。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.log.res <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `address` : string · required <br>
  目标 Agent 的绝对地址。

- `records` : array · required when success=true <br>
  当前页的日志记录。空页返回 `[]`。

  - object

    - `sequence` : integer · required <br>
      Agent 日志序号，范围为 1 至 2⁶³−1。

    - `created_at_ms` : integer · required <br>
      持久化时间，单位为 Unix 毫秒。

    - `level` : string · required <br>
      日志级别：`debug`、`info`、`warn`、`error`。

    - `source` : string · required <br>
      日志来源：`driver`、`tool`、`host`。`host` 表示当前 Agent 的宿主执行诊断。

    - `stage` : string · required <br>
      执行阶段，例如 `load`、`configure`、`execute`。

    - `message` : string · required <br>
      日志正文。

    - `details_json` : JSON · required · nullable <br>
      日志附加数据。

    - `context_json` : JSON · required · nullable <br>
      回合、任务、调用和工具别名等关联信息。

    - `origin` : string · required · nullable <br>
      程序来源。

    - `raw_error` : string · required · nullable <br>
      原始错误文本。

    - `traceback` : string · required · nullable <br>
      Lua 调用栈。

- `next_before_sequence` : integer · required when success=true · nullable <br>
  向前翻页的游标。到达区间起点时为 `null`。

- `next_after_sequence` : integer · required when success=true · nullable <br>
  向后翻页的游标。到达区间终点时为 `null`，翻页时保留原上界。

- `error` : object · required when success=false <br>
  查询错误。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

日志提交后，推送本次新增的记录。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.log.sync <br>
  消息名称。

- `address` : string · required <br>
  目标 Agent 绝对地址。

- `records` : array · required <br>
  新增日志，按 `sequence` 升序排列。记录由 `address` 和 `sequence` 共同标识。

  - object

    - `sequence` : integer · required <br>
      Agent 日志序号，范围为 1 至 2⁶³−1。

    - `created_at_ms` : integer · required <br>
      持久化时间，单位为 Unix 毫秒。

    - `level` : string · required <br>
      日志级别：`debug`、`info`、`warn`、`error`。

    - `source` : string · required <br>
      日志来源：`driver`、`tool`、`host`。`host` 表示当前 Agent 的宿主执行诊断。

    - `stage` : string · required <br>
      执行阶段，例如 `load`、`configure`、`execute`。

    - `message` : string · required <br>
      日志正文。

    - `details_json` : JSON · required · nullable <br>
      日志附加数据。

    - `context_json` : JSON · required · nullable <br>
      回合、任务、调用和工具别名等关联信息。

    - `origin` : string · required · nullable <br>
      程序来源。

    - `raw_error` : string · required · nullable <br>
      原始错误文本。

    - `traceback` : string · required · nullable <br>
      Lua 调用栈。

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

推送本次生成的累计正文和思考文本。两项至少一项有内容。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.message.chunk.sync <br>
  消息名称。

- `address` : string · required <br>
  所属 Agent 的绝对地址。

- `turn` : string · required · nullable <br>
  关联的回合 ID。独立调用时为 `null`。

- `tag` : object · required · nullable <br>
  Driver 提供的标签，同一次生成中保持一致，默认值为 `null`。

- `generation` : string · required <br>
  本次生成的唯一标识。

- `sequence` : integer · required <br>
  流式快照序号，取正整数，在同一 `address` 和 `generation` 内严格递增。

- `content` : string · required <br>
  累计正文，初始值为 `""`。

- `reasoning` : string · required <br>
  累计思考文本，初始值为 `""`。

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

生成完成时推送完整的 `assistant` 消息。Block 变更由 [agent.block.sync](#agentblocksync) 推送。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.message.full.sync <br>
  消息名称。

- `address` : string · required <br>
  所属 Agent 的绝对地址。

- `turn` : string · required · nullable <br>
  关联的回合 ID。独立调用时为 `null`。

- `tag` : object · required · nullable <br>
  Driver 提供的标签，同一次生成中保持一致，默认值为 `null`。

- `generation` : string · required <br>
  本次生成的唯一标识，与对应的 `chunk` 共用。

- `message` : object · required <br>
  [AgentMessage](#agentmessage) 中的 `assistant` 消息。顶层 `tag` 为对象时，`message.tag` 取相同值；为 `null` 时省略 `message.tag`。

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

向运行中的 Agent 投递用户消息。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.message.send <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  消息投递参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `messages` : array · required <br>
    按顺序投递的 [AgentMessage](#agentmessage) 列表，至少一条，类型为 `user`。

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

返回消息投递结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.message.send.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  消息已进入创建任务的接收队列。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

按 消息表达式读取消息。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.evaluate <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  表达式求值参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `expression` : string · required <br>
    [消息表达式](reference-messages.md#文本语法)，最长 16 KiB。例如 `recent[len-10:len]` 读取最后至多 10 条消息。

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

返回表达式求值结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.evaluate.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : array · required when success=true <br>
  按表达式顺序排列的 [AgentMessage](#agentmessage) 列表，空序列为 `[]`。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

读取 Driver 默认配置与 Agent 保存的覆盖合并后的有效配置。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.get <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  配置查询参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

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

返回配置查询结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.get.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : object · required when success=true <br>
  完整配置对象。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

写入显式覆盖。表按字段递归合并，数组和标量整体替换。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.set <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  配置项写入参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `path` : string · required <br>
    点分隔的配置键路径，例如 `display.language`，最长 4096 字节。

  - `value` : JSON · required <br>
    可转换为 TOML 的配置值。删除配置项使用 [agent.config.delete](#agentconfigdelete)。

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

返回配置项写入结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.set.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  配置项已保存。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

屏蔽该路径，即使 Driver 提供默认值也不显示。用 Driver 命令 [exc.config:reset](reference-driver.md#excconfigreset) 恢复继承。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.delete <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  配置项删除参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `path` : string · required <br>
    点分隔的配置键路径，例如 `display.language`，最长 4096 字节。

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

返回配置项删除结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.delete.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  已屏蔽该路径。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

读取由 Agent 有效配置生成的 TOML 文本及其版本。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.read <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  有效配置文本读取参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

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

返回有效配置文本读取结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.read.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : object · required when success=true <br>
  同一次读取生成的 TOML 文本和版本。

  - `content` : string · required <br>
    有效配置的 UTF-8 TOML 文本，不保留注释和格式。

  - `revision` : string · required <br>
    `content` 的 UTF-8 字节的 SHA-256 摘要，64 位小写十六进制字符串。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

提交编辑后的完整 TOML 和上次读取的版本。版本匹配时，服务端只保存相对有效配置的字段值差异，删去的字段会被屏蔽。未改动的覆盖和屏蔽保持不变。注释和格式不会保存，下次编辑前请重新读取。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.config.update <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  配置更新参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `content` : string · required <br>
    完整 TOML 文本，UTF-8 编码，最大 1 MiB，允许空字符串。

  - `revision` : string · required <br>
    [agent.config.read.result](#agentconfigreadresult) 返回的 `data.revision`。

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

返回配置更新结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.config.update.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  配置已保存。运行时模型通过 [agent.model.set](#agentmodelset) 激活。

- `error` : object · required when success=false <br>
  版本冲突时返回 `ConfigConflict`，保留当前配置。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

切换当前 Agent 的运行时 wrapper。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.wrapper.set <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  wrapper 选择参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `alias` : string · required · nullable <br>
    取 `agent.res` 中 `wrappers[].alias` 的值。`null` 表示取消选择。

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

返回 wrapper 选择结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.wrapper.set.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  选择已生效。`agent.sync` 中的 `wrapper` 表示当前选择。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

设置当前 Agent 的运行时推理参数。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.model.set <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  模型设置参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `parameters` : object · required <br>
    模型路由和推理选项。

    - `model` : string · required <br>
      已配置的模型路由 ID。

    - `temperature` : number · optional <br>
      采样温度，范围为 0 至 2。

    - `top_p` : number · optional <br>
      核采样概率，范围为 0 至 1。

    - `max_output_tokens` : integer · optional <br>
      输出 token 数上限，取正整数。

    - `stop` : array · optional <br>
      停止字符串列表。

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

返回模型设置结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.model.set.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  推理参数已生效。`agent.res` 和 `agent.sync` 中的 `model` 提供当前模型信息。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

按名称创建 Block，同名 Block 保留原内容。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.create <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  Block 创建参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `block` : string · required <br>
    Block 名称，格式为 `[A-Za-z_][A-Za-z0-9_-]*`。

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

返回 Block 创建结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.create.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  Block 已就绪。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

读取指定 Block 的全部消息和编辑版本。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.read <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  Block 读取参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `block` : string · required <br>
    Block 名称，格式为 `[A-Za-z_][A-Za-z0-9_-]*`。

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

返回 Block 读取结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.read.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : object · required when success=true <br>
  同一次读取的消息列表和版本。

  - `messages` : array · required <br>
    按原位置排列的 [AgentMessage](#agentmessage) 列表，空块为 `[]`。

  - `revision` : string · required <br>
    完整消息列表的版本，64 位小写十六进制字符串。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

按版本替换或删除 Block 中的一条消息。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.edit <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  Block 编辑参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `block` : string · required <br>
    Block 名称，格式为 `[A-Za-z_][A-Za-z0-9_-]*`。

  - `index` : integer · required <br>
    原消息在完整 Block 中的下标（u64），从 0 开始。

  - `revision` : string · required <br>
    [agent.block.read.result](#agentblockreadresult) 返回的 `data.revision`。

  - `messages` : array · required <br>
    一条 [AgentMessage](#agentmessage) 表示原位替换，`[]` 表示删除。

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

返回 Block 编辑结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.edit.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  编辑已提交。删除后，后续消息下标依次减 1。

- `error` : object · required when success=false <br>
  版本冲突时返回 `BlockConflict`，保留当前 Block。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

整体替换 Block 的消息列表。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.set <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  Block 替换参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `block` : string · required <br>
    Block 名称，格式为 `[A-Za-z_][A-Za-z0-9_-]*`。

  - `messages` : array · required <br>
    新的 [AgentMessage](#agentmessage) 列表，`[]` 表示清空。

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

返回 Block 替换结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.set.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  Block 内容已替换。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

按数组顺序向 Block 末尾追加消息。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.append <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  消息追加参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `block` : string · required <br>
    Block 名称，格式为 `[A-Za-z_][A-Za-z0-9_-]*`。

  - `messages` : array · required <br>
    待追加的 [AgentMessage](#agentmessage) 列表。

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

返回消息追加结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.append.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  消息已写入 Block。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

为当前 Agent 的全部 Block 创建一份快照。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.snapshot <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  快照创建参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `name` : string · optional <br>
    唯一名称，长度为 1 至 200 字节。可用字母、数字、`_`、`-`，中间可含 `.`。省略时自动命名。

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

返回快照创建结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.snapshot.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  快照已创建。编号见 [agent.block.snapshots](#agentblocksnapshots)。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

列出 Agent 的当前时间线及全部 Block 快照。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.snapshots <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  快照查询参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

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

返回快照查询结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.snapshots.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : object · required when success=true <br>
  时间线和快照目录。

  - `timeline` : object · required <br>
    当前时间线。

    - `snapshot_id` : integer · required <br>
      当前时间线的编号，固定为 0。

    - `name` : string · required <br>
      当前时间线名称。

    - `file_name` : string · required <br>
      对应的索引文件名。

    - `upstream_id` : integer · required · nullable <br>
      上游快照编号，根节点取 `null`。

  - `snapshots` : array · required <br>
    已保存的快照列表。

    - object

      - `snapshot_id` : integer · required <br>
        快照编号，取正整数。

      - `name` : string · required <br>
        快照名称。

      - `file_name` : string · required <br>
        对应的索引文件名。

      - `upstream_id` : integer · required · nullable <br>
        上游快照编号，根节点取 `null`。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

归档当前时间线，将全部 Block 恢复到指定快照。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.block.restore <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  快照恢复参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `id` : integer · required <br>
    [agent.block.snapshots](#agentblocksnapshots) 返回的正整数 `snapshot_id`。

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

返回快照恢复结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.block.restore.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  快照恢复完成。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

为指定 Agent 开始一个回合。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.turn.start <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  回合启动参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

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

返回回合启动结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.start.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : string · required when success=true <br>
  新回合 ID，用于结束回合、中止回合或关联工具调用。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

等待关联推理清理完成，结束指定回合。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.turn.finish <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  回合结束参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `turn` : string · required <br>
    [agent.turn.start.result](#agentturnstartresult) 返回的回合 ID。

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

返回回合结束结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.turn.finish.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  指定回合已结束。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

向 Agent 的创建任务投递一个 JSON 值。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.driver.send <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  Driver 输入投递参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `value` : JSON · required · nullable <br>
    `task:receive()` 读取的输入。内置 Assistant 支持 `{"type":"continue"}` 和 `{"type":"compact"}`。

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

返回 Driver 输入投递结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.driver.send.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  输入已进入创建任务的接收队列。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

为 Agent 导入工具。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.tool.import <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  工具导入参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `alias` : string · required <br>
    工具调用别名，与当前工具及 wrapper 共用名称空间。格式为 `[A-Za-z_][A-Za-z0-9_-]*`。

  - `locator` : string · required <br>
    工具资源标识，格式为 `tool:scope/name:tag`。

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

返回工具导入结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.tool.import.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : boolean · required when success=true <br>
  `Possible values` : true <br>
  工具已导入。工具定义见 `agent.res` 或 `agent.sync` 中的 `tools`。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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

执行一条助手消息中的工具调用。

client -> server

- `type` : string · required <br>
  `Possible values` : agent.tool.call <br>
  消息名称。

- `id` : string · required <br>
  请求 ID，在当前连接的在途请求中唯一，长度为 1 至 512 字节。

- `message` : object · required <br>
  工具调用参数。

  - `address` : string · required <br>
    目标 Agent 的绝对地址。

  - `messages` : array · required <br>
    包含一条 `assistant` 类型的 [AgentMessage](#agentmessage)。每项 `tool_calls[].arguments` 为 JSON 字符串。

  - `turn` : string · optional <br>
    关联的回合 ID。省略时独立执行。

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

返回工具调用结果。

server -> client

- `type` : string · required <br>
  `Possible values` : agent.tool.call.result <br>
  消息名称。

- `id` : string · required <br>
  原请求的 `id`。

- `success` : boolean · required <br>
  `true` 表示成功，`false` 表示失败。

- `data` : array · required when success=true <br>
  按调用顺序排列的 `tool_call` 类型 [AgentMessage](#agentmessage) 列表。`tool_call_id` 关联请求，`failed` 表示单项执行结果。

- `error` : object · required when success=false <br>
  错误信息。

  - `code` : string · required <br>
    错误码。

  - `message` : string · required <br>
    错误说明。

  - `details` : object · optional <br>
    结构化错误详情。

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
