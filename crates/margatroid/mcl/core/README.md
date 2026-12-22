# mcl_core

[接口参考](../README.md) · [设计](../DESIGN.md)

- [Expression](src/expression.rs) 只持有不可变读取计划。parse 与程序化组合共用深度、节点数和大小限制。references 返回去重来源；eval 从本次输入映射计算 Message，不接触文件或 World。
- [Effect](src/effect.rs) 校验选项，then 组合最多 256 步。run 等待调用者提供的每一步，失败报告阶段和从 1 开始的步骤号，不撤销前面的效果。
- [MessageGateway](src/gateway.rs) 的 call 返回消息，host 返回宿主值或消息；带 _with_id 的方法沿用调用者的关联 ID。两种投递都用取消子令牌和独立 oneshot，未注入宿主回调时 host 明确失败。
- [MclSource](src/types.rs) 区分外部身份和实体执行实例。来源真实性、目标、队列和领域交接由 [mcl_plugin](../plugin/README.md) 核验。

运行 `cargo test --locked -p mcl_core` 检查表达式边界、组合短路和旧命令拒绝。
