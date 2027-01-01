# axum_plugin

`axum_plugin` 为 Margatroid 应用装配原生 Axum HTTP 服务。接入方提交已绑定 State 的 `axum::Router`，装配方合并路由、启动监听，并提供覆盖 HTTP 请求与升级连接的服务生命周期句柄。

## 装配一个 HTTP 入口

`start_axum_system` 在 `STARTUP` 用 `#[sekaio::system(always)]` 执行一次，事件输入为空。`UPDATE` 中的 `axum_result_system` 通过 `#[sekaio::system(on(AxumStarted, AxumFinished))]` 声明输入，任一事件即可触发。`#[sekaio::system(always)]` 只控制调度，读取声明范围外的事件会 panic。

```rust
use axum::{routing::get, Router};
use axum_core::AxumHandle;
use axum_plugin::{AxumServer, start_axum_system, axum_result_system};
use sekaio::{Schedule, World};

fn configure(world: &mut World, startup: &mut Schedule, update: &mut Schedule) {
    startup.add_system(start_axum_system);
    update.add_system(axum_result_system);
    let handle = AxumHandle::new();
    let router = Router::new().route("/health", get(|| async { "ok" }));
    world.insert_resource(handle.clone());
    world.insert_resource(AxumServer::new("127.0.0.1:3000".parse().unwrap(), router, &handle));
}
```

首次 tick 前完成路由装配。STARTUP 取走合并后的 Router，调用 `AsyncRuntimeHandle::spawn` 启动服务。提交失败时记录错误并释放任务持有的 `CompletionOwner`，停止信号和 `Cancelled` 结果立即可见。监听成功后，`AxumHandle::local_address()` 返回实际监听地址。绑定端口为 `0` 时，该地址包含系统分配的端口。

## 服务对象

- `AxumServer`：持有监听地址、合并后的 Router 和句柄。下列生命周期类型均来自 [axum_core](../axum_core/src/lib.rs)。
- `AxumHandle`：查询地址、请求停止、等待完成并读取最终结果。
- `AxumLifetime`：向 handler 提供共享停止信号与工作登记入口。
- `AxumWorkGuard`：通过 RAII 将升级连接及其工作纳入服务完成条件。
- `AxumError` / `AxumErrorKind`：表达绑定和运行错误。

handler 沿用 Axum 的响应、State、Extension 与提取器接口。服务通过 `ConnectInfo<SocketAddr>` 提供真实对端地址，并将 `AxumLifetime` 注入 Extension。

监听器接受 TCP 连接后、处理 HTTP 请求前启用 `TCP_NODELAY`，减少连续小帧等待确认的延迟。设置仅作用于入站 HTTP 和升级后的 WebSocket 连接。设置失败时记录警告并继续服务。`cargo test -p axum_plugin` 覆盖服务端连接选项与服务生命周期。

## 关闭 HTTP 与升级连接

通过 World 取得并克隆 `AxumHandle`，调用 `request_shutdown()` 广播停止信号。普通 HTTP 请求完成后，服务继续等待已登记的工作；`wait_stopped().await` 返回最终 `Result<(), AxumError>`，同步调用方可查询 `is_stopped()` 与 `result()`。

WebSocket handler 在 `on_upgrade` 前调用 `lifetime.track()`，将 guard 移入升级回调，并持有到 socket 读写与子任务实际结束。工作可通过 `lifetime.cancelled().await` 接收停止信号。HTTP graceful shutdown 和全部 guard 释放共同构成服务完成条件。

App 释放时请求服务停止。应用级关闭流程保持 World 推进，等待领域任务和服务退出后释放资源。完整的请求、升级连接及停止示例见[生命周期测试](tests/lifecycle.rs)。

## 继续阅读

- [公开接口与句柄](src/lib.rs)、[启动与结果发布](src/system.rs)、[监听与关闭流程](src/handler.rs)。
- [生命周期测试](tests/lifecycle.rs)：HTTP 响应、升级工作登记、绑定失败和一次性启动。
- [设计与完整接口](DESIGN.md)。
