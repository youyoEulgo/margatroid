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

通常先发送 `connection.register`，以webui标签和可选名称建立连接身份；成功client返回name和client_type。连接记录由Clients Resource管理，Workspace与Agent承担节点寻址。随后查询Workspace和Agent，再发送MCL或生命周期操作。执行与实体查找由 [DTO层](../dto/README.md)完成。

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

## 核心类型

| 类型 | 用途 |
| --- | --- |
| `ClientMessage` | 连接注册、配置、资源、Workspace、Agent和MCL请求 |
| `ServerMessage` | 请求响应与主动同步 |
| `AgentMessageDto` | system、user、assistant、tool_call、inject、error和tag消息 |
| `WorkspaceInfoDto` | Workspace状态及持久Agent登记 |
| `AgentTaskDto` | 活跃任务与保留输出窗口 |
| `AgentTokenUsageDto` | Agent累计输入、输出、缓存命中、报告缓存统计的输入token数及推理次数 |
| `AgentUiBundleDto` | 带revision和文件内容的Driver UI资源集合 |
| `ProtocolError` / `ProtocolErrorDto` | Rust错误与网络错误载荷 |

工具投影 `AgentToolDto` 包含alias、description、input_schema、script_path及任务归属字段；script_path为实际Lua脚本的绝对路径。完整变体和字段集中在 [types.rs](src/types.rs)。节点地址使用 `/demo/assistant` 这类绝对路径，文件资源地址使用 `tool:margatroid/task-list:dev` 这类完整标识。

每类AgentMessage可提供extension对象，用于保留消息扩展语义；省略表示缺省，字段存在时要求JSON对象。客户端提交的参数（包括扩展）受结构预算约束；服务端保存与传递完整记录，不对内部组合的上下文或分页记录套用客户端参数的累计节点/深度预算。extension与Driver展示标签tag独立，具体厂商回放属于对应适配层的后续实现。

assistant的stop_reason仅表达completed、tool_calls、length和content_filter四种标准结束原因。Driver定义的压缩、重试等过程状态保存在tag对象，tag内部字段保持不透明。MCL推理结果包装层的stop_reason="error"专用于错误结果交付。

## 流式生成与历史记录

`agent.usage.req` 通过 `message.address` 查询累计用量。成功的 `agent.usage.res` 和无请求ID的 `agent.usage.sync` 都携带 `address`、`revision` 和完整的 `usage`。空快照的 `revision` 和五项计数均为0；否则 `revision` 使用不超过 `i64::MAX` 的真实正序号。失败响应保留 `address` 并提供 `error`，省略 `revision` 和 `usage`，不能传null。

`agent.message.chunk.sync` 携带同一 `generation` 的累计正文和reasoning。接收方按 `sequence` 更新该生成的显示内容。`agent.message.full.sync` 交付终态，用完整消息校正生成内容。

`turn` 表示显式回合关联，`tag` 为Driver自定义对象；各类AgentMessage可携带它，纯tag类型要求该对象。inject复用四种基础消息并保持标签。推理、压缩与重试通过资源定义的token及标签内容关联，同一generation沿用同一tag。

持久消息使用实际 `history_sequence`，并与消息的 `sequence` 对应。生成full的history_sequence为null；持久消息full的generation与顶层执行tag为null，消息自身tag保留历史内容。历史、MCL及日志分页使用排他序号边界，结果按序号升序交付。

完整内部压缩上下文可能超过客户端参数的100000节点预算；记录同步和查询仍须完整返回，不能因此阻塞后续用户消息或工具完成记录。`tests/envelope.rs`覆盖单条大型审计、50条累计超预算的审计页及客户端入站预算仍有效；`cargo test -p margatroid_protocol`运行协议回归。

## 查阅接口

- [解析、编码与UI资源校验](src/lib.rs)
- [消息和DTO定义](src/types.rs)
- [协议错误](src/error.rs)
- [请求与响应示例](tests/protocol.rs)
- [执行标签示例](tests/tags.rs)
- [实现设计](DESIGN.md)
