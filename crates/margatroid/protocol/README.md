# margatroid_protocol

`margatroid_protocol` 定义 Margatroid 的 JSON 消息格式，提供请求解析、服务端编码和字段校验。开发者可以用它编写客户端、实现网络入口，或为消息构造契约测试。

## 读懂一次交互

客户端请求使用三个字段：`type` 指定操作，`id` 关联回复，`message` 保存该操作的参数。

```json
{
  "type": "agent.turn.req",
  "id": "turn-1",
  "message": { "address": "/demo/assistant" }
}
```

服务端通过对应的响应类型交付查询结果，通过 `*.sync` 消息交付状态变化。响应携带请求ID；同步消息按地址、记录序号或生成ID关联来源。

先发送 `connection.register`，以webui标签和可选名称建立连接身份；成功client返回name和client_type。连接记录由Clients Resource管理。查询Workspace和Agent后，使用绝对节点地址提交操作。[DTO层](../dto/README.md)负责查找目标并调用领域入口。

`workspace.res` 和 `workspace.sync` 中的每条 Agent 登记都含 `database: {version, current_version, status}`。仅 `compatible` 可启动。对已停止且状态为 `upgrade_required` 的普通 Agent，经用户确认后可发送 `agent.database.upgrade`，`message` 为 `{workspace, agent_id, from_version, to_version}`。`agent.database.upgrade.result` 返回 `id`、`success` 和失败时的 `error`，不携带 `data`。升级不会自动启动。

以下操作各有具名入口，`message` 中的 `address` 为必填字段。表中只列其余字段，`?` 表示可省略。

响应 `type` 在请求名后追加 `.result`，`id` 沿用原值。成功时返回 `success: true`，`data` 直接承载裸结果，省略 `kind/value` 包装。失败时返回 `success: false` 和 `error`，省略 `data`。

| 请求 type | 其他字段 | 成功 data |
| --- | --- | --- |
| `agent.message.send` | `messages` | `true` |
| `agent.evaluate` | `expression` 字符串 | 标准消息数组 |
| `agent.config.get` | — | 完整配置对象 |
| `agent.config.set` | `path`、`value` | `true` |
| `agent.config.delete` | `path` | `true` |
| `agent.config.read` | — | `{content: string, revision: string}` |
| `agent.config.update` | `content`、`revision` 字符串 | `true` |
| `agent.wrapper.set` | `alias` 必填，取显式 `null` 或`trim` 后长度大于 0 的字符串 | `true` |
| `agent.model.set` | `parameters` 对象 | `true` |
| `agent.block.create` | `block` | `true` |
| `agent.block.set`、`agent.block.append` | `block`、`messages` | `true` |
| `agent.block.read` | `block` | `{messages: 标准消息数组, revision: string}` |
| `agent.block.edit` | `block`、`index`（u64）、`revision`、`messages` | `true` |
| `agent.block.snapshot` | `name?` 字符串 | `true` |
| `agent.block.snapshots` | — | 含 `timeline` 和 `snapshots` 的对象 |
| `agent.block.restore` | `id`（快照编号，独立于信封请求 ID） | `true` |
| `agent.turn.start` | — | 回合字符串 |
| `agent.turn.finish` | `turn` | `true` |
| `agent.driver.send` | `value`（任意 JSON，包括 `null`） | `true` |
| `agent.tool.import` | `alias`、`locator`（`tool:scope/name:tag`） | `true` |
| `agent.tool.call` | `messages`、`turn?` | 工具结果消息数组 |

`agent.config.read` 返回有效配置生成的 TOML（读取不限长度）及其 SHA-256（`revision` 为 64 位小写十六进制）。`agent.config.update` 提交读取时的 `revision` 和编辑后的全文；版本冲突时重新读取。更新允许空 TOML，上限为 1 MiB（按 UTF-8 字节计）。只保存字段值变化，不保留注释和格式。删去字段与 `agent.config.delete` 一样会屏蔽默认值；Lua `exc.config:reset(path)` 移除覆盖或屏蔽，恢复继承。

`agent.wrapper.set` 只切换运行时已导入的 wrapper，`null` 清除选择。Agent 配置覆盖保持原样。

快照、列表及回档都以该 Agent 的全部 Block 为单位。`agent.block.read` 返回完整数组及同一版本的 `revision`（64 位小写十六进制字符串）。

`agent.block.edit` 使用读取时的 `revision` 和数组的零基 `index`。`messages` 最多一条：`messages: []` 删除该行，单条消息替换该行。版本过期返回 `error.code: "BlockConflict"`，此时重新读取并确认目标行。

请求、响应与同步中的标准消息（system、user、assistant、tool_call）均须省略 `sequence`。提供该字段即校验失败，包括值为 null 的情况。用户输入至少包含一条消息，整批只含 user，交给 Driver 处理。`agent.driver.send` 原样交付一个 JSON 值。

显式工具调用只接受单条 assistant，按其 `tool_calls` 执行。省略 `turn` 表示自由调用。推理、Block 写入和回合启动各自由调用方发起。例如：

```json
{"type":"agent.tool.call","id":"run-1","message":{"address":"/demo/assistant","messages":[{"type":"assistant","tool_calls":[{"id":"call-1","tool_name":"lookup","arguments":"{}"}]}]}}
```

```json
{"type":"agent.tool.call.result","id":"run-1","success":true,"data":[{"type":"tool_call","tool_call_id":"call-1","tool_name":"lookup","content":"done","data":[],"failed":false}]}
```

