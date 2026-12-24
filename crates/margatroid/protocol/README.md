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

以下操作的 `message` 都必须包含 `address`。表中只列其余字段，`?` 表示可省略。响应 `type` 为请求名追加 `.result`，携带原 `id`；成功时 `success: true` 和裸 `data`，失败时 `success: false` 和 `error`，不带 `data`。不再提供通用命令入口或 `kind/value` 结果包装。

| 请求 type | 其他字段 | 成功 data |
| --- | --- | --- |
| `agent.message.send` | `messages` | `true` |
| `agent.evaluate` | `expression` 字符串 | 标准消息数组 |
| `agent.config.get` | 无 | 完整配置对象 |
| `agent.config.set` | `path`、`value` | `true` |
| `agent.config.delete` | `path` | `true` |
| `agent.config.read` | 无 | `{content: string, revision: string}` |
| `agent.config.update` | `content`、`revision` 字符串 | `true` |
| `agent.wrapper.set` | `alias` 必填，非空白字符串或显式 `null` | `true` |
| `agent.model.set` | `parameters` 对象 | `true` |
| `agent.block.create` | `block` | `true` |
| `agent.block.set`、`agent.block.append` | `block`、`messages` | `true` |
| `agent.block.read` | `block` | `{messages: 标准消息数组, revision: string}` |
| `agent.block.edit` | `block`、`index`（u64）、`revision`、`messages` | `true` |
| `agent.block.snapshot` | `name?` 字符串 | `true` |
| `agent.block.snapshots` | 无 | 含 `timeline` 和 `snapshots` 的对象 |
| `agent.block.restore` | `id`（快照编号，非信封请求 ID） | `true` |
| `agent.turn.start` | 无 | 回合字符串 |
| `agent.turn.finish` | `turn` | `true` |
| `agent.driver.send` | `value`（任意 JSON，包括 `null`） | `true` |
| `agent.tool.import` | `alias`、`locator`（`tool:scope/name:tag`） | `true` |
| `agent.tool.call` | `messages`、`turn?` | 工具结果消息数组 |

`agent.config.read` 返回 TOML 原文及其 SHA-256（`revision` 为 64 位小写十六进制），不限制读取长度。`agent.config.update` 提交读取时的 `revision` 和替换全文；版本冲突时重新读取。允许空 TOML，更新上限为 1 MiB（按 UTF-8 字节计）。协议不解释配置字段。`agent.wrapper.set` 只切换运行时已导入的 wrapper，`null` 清除选择，不写配置。

快照、列表及回档针对该 Agent 的全部 Block，不指定单个 Block。`agent.block.read` 返回完整数组及同一版本的 `revision`（64 位小写十六进制字符串）。`agent.block.edit` 使用读取时的 `revision` 和数组的零基 `index`；`messages: []` 删除该行，单条消息替换该行，不接受多条。版本过期返回 `error.code: "BlockConflict"`，需重新读取并确认目标行。

请求、响应与同步中的标准消息（system、user、assistant、tool_call）均不得携带 `sequence`，即使值为 null。发送用户输入只接受非空 user 序列，整批交给 Driver。`agent.driver.send` 则交付一个不透明 JSON 值。显式工具调用只接受单条 assistant，按其 `tool_calls` 执行，省略 `turn` 表示不关联回合，不会自动推理、写入 Block 或开始回合。例如：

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

`MessageResultEncoder` 为求值和工具调用逐条校验消息、写入单一回复缓冲区；`finish` 补齐并交付完整信封，不新增分片协议。

成功的 Agent 操作结果与无错误的 UI 响应、同步按原 JSON 键序直接序列化。消息结果逐条校验，`tag` 和 `extension` 必须是对象，内部值保持不透明。UI 文件采用分块校验，仍要求标准 base64，只有末尾允许填充。直接构造 `ServerMessage` 不会绕过校验。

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

每类AgentMessage可提供extension对象，用于保留消息扩展语义；省略表示缺省，字段存在时要求JSON对象。客户端提交的参数（包括扩展）受结构预算约束；服务端保存与传递完整记录，不对内部组合的上下文或分页记录套用客户端参数的累计节点/深度预算。extension与Driver展示标签tag独立，具体厂商回放属于对应适配层的后续实现。

assistant的stop_reason仅表达completed、tool_calls、length和content_filter四种标准结束原因。Driver定义的压缩、重试等过程状态保存在tag对象，tag内部字段保持不透明。

## 流式生成与记录同步

`agent.usage.req` 通过 `message.address` 查询累计用量。成功的 `agent.usage.res` 和无请求ID的 `agent.usage.sync` 都携带 `address`、`revision` 和完整的 `usage`。空快照的 `revision` 和五项计数均为0；否则 `revision` 是独立的累计用量版本。失败响应保留 `address` 并提供 `error`，省略 `revision` 和 `usage`，不能传null。

`agent.message.chunk.sync` 携带同一 `generation` 的累计正文和reasoning。接收方按递增的 `sequence` 用累计快照覆盖该生成的显示内容，不拼接分片。`agent.message.full.sync` 只交付成功生成的完整 assistant 消息，`generation` 必须是非空标识，不携带持久序号或错误。推理失败通过独立日志或通知报告。

`turn` 表示显式回合关联。四种消息都可带 Driver 自定义的 `tag` 对象。生成分片和完整帧的顶层 `tag` 必填可空；有标签时，完整帧中的 `message.tag` 与其一致。

`agent.res` 和 `agent.sync` 的每个 Agent 都有 `driver_state`，未设置时为 `null`。`agent.driver.notify {address,value}` 一次性交付不透明 JSON；`agent.block.sync {address,revision}` 仅通知记忆变更，`revision` 为 u64，不是编辑单个 Block 的字符串版本。两者不带请求 ID，不重放；读取内容使用 `agent.block.read` 或 `agent.evaluate`。

操作审计及日志分页使用排他序号边界，结果按序号升序交付。`agent.mcl.req`、`agent.mcl.res` 和 `agent.mcl.sync` 暂沿原记录名称，表示操作审计查询、分页响应与增量通知，不能提交执行指令。

完整内部压缩上下文可能超过客户端参数的100000节点预算；记录同步和查询仍须完整返回，不能因此阻塞后续审计或日志。`tests/envelope.rs`覆盖单条大型审计、50条累计超预算的审计页及客户端入站预算仍有效；`cargo test -p margatroid_protocol`运行协议回归。

## 查阅接口

- [解析、编码与UI资源校验](src/lib.rs)
- [消息和DTO定义](src/types.rs)
- [协议错误](src/error.rs)
- [请求与响应示例](tests/protocol.rs)
- [执行标签示例](tests/tags.rs)
- [实现设计](DESIGN.md)

四类消息均可带顶层 `created_at_ms`。它表示**当前不可变消息页的写入时间**（Unix 毫秒）。新建页时由宿主统一赋值，同批允许相同时间；编辑产生新页，传入的旧时间不会沿用。只移动或复用引用、快照及恢复不改变时间。旧页的 NULL 不输出字段，不从 `tag` 或审计回填，也不发给推理厂商。
