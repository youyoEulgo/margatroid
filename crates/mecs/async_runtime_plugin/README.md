# async_runtime_plugin

`async_runtime_plugin` 创建专用线程和 Tokio Runtime，并提供 `AsyncRuntimeHandle::spawn` 接受调用方准备好的 owned Future。异步任务的上下文、进度、结果、错误与取消均由调用方决定。完成通知如需进入 ECS，通过普通事件发送器发送调用方定义的结果事件。

## 提交 owned Future

```rust
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use app_runtime_plugin::{AppRunExt, RuntimePlugin, WorldEventExt};
use async_runtime_plugin::{AsyncRuntimeHandle, AsyncRuntimePlugin};
use core_plugin::{App, Event, World};

struct Loaded(Result<String, String>);
impl Event for Loaded {}

fn main() {
    let mut app = App::new();
    let done = Arc::new(AtomicBool::new(false));
    let observed = done.clone();
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(AsyncRuntimePlugin)
        .add_system(RuntimePlugin::UPDATE, move |world: &mut World| {
            for event in world.event_reader::<Loaded>() {
                assert_eq!(event.0.as_ref().unwrap(), "ready");
                observed.store(true, Ordering::Release);
            }
        });
    let events = app.world().event_sender();
    let executor = app.world().get_resource::<AsyncRuntimeHandle>().unwrap();
    executor.spawn(async move {
        let result = Ok("ready".to_owned());
        events.send_event(Loaded(result));
    });
    app.run_until(|| done.load(Ordering::Acquire));
}
```

在实际应用中，System 可以处理请求事件、克隆所需资源和请求标识，再提交 Future；Future 完成时构造结果事件。异步任务等待上游时，Runtime 仍处理其他已到达事件和 System。`AsyncRuntimeHandle` 不创建 pending 事件，不定义全局 Await 行为，也不规范化 Future 的输入或输出。

## 公开入口与生命周期

- `AsyncRuntimePlugin`：启动并安装 AsyncRuntimeHandle。
- `AsyncRuntimeHandle::spawn`：提交 `Future<Output = ()> + Send + 'static`，不等待其结果。
- `RuntimeEventSender`：需要向 ECS 通知进度或完成时，用调用方定义的普通 Event 发送。
- `AsyncRuntimeHandle::drop`：关闭提交通道并等待执行器线程退出。

Future 必须自行处理业务错误、请求关联、取消和需要的清理。应用关闭时确保实际任务已经收口；丢弃 Future 不表示任务完成。

## 继续阅读

- [执行器设计](DESIGN.md)
- [公开 API 测试](tests/public_api.rs)：任务自行捕获输入及发送普通进度与结果事件。

本轮变更只完成 MECS 层接口和实现。Margatroid 业务层仍调用旧的闭包发送器、异步上下文和任务适配接口，尚未接入新 API；业务 crate 的编译需要后续适配。MECS 自身通过指定 crate 的测试与编译检查独立验证，不保留旧 API 别名或兼容分支。
