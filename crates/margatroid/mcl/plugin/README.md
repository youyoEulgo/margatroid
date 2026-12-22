# mcl_plugin

[设计](../DESIGN.md) · [宿主接口](../README.md) · [集成示例](../../compose/tests/mcl_commands.rs)

## 装配

先安装 RuntimePlugin、AsyncRuntimePlugin，配置 ResourceRoots 与所需领域，再装 MclPlugin 和使用其 MessageGateway 的 DtoPlugin。Compose 负责实际装配。MclPlugin 默认 UPDATE，可改 POST_UPDATE；PRE_UPDATE 留给中止控制。

## 执行

[入口](src/gateway.rs) 在受理与出队时校验执行实例、Workspace、目标和取消状态。按目标 FIFO 取出请求，求值和一般宿主操作占串行位；效果及结束回合不阻塞后续操作。只有新输入、串行位释放且有等待者、或确实完成推理等待才触发相应处理。

- [求值](src/evaluate.rs) 在阻塞线程读取本次去重来源。每次最多 65536 条、序列化预算 64 MiB；同一表达式可再次读取新内容。
- [效果](src/handler.rs) 提交推理或工具批次；工具结果按调用顺序返回，基础设施失败仍等齐已提交的回复。
- [控制](src/control.rs) 交接模型、包装器、导入与回合操作。[数据](src/data.rs) 调用目标 Agent 的存储入口，不直接改同步视图。

取消向下游传递，不以丢弃工作代替完成。审计只写动作名、身份、请求 ID、结果计数或错误类别，不复制输入消息、配置和媒体。审计无法确认时返回 CommitUnknown。运行 `cargo test --locked -p mcl_plugin` 以及 `cargo test --locked -p compose --test mcl_commands` 检查实际行为。
