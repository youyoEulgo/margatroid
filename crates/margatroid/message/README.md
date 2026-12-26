# margatroid_message

纯数据 crate，仅依赖 `serde` 和 `serde_json`。`AgentMessage` 对应协议中的 `system`、`user`、`assistant`、`tool_call`。`ToolCall` 结构体表示助手的调用请求，`AgentMessage::ToolCall` 表示工具结果。媒体列表只用 `data`。消息含 `images` 或 `sequence` 时解码报错。`tag` 和 `extension` 可省略，出现时须为对象。

`MessageSequence<T>` 统一处理有序内存引用和分页引用。构造、切片、拼接和索引只操作引用，条目的序列化能力可选。克隆共享整个序列，拼接、索引和切片按原顺序共享消息，条目按位置定位。

索引从 0 开始，`index(-1)` 取末条，越界返回 `None`。切片采用左闭右开区间，`slice(Some(-2), None)` 取最后至多两条。

默认的 `MessageSequence<Arc<AgentMessage>>` 仅在物化后可序列化为 JSON 数组。宿主 `PageSource` 批读分页引用，原序列保持原状。读取单条属性时在阻塞线程调用 `materialize()`。整组检查用 `try_any`，导出 Lua 数组用 `export_json`。两者按批读取，超过 64 MiB、源关闭或返回条数与请求条数有差异时失败。

已物化序列的三个 `has_*` 方法分别检查助手调用列表、推理文本或媒体列表中是否有内容。调用请求仅指助手发出的调用。Lua 绑定方通过 `items()` 和 `AgentMessage::Assistant` 匹配单条助手属性，Lua 和协议实现由外部提供。

`try_map_loaded` 每批读取最多 16 个分页引用，按原始消息检查预算后直接投影成目标类型，每批处理后释放该批临时数据。

`AgentMessage::validate_for_page()` 仅校验分页写入的单条消息，临时序列沿用原解码规则。Assistant 须有正文（去掉首尾空白后长度大于零）或有效工具调用。仅含 reasoning、usage 或 extension 时校验失败。`tool_calls` 结束原因要求至少一个调用。

每条 Assistant 消息最多 256 个调用。调用 ID 在本条内唯一，最长 256 字节；工具名最长 64 字节。请求和结果的调用 ID 与工具名去掉首尾空白后长度均须大于零。参数须编码 JSON 对象。会话组织及推理入口检查跨消息的调用配对。

工作区测试：`cargo test -p margatroid_message`。`tests/message.rs` 覆盖四变体数组往返、缺省值、输入错误、内容检查、索引切片边界与引用共享。

四类消息的可选顶层字段 `created_at_ms` 表示**当前只读消息页的写入时间**（Unix 毫秒）。宿主为新页统一赋值，同批可用相同时间。编辑写入新页，以新时间覆盖传入值。移动或复用引用、快照及恢复时保留原时间。

时间仅取自页的时间列，独立于 `tag`。旧页该列为 NULL 时省略此字段。向推理厂商发送请求时也省略此字段。
