# mcl_core

[接口参考](../README.md) · [设计](../DESIGN.md)

- [Expression](src/expression.rs) 只持有不可变读取计划。`parse` 限制输入为 16 KiB；构造与组合时检查深度 64、节点数 1,024 和引用文本合计 16 KiB 的上限，共享子树按使用次数计入。
- `references()` 按类型和名称去重。`eval_with` 每个来源只读一次，输入合计不超过 65,536 条；`eval` 直接使用输入映射。读取、拼接、索引和切片单次计费不超过 65,536 条，累计不超过该值的 16 倍。`eval_ranges` 先对去重来源计数，再把切片和索引换算成原始来源区间，合并重叠和相邻读取。传入的长度和范围读取必须来自同一快照。三种入口只要求 `T: Clone`，不物化或序列化 `MessageSequence<T>`。
- [Effect](src/effect.rs) 校验步骤名称及选项，`then` 组合最多 256 步。`run` 将每步返回的序列交给下一步，失败报告阶段和从 1 开始的步骤号，不撤销前面的效果。计划本身不持有消息或执行状态。
- [MessageGateway](src/gateway.rs) 的 `call` 投递表达式或单步效果，返回消息；`host` 投递 `HostAction`，返回消息或 JSON 值。`call_with_id` 和 `host_with_id` 沿用调用者的关联 ID。两种投递都用取消子令牌和独立 oneshot，未安装宿主回调时 `host` 返回 `Unavailable`。
- [MclSource](src/types.rs) 区分外部身份和实体执行实例。来源真实性、目标、队列和领域交接由 [mcl_plugin](../plugin/README.md) 核验。

运行 `cargo test --locked -p mcl_core` 检查表达式边界、来源去重和效果链短路。
