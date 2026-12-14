# storage_plugin

`storage_plugin` 把 ECS 的 `StorageRequest` 交给 blocking worker 执行，
并通过请求携带的原始 oneshot 返回 `Result<StorageValue, StorageError>`。
领域概念见 [Storage](../README.md)，同步文件与数据库接口见 [storage_core](../core/README.md)。

`storage_system` 声明 `StorageRequest` 和私有 `StorageResult`。即使没有新请求，worker 返回的结果也会触发处理。

## 接入对象

| 对象 | 作用 |
| --- | --- |
| `StoragePlugin` | 安装请求与异步结果处理 System |
| `AgentStorage` | 挂在请求 owner Entity 上的已连接句柄 |
| `StorageRequest` | 携带 owner、operation、cancel 和 reply 的输入事件 |
| `StorageReply` | `Arc<Mutex<Option<oneshot::Sender<...>>>>`，用于领取并完成原请求 |
| `StorageOperation` / `StorageValue` | 来自 core 的操作与返回值 |

插件公开入口见 [lib](src/lib.rs)，请求结构见 [core events](../core/src/events.rs)。
插件依赖 storage core，以及 mecs 的运行时、异步和闭包基础设施。

## 安装到 App

运行时和闭包系统先安装，随后安装异步运行时与存储插件：

```rust
use app_runtime_plugin::RuntimePlugin;
use async_runtime_plugin::AsyncRuntimePlugin;
use closure_plugin::ClosureSystem;
use core_plugin::App;
use storage_plugin::StoragePlugin;

let mut app = App::new();
app.add_plugin(RuntimePlugin::default())
    .add_system(RuntimePlugin::PRE_UPDATE, ClosureSystem)
    .add_plugin(AsyncRuntimePlugin)
    .add_plugin(StoragePlugin::new());
```

`StoragePlugin::new()` 使用 `RuntimePlugin::UPDATE`。
`with_schedule(name)` 只指定存储请求与结果 System 的 schedule。
调用方在 `RuntimePlugin::PRE_UPDATE` 安装一次 `ClosureSystem` 并持续驱动 App；
闭包作为普通 `ClosureEvent` 通过 `RuntimeEventSender` 发送，不再绑定 schedule。
每个 App 安装一次插件，安装时要求 `AsyncRuntimeHandle` 已存在。

## 一次请求如何完成

1. 在 blocking worker 调用 `open_storage`，把返回的 `AgentStorage` 挂到 owner Entity。
2. 创建 oneshot，把 sender 包装进 `StorageReply`，随 `StorageRequest` 发给 World。
3. System 领取 sender，按 Entity 代际取得组件克隆，将 owned `StorageContext` 放入普通 `ClosureEvent`。
4. 外层闭包取得 `AsyncRuntimeHandle`，以 `spawn` 提交 `Output = ()` 的监督 Future；内部 Tokio 任务持有上下文，在 `spawn_blocking` 中调用 `execute_storage` 并等待真实 worker join。
5. 监督者将返回值包装为私有 `StorageResult(Result<StorageOutput, StorageTaskError>)` 普通事件；原 storage System 读取该事件，经同一 sender 回复。内部任务 panic/cancel 的 `JoinError` 转为 `WorkerFailed`，保留 owner 和原 reply。

完整的组件挂载、`CreateBlock` 请求、tick 驱动及结果接收示例见
[plugin 测试](tests/plugin.rs) 的 `app`、`request`、`wait` 与首个测试。
请求消费和结果顺序见 [system](src/system.rs)，worker 与回复持有关系见 [handler](src/handler.rs)。

## 取消、错误与生命周期

owner 查找失败返回 `OwnerMissing`；执行前观察到取消返回 `Cancelled`。
操作已经提交时，以实际提交结果完成回复。
worker panic 或结果丢失返回 `CommitUnknown`，任务提交故障返回 `WorkerFailed`。
Future 清理期间，原 `PendingReply` 处理尚未提交的请求；已提交 worker 由原 `WorkerGuard` 等待真实退出并交付结果。
`StorageOutput` / `StorageTaskError` 的 Drop 回复保留；所有路径通过同一 `Mutex<Option<Sender>>` 领取一次回复。
对应案例见 [plugin 测试](tests/plugin.rs) 中的取消、写入错误和 shutdown 测试。

MECS be55e7e 适配验证：六个非 FIFO 集成测试通过。已知
`shutdown_waits_for_real_worker_join_and_delivers_committed_result` 在当前执行环境仍超时，
临时检查点确认 worker 已开始，但测试阻塞于 FIFO writer 的 open，尚未进入 App shutdown。
独立的最小 Python FIFO reader/writer 双线程程序同样阻塞于 open；本次未改变该测试或 core 实现，
因此这项环境受限的测试不能作为本次 shutdown join 已通过的证据。

Agent 的创建、存储打开和显式关闭由所属生命周期组织。
关闭流程先等待请求、日志和文件 worker 收口，再在 blocking worker 调用 core 的 `close_storage`。
日志、分页和快照调用使用 [core API](../core/README.md)，
各调用方持有句柄并等待其实际执行结果。
