# margatroid_message

纯数据 crate，仅依赖 `serde` 和 `serde_json`。`AgentMessage` 对应协议中的 `system`、`user`、`assistant`、`tool_call`。`ToolCall` 结构体是助手发出的调用请求，`AgentMessage::ToolCall` 是工具返回的结果。媒体列表只用 `data`，不接受 `images`。`tag` 和 `extension` 可省略，出现时必须是对象。

`MessageSequence<T>` 用同一套操作处理有序内存引用或存储层的不可序列化分页引用。构造、切片、拼接和索引不要求条目可序列化，也不访问正文。

默认的 `MessageSequence<Arc<AgentMessage>>` 只在物化后序列化为 JSON 数组。分页引用由宿主 `PageSource` 批读；单条属性在阻塞线程调用 `materialize()`；整组检查使用 `try_any`，Lua 数组导出使用 `export_json`，二者按批读取，超过 64 MiB、源关闭或返回数量不一致会失败。返回值不回填原序列，不接受 `sequence`。克隆共享整个序列，拼接、索引和切片共享原消息，不重排或生成 `sequence`。索引从 0 开始，`index(-1)` 取末条，越界返回 `None`；`slice(Some(-2), None)` 取最后至多两条，右端不包含在结果内。

已物化序列的三个 `has_*` 方法检查序列中是否存在非空的助手调用列表、推理文本或媒体列表。工具结果本身不算调用请求。单条助手属性由 Lua 绑定方匹配 `items()` 和 `AgentMessage::Assistant`，本 crate 不依赖 Lua 或协议实现。

`try_map_loaded` 可把每批最多 16 个分页引用直接投影成目标类型，无须先保留整个输入的消息树。投影前按原始消息检查预算。

工作区测试：`cargo test -p margatroid_message`。`tests/message.rs` 覆盖四变体数组往返、缺省值、非法输入、内容检查、索引切片边界与引用共享。
