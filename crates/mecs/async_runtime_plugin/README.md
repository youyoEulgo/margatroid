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
        .add_system(RuntimePlugin::UPDATE, core_plugin::system(move |world: &mut World| {
            for event in world.event_reader::<Loaded>() {
                assert_eq!(event.0.as_ref().unwrap(), "ready");
                observed.store(true, Ordering::Release);
            }
        }).on::<Loaded>());
    let events = app.world().event_sender();
    let executor = app.world().get_resource::<AsyncRuntimeHandle>().unwrap();
    executor.spawn(async move {
        let result = Ok("ready".to_owned());
        events.send_event(Loaded(result));
    }).unwrap();
    app.run_until(|| done.load(Ordering::Acquire));
    let runtime = app.world_mut().get_resource_mut::<AsyncRuntimeHandle>().unwrap();
    runtime.begin_drain();
    while !runtime.try_join().unwrap() { std::thread::yield_now(); }
}
```

在实际应用中，System 可以处理请求事件、克隆所需资源和请求标识，再提交 Future；Future 完成时构造结果事件。异步任务等待上游时，Runtime 仍处理其他已到达事件和 System。`AsyncRuntimeHandle` 不创建 pending 事件，不定义全局 Await 行为，也不规范化 Future 的输入或输出。

## 公开入口与生命周期

- `AsyncRuntimePlugin`：启动并安装 AsyncRuntimeHandle。
- `AsyncRuntimeHandle::snapshot()` 返回一致的 `AsyncRuntimeSnapshot`，仅供观察，不控制受理或关闭。`state` 与 `state()` 一致。`submitted_tasks` 只累计成功受理的直接任务；任务从排队（`queued_tasks`）转入 JoinSet（`active_tasks`），直到回收才按正常返回或 panic 分别计入 `completed_tasks` 或 `panicked_tasks`。正常排空并回收线程后，排队和活动数归零，累计值仍可读取。
- `AsyncRuntimeHandle::spawn`：提交 `Future<Output = ()> + Send + 'static`，返回受理结果。任务不会因等待者离开而自动结束。JoinSet 监督直接提交的任务并报告 panic，子任务的 join 仍由调用方负责。
- `RuntimeEventSender`：需要向 ECS 通知进度或完成时，用调用方定义的普通 Event 发送。
- `Reply<T>::channel()` 返回可克隆的单次回复端和 Tokio oneshot 接收端，多个读取者只有一次发送机会；重复发送或接收端关闭时返还原值。
- 执行器 `state()` 从 Running 经 `begin_drain()` 转入 Draining，拒绝新任务。调用方应先停止生产者并发起必要清理；等待期间继续处理 World 请求，`try_join()` 在线程真正退出后回收它并切换至 Closed。示例任务无需 World 回复，因此可直接让出线程等待。
- 未完成正常关闭就 Drop 时，通知执行器取消剩余任务并 join 线程；若存在未完成工作会记录警告。这条异常路径不保证业务成功。

Future 必须自行处理业务错误、请求关联、取消和需要的清理。应用关闭时确保实际任务已经收口；丢弃 Future 不表示任务完成。

## 继续阅读

- [执行器设计](DESIGN.md)
- [公开 API 测试](tests/public_api.rs)：任务自行捕获输入及发送普通进度与结果事件。
