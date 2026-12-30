# execution_core

[接口参考](../README.md) · [设计](../DESIGN.md)

- [Expression](src/expression.rs) 只持有构造后固定的读取计划。`parse` 限制输入为 16 KiB；构造与组合时检查深度 64、节点数 1,024 和引用文本合计 16 KiB 的上限，共享子树按使用次数计入。
- `references()` 按类型和名称去重。`eval_with` 每个来源只读一次，输入合计最多 65,536 条；`eval` 直接使用输入映射。读取、拼接、索引和切片单次计费上限为 65,536 条，累计上限为该值的 16 倍。
- `eval_ranges` 先对去重来源计数，再把切片和索引换算成原始来源区间，合并重叠和相邻读取。长度和区间取自同一快照。三种入口只要求 `T: Clone`，直接操作 `MessageSequence<T>` 的序列结构。
- [Invocation](src/invocation.rs) 校验 `inference` 和 `toolcall` 的回合及选项。一次调用对应一条命令，分支、重试和组合交给 Lua。
- [MessageInput 与 BlockOperation](src/block.rs) 描述消息输入及可纳入工作索引事务的操作。
- [ExecutionGateway](src/gateway.rs) 的 `call` 投递表达式或单步效果，返回消息；`host` 投递 `HostAction`，返回消息或 JSON 值。`call_with_id` 和 `host_with_id` 沿用调用者的关联 ID。两种投递都用取消子令牌和独立 oneshot，宿主回调缺失时 `host` 返回 `Unavailable`。
- [ExecutionSource](src/types.rs) 区分外部身份和实体执行实例。来源真实性、目标、队列和领域交接由 [execution_plugin](../plugin/README.md) 核验。

运行 `cargo test --locked -p execution_core` 检查表达式边界、来源去重和调用选项校验。
