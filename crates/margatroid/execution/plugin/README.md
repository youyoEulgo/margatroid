# execution_plugin

[设计](../DESIGN.md) · [宿主接口](../README.md) · [集成示例](../../compose/tests/execution_commands.rs)

## 装配

Compose 在 World 中配置运行时句柄、ResourceRoots 与所需领域，插入 `execution_plugin::execution_gateway(&world)` 供 DTO 等调用方使用。在 `Update` 或 `PostUpdate` 中依次注册 `execution_system`、`finish_system`，确保 `PreUpdate` 的中止控制先执行。

## 执行

[入口](src/gateway.rs) 在受理与出队时校验执行实例、Workspace、目标和取消状态。按目标 FIFO 取出请求，求值和一般宿主操作占串行位；Invoke 在串行位中固定输入并提交领域请求，交接后和结束回合一样可与后续操作并发。触发条件为新输入、串行位释放且有等待者，或推理等待结束。

- [求值](src/evaluate.rs)：`evaluate_storage` 先在锁外解析消息资源，再在一次 `with_pages` 内获取 Block 长度并只查求值所需的页指针。`(history + compact + recent)[len-100:len-50]` 在 recent 足够长时仅从该表倒序跳过 50 条、取 50 条并恢复正序。去重输入总计最多 65,536 条；只有已物化来源计入求值阶段的 64 MiB JSON 预算。
- [延迟读取](src/data.rs)：`Batch` 持有存储句柄和固定的页引用，`load` 只读取指定偏移。`MessageSequence.materialize()` 对一次调用中的所有批次及内联项累计限制 64 MiB，存储关闭后读取页会失败。写 Block 时直接复用同库引用，内联项按 `Arc` 身份去重保存，外库引用触发错误。
- [调用](src/handler.rs)：取得事件发送器、输入准备能力和推理配置快照；阻塞线程按最多 16 条连续页读取，推理逐条移入领域表示并释放中间对象，只保留一套完整序列。工具调用只物化单条助手消息。宿主等齐每批工具调用的回复。
  - `AliasMissing`、`InvalidArguments`、`InvalidDefinition`、`ExecutionFailed`、`OutputTooLarge`、`Timeout`、`MissingReturn`、`AlreadyReturned` 及明确标记的目标 `TaskMissing` 转为按调用顺序关联的失败消息。
  - 其余 `TaskMissing`、`InvalidRequest`、`AgentMissing`、`DuplicateTask`、`ReadFailed`、`Closed`、`SubmitFailed`、`WrapperUnavailable`、`RunnerStartFailed`、`RunnerProtocolFailed`、`Cancelled`、`TaskPanicked`、`CleanupFailed`、`InputClosed`、`InputFull`、`LogFailed` 使整个效果失败，只返回错误。丢失回复按 `CleanupFailed` 处理，清理失败优先。
  - 调用成功后 `save_invocation` 对带用量的单条 Assistant 在同一事务提交用量和结果页，返回延迟序列；仅驻内存的临时回执单独计量。
- [控制](src/control.rs)：`Send` 和 `DriverSend` 通过 Running 目标的创建任务句柄投递批次；发布同步载荷或通知还要核对来源是否为创建者。模型、包装器、导入和回合交给相应领域。数据操作成功且 `changed` 为真时调用已绑定的内存更新通知；快照及恢复覆盖 Agent 的全部 Block。

分派前先提交监督任务。调用者或来源取消时，监督任务取消操作令牌并继续等待工作结束。工作结束后直接交付原结果并释放许可。效果已完成但保存失败时返回 `CommitUnknown`，调用方须禁止自动重放。

运行 `cargo test --locked -p execution_plugin` 以及 `cargo test --locked -p compose --test execution_commands` 检查插件与集成行为。

取消且工具调用列表为空时，Execution 将推理域冻结输出的 `completed` 视为中止回执。正文去除首尾空白后仍有内容时，部分回复保留正文和思考，省略 `stop_reason`。仅有思考或输出为空时，回执只驻内存。失效回合的空完成回执也只驻内存。

消息页校验失败返回 `InvalidMessage`。用量按真实推理回执独立累计。