## 在Rust中解析请求

```rust
use margatroid_protocol::parse_client_message;

fn main() -> Result<(), margatroid_protocol::ProtocolError> {
    let request = parse_client_message(
        r#"{"type":"workspace.req","id":"list-1","message":{}}"#,
    )?;
    assert_eq!(request.id(), "list-1");
    Ok(())
}
```

`parse_client_message` 返回 `ClientMessage`，先完成JSON结构和对应参数校验。服务端构造 `ServerMessage` 后，通过 `encode_server_message` 取得经过校验的JSON字符串。两种枚举都支持Serde，网络入口使用上述函数统一执行校验。

`MessageResultEncoder` 为求值和工具调用逐条校验消息，写入单一回复缓冲区。`finish` 补齐信封并一次性交付。

Agent 操作成功结果、成功的 UI 响应及 `error` 为 `null` 的 UI 同步按原 JSON 键序直接序列化。消息结果逐条校验，`tag` 和 `extension` 的类型为对象，内部值原样保留。UI 文件分块校验标准 base64，仅末尾允许填充。直接构造的 `ServerMessage` 同样执行校验。

## 核心类型

| 类型 | 用途 |
| --- | --- |
| `ClientMessage` | 连接注册、配置、资源、Workspace、Agent查询与操作 |
| `ServerMessage` | 请求响应与主动同步 |
| `AgentMessageDto` | system、user、assistant、tool_call 四种消息 |
| `WorkspaceInfoDto` | Workspace状态及持久Agent登记 |
| `AgentTaskDto` | 活跃任务与保留输出窗口 |
| `AgentTokenUsageDto` | Agent累计输入、输出、缓存命中、报告缓存统计的输入token数及推理次数 |
| `AgentUiBundleDto` | 带revision和文件内容的Driver UI资源集合 |
| `ProtocolError` / `ProtocolErrorDto` | Rust错误与网络错误载荷 |

工具投影 `AgentToolDto` 包含alias、description、input_schema、script_path及任务归属字段；script_path为实际Lua脚本的绝对路径。完整变体和字段集中在 [types.rs](src/types.rs)。节点地址使用 `/demo/assistant` 这类绝对路径，文件资源地址使用 `tool:margatroid/task-list:dev` 这类完整标识。`resource.req` 的类型为 driver、tool、message 或 wrapper。

每类 AgentMessage 都可提供 `extension` 对象来保留扩展语义。该字段为可选的 JSON 对象。`extension` 独立于 Driver 展示标签 `tag`。厂商回放逻辑归对应适配层。

累计节点和深度预算只适用于客户端参数（包括扩展）。服务端完整保存和传递内部组合的上下文及分页记录。

assistant 的 stop_reason 仅表达 completed、tool_calls、length 和 content_filter 四种标准结束原因。Driver 将压缩、重试等过程状态保存在 tag 对象中，协议原样保留内部字段。

## 流式生成与记录同步

`agent.usage.req` 通过 `message.address` 查询累计用量。成功的 `agent.usage.res` 和 `agent.usage.sync` 都携带 `address`、`revision` 和完整的 `usage`。同步省略请求 ID。空快照的 `revision` 和五项计数均为 0；其余快照的 `revision` 是独立的累计用量版本。失败响应保留 `address` 并提供 `error`，须省略 `revision` 和 `usage`，显式 null 也会导致校验失败。

`agent.message.chunk.sync` 携带同一 `generation` 的累计正文和 reasoning。接收方按递增的 `sequence` 用累计快照覆盖该生成的显示内容。`agent.message.full.sync` 只交付成功生成的完整 assistant 消息，`generation` 使用有效的生成 ID，帧中省略持久序号和错误。推理失败通过独立日志或通知报告。

`turn` 表示显式回合关联。四种消息都可带 Driver 自定义的 `tag` 对象。生成分片和完整帧的顶层 `tag` 必填可空；有标签时，完整帧中的 `message.tag` 与其一致。

`agent.res` 和 `agent.sync` 的每个 Agent 都有 `sync_payload`，缺省值为 `null`。`agent.driver.notify {address,value}` 原样交付 JSON。`agent.block.sync {address,revision}` 仅通知记忆变更，`revision` 是 u64 变更号，单个 Block 编辑使用独立的字符串版本。两者均省略请求 ID，只交付一次。读取内容使用 `agent.block.read` 或 `agent.evaluate`。

`agent.log.req` 和 `agent.log.res` 按排他序号边界分页，结果升序返回。`agent.log.sync` 只发送新增日志。日志详情按服务端完整记录处理。`cargo test -p margatroid_protocol` 运行协议回归。

四类消息均可带顶层`created_at_ms`，表示**当前消息页的写入时间**（Unix 毫秒）。消息页写入后内容固定。宿主为新页统一赋值，同批可用相同时间。编辑生成新页，由宿主重新赋值。移动或复用引用、快照和恢复都保留原时间。

时间只取自消息页，独立于 `tag`。旧页时间为 NULL 时省略该字段。向推理厂商发送消息时也省略该字段。

## 查阅接口

- [解析、编码与UI资源校验](src/lib.rs)
- [消息和DTO定义](src/types.rs)
- [协议错误](src/error.rs)
- [请求与响应示例](tests/protocol.rs)
- [执行标签示例](tests/tags.rs)
- [实现设计](DESIGN.md)
