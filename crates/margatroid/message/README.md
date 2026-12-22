# margatroid_message

纯数据 crate，仅依赖 `serde` 和 `serde_json`。`AgentMessage` 对应协议中的 `system`、`user`、`assistant`、`tool_call`。`ToolCall` 结构体是助手发出的调用请求，`AgentMessage::ToolCall` 是工具返回的结果。媒体列表只用 `data`，不接受 `images`。`tag` 和 `extension` 可省略，出现时必须是对象。

`Message` 直接序列化为 JSON 数组。克隆共享整个序列，拼接、索引和切片共享原消息，不重排或生成 `sequence`。索引从 0 开始，`index(-1)` 取末条，越界返回 `None`；`slice(Some(-2), None)` 取最后至多两条，右端不包含在结果内。

三个 `has_*` 方法检查序列中是否存在非空的助手调用列表、推理文本或媒体列表。工具结果本身不算调用请求。单条助手属性由 Lua 绑定方匹配 `items()` 和 `AgentMessage::Assistant`，本 crate 不依赖 Lua 或协议实现。

工作区测试：`cargo test -p margatroid_message`。`tests/message.rs` 覆盖四变体数组往返、缺省值、非法输入、内容检查、索引切片边界与引用共享。
