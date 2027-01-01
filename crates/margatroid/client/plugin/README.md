# client_plugin

`client_plugin` 在 Sekaio 中提供客户端登记与断连系统。
登记成功后，`client_core` 的共享 `Clients` 槽位保存该连接的 `ClientIdentity`，身份在连接期间固定。

`RegisterClient` 触发登记，`ClientDisconnected` 触发断连。同帧收到两类事件时先登记再断连。

## 核心入口

- [Compose](../../compose/src/lib.rs) 依次登记注册和断连系统。
- `RegisterClient` 携带请求标识、连接标识、客户端类型、可选名称和 oneshot 回复。
- `ClientDisconnected` 驱动对应连接注册记录的幂等清理。

## 装配并登记一个连接

下面延续网络入口已接受连接的流程。示例可放入依赖 `client_plugin`、
`sekaio` 和 Tokio 的包中。

```rust
use client_plugin::{Clients, RegisterClient};
use sekaio::{App, World, Schedule};
use std::sync::{Arc, Mutex};

fn main() {
    let mut update = Schedule::new("update");
    update.add_system(client_plugin::client_registration_system)
        .add_system(client_plugin::client_disconnect_system);
    let mut world = World::new();
    world.insert_resource(Clients::default());
    let mut app = App::from_parts(world, vec![update]);
    let clients = app.world().get_resource::<Clients>().unwrap().clone();
    let (connection, _receiver, _cancel) = clients.allocate().unwrap();
    let (reply, mut result) = tokio::sync::oneshot::channel();
    app.world().emit_event(RegisterClient {
        id: "register-1".into(),
        connection_id: connection,
        client_type: "webui".into(),
        name: Some("console".into()),
        reply: Arc::new(Mutex::new(Some(reply))),
    });
    app.tick();
    app.tick();
    let registered = result.try_recv().unwrap().unwrap();
    assert_eq!(clients.registered(connection).unwrap().name, "console");
    assert_eq!(registered.name, "console");
}
```

两个系统共享 Compose 提供的 Clients 资源。
名称省略时使用连接数字标识，名称按整个注册表检查唯一性。
成功结果包含name和client_type，当前client_type为webui。
重复登记、重复名称、其他客户端类型或已关闭连接通过ClientError返回。

连接退出时，传输层移除共享槽位并发送 ClientDisconnected。
登记与断连竞争、失败回滚和默认名称示例见 [注册测试](tests/registration.rs)。

## 查阅与验证

- [插件入口](src/lib.rs)：系统导出。
- [处理函数](src/handler.rs)：身份校验、登记提交和断连清理。
- [系统](src/system.rs)：事件消费。
- [core 使用说明](../core/README.md) 与 [领域设计](../DESIGN.md)。

运行 `cargo test -p client_plugin` 验证登记与连接清理。
