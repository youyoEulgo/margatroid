# mcl_plugin

[设计](../DESIGN.md) · [宿主接口](../README.md) · [集成示例](../../compose/tests/mcl_commands.rs)

## 装配

先安装 RuntimePlugin、AsyncRuntimePlugin，配置 ResourceRoots 与所需领域，再装 MclPlugin 和使用其 MessageGateway 的 DtoPlugin。Compose 负责实际装配。MclPlugin 默认 UPDATE，可改 POST_UPDATE；PRE_UPDATE 留给中止控制。

## 执行

[入口](src/gateway.rs) 在受理与出队时校验执行实例、Workspace、目标和取消状态。按目标 FIFO 取出请求，求值和一般宿主操作占串行位；效果及结束回合不阻塞后续操作。只有新输入、串行位释放且有等待者、或确实完成推理等待才触发相应处理。

- [求值](src/evaluate.rs)：`evaluate_storage` 先在锁外解析消息资源，再在一次 `with_pages` 内获取 Block 长度并只查求值所需的页指针。`(history + compact + recent)[-100:-50]` 在 recent 足够长时仅从该表倒序跳过 50 条、取 50 条并恢复正序。去重输入总计最多 65,536 条；只有已物化来源计入求值阶段的 64 MiB JSON 预算。
- [延迟读取](src/data.rs)：`Batch` 持有存储句柄和固定的页引用，`load` 只读取指定偏移。`MessageSequence.materialize()` 对一次调用中的所有批次及内联项累计限制 64 MiB，存储关闭后读取页会失败。写 Block 时直接复用同库引用，内联项按 `Arc` 身份去重保存，拒绝外库引用。
- [效果](src/handler.rs)：取得事件发送器、输入准备能力和推理配置快照；阻塞线程按最多 16 条连续页读取，推理逐条移入领域表示并释放中间对象，不同时保存两套完整序列。工具调用只物化单条助手消息。工具批次即使出错也等齐回复。`AliasMissing`、`InvalidArguments`、`InvalidDefinition`、`ExecutionFailed`、`OutputTooLarge`、`Timeout`、`MissingReturn`、`AlreadyReturned` 及明确标记的目标 `TaskMissing` 转为按调用顺序关联的失败消息。未标记的 `TaskMissing`、`InvalidRequest`、`AgentMissing`、`DuplicateTask`、`ReadFailed`、`Closed`、`SubmitFailed`、`WrapperUnavailable`、`RunnerStartFailed`、`RunnerProtocolFailed`、`Cancelled`、`TaskPanicked`、`CleanupFailed`、`InputClosed`、`InputFull`、`LogFailed` 仍使整个效果失败，不交付部分消息；丢失回复按 `CleanupFailed` 处理，清理失败优先。每步成功后 `save_effect` 对带用量的单条 Assistant 在同一事务提交用量和结果页，返回延迟序列；不落页的临时回执单独计量。
- [控制](src/control.rs)：`Send` 和 `DriverSend` 通过 Running 目标的创建任务句柄投递批次；发布状态或通知还要核对来源是否为创建者。模型、包装器、导入和回合交给相应领域。数据操作成功且 `changed` 为真时调用已绑定的内存更新通知；快照及恢复覆盖 Agent 的全部 Block。

分派前先提交监督任务。调用者或来源取消时，监督任务取消操作令牌并继续等待工作结束。工作结束后直接交付原结果并释放许可。效果已完成但保存失败时返回 `CommitUnknown`，不能据此重试整个效果链。

运行 `cargo test --locked -p mcl_plugin` 以及 `cargo test --locked -p compose --test mcl_commands` 检查插件与集成行为。

取消且没有调用时，MCL 不把推理域冻结输出的 `completed` 当作自然完成：有非空白正文的部分回复保留正文与思考，省略 `stop_reason`；只有思考或没有输出时，回执只在内存中交付，不分配页。失效回合的空完成回执同样不建页。其他非法页返回 `InvalidMessage`，不把明确拒绝误报成 `CommitUnknown`；真正保存失败仍不重放。用量继续按真实推理回执独立累计。
