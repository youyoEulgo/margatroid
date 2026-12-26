# storage_plugin

`storage_plugin` 把 ECS 的 `StorageRequest` 交给 blocking worker 执行，
并通过请求携带的原始 oneshot 返回 `Result<StorageValue, StorageError>`。
领域概念见 [Storage](../README.md)，同步文件与数据库接口见 [storage_core](../core/README.md)。

`storage_system` 只订阅 `StorageRequest`。请求受理后，结果就绪后立即通过原 oneshot 回复，`tick` 仅驱动受理。

## 接入对象

| 对象 | 作用 |
| --- | --- |
| `StoragePlugin` | 安装存储请求处理 System |
| `AgentStorage` | 挂在请求 owner Entity 上的已连接句柄 |
| `StorageRequest` | 携带 owner、operation、cancel 和 reply 的输入事件 |
| `StorageReply` | `Arc<Mutex<Option<oneshot::Sender<...>>>>`，用于领取并完成原请求 |
| `StorageOperation` / `StorageValue` | 来自 core 的操作与返回值 |

插件公开入口见 [lib](src/lib.rs)，请求结构见 [core events](../core/src/events.rs)。
插件依赖 storage core 和 mecs 的事件与异步运行时。

## 安装到 App

依次安装应用运行时、异步运行时与存储插件：

```rust
use app_runtime_plugin::RuntimePlugin;
use async_runtime_plugin::AsyncRuntimePlugin;
use core_plugin::App;
use storage_plugin::StoragePlugin;

let mut app = App::new();
app.add_plugin(RuntimePlugin::default())
    .add_plugin(AsyncRuntimePlugin)
    .add_plugin(StoragePlugin::new());
```

`StoragePlugin::new()` 使用 `RuntimePlugin::UPDATE`。
`with_schedule(name)` 只指定受理请求的 System 所在的 schedule。
每个 App 安装一次插件，安装时要求 `AsyncRuntimeHandle` 已存在。

## 一次请求如何完成

1. 在 blocking worker 调用 `open_storage`，把返回的 `AgentStorage` 挂到 owner Entity。
2. 创建 oneshot，把 sender 包装进 `StorageReply`，随 `StorageRequest` 发给 World。
3. Handler 领取 sender，按 Entity 代际取得组件克隆，检查取消并构造 `StorageContext`。
4. Handler 通过 `AsyncRuntimeHandle::spawn` 提交监督 Future。监督者等待内部 Tokio 任务，遇到 `JoinError` 时尝试回复 `WorkerFailed`。
5. 内部 `storage_task` 在 `spawn_blocking` 中调用 `execute_storage`，等待 worker 真实退出后直接向原 oneshot 交付结果，owner 查询仅在受理时执行。

创建 Block 时，`StorageRequest.operation` 使用 `StorageOperation::CreateBlock { name }`。读写请求中的 `MessageSelector { block, selection }` 直接选择该 Block 的消息序列范围，由 core 执行。
完整的组件挂载、`CreateBlock` 请求、tick 驱动及结果接收示例见
[plugin 测试](tests/plugin.rs) 的 `app`、`request`、`wait` 与首个测试。
请求消费见 [system](src/system.rs)，worker 与回复持有关系见 [handler](src/handler.rs)。

## 取消、错误与生命周期

owner 查找失败返回 `OwnerMissing`；执行前观察到取消返回 `Cancelled`。
操作已经提交时，以实际提交结果完成回复。
worker panic 或结果丢失返回 `CommitUnknown`，任务提交故障返回 `WorkerFailed`。
Future 清理期间，原 `PendingReply` 处理待提交的请求；已提交 worker 由原 `WorkerGuard` 等待退出并交付结果。
所有路径通过同一 `Mutex<Option<Sender>>` 领取一次回复。
对应案例见 [plugin 测试](tests/plugin.rs) 中的取消、写入错误和 shutdown 测试。

Handler 保留 `Arc<PendingReply>` 到提交完成。句柄缺失、运行时停止接收或提交 panic 时，
在 `PendingReply` 清理并尝试回复 `Cancelled` 前先回复 `WorkerFailed`。句柄缺失和运行时停止接收两条路径均有单次 tick 测试。
`wait_without_tick` 仅等待原 oneshot，覆盖受理后移除 owner、写入成功与写入错误。Unix 下的 shutdown 测试用 FIFO 阻塞已开始的配置读取，验证关闭等待 worker 退出、回复成功且配置落盘。

Agent 的创建、存储打开和显式关闭由所属生命周期组织。
关闭流程先等待请求、日志和文件 worker 退出，再在 blocking worker 调用 core 的 `close_storage`。
Agent 数据的 `get_agent_data`、`list_agent_data`、`set_agent_data`、`delete_agent_data` 均由调用方直接同步执行，结果仅通过返回值交付。
这些同步函数与日志、分页和快照调用一样使用 [core API](../core/README.md)，
各调用方持有句柄并等待其实际执行结果。
