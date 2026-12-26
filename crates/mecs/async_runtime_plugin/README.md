# async_runtime_plugin

`async_runtime_plugin` 创建专用线程和 Tokio Runtime。调用方通过 `AsyncRuntimeHandle::spawn` 提交 owned Future，自行管理任务上下文、进度、结果、错误和取消。需要通知 ECS 时，通过普通事件发送器发送自定义结果事件。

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

System 处理请求事件，克隆所需资源和请求标识后提交 Future。`AsyncRuntimeHandle` 只受理任务。调用方定义 Future 的业务输入、输出和 Await 方式，管理 pending 状态，在任务完成后构造结果事件入队。异步任务等待上游时，Runtime 继续处理其他事件并执行 System。

## 公开入口与生命周期

- `AsyncRuntimePlugin`：启动并安装 AsyncRuntimeHandle。
- `AsyncRuntimeHandle::snapshot()` 返回一致的 `AsyncRuntimeSnapshot`，仅供观察。受理和关闭独立于快照。`state` 与 `state()` 一致。
  - `submitted_tasks` 只累计成功受理的直接任务。任务从排队（`queued_tasks`）转入 JoinSet（`active_tasks`）。
  - 回收时，正常返回的任务计入 `completed_tasks`，panic 的任务计入 `panicked_tasks`。正常排空并回收线程后，排队和活动数归零，累计值仍可读取。
- `AsyncRuntimeHandle::spawn`：提交 `Future<Output = ()> + Send + 'static`，返回受理结果。等待者离开后任务继续执行。JoinSet 监督直接提交的任务并报告 panic，调用方负责 join 子任务。
- `RuntimeEventSender`：需要向 ECS 通知进度或完成时，用调用方定义的普通 Event 发送。
- `Reply<T>::channel()` 返回可克隆的单次回复端和 Tokio oneshot 接收端，多个读取者只有一次发送机会；重复发送或接收端关闭时返还原值。
- 正常关闭：先停止生产者并发起清理，再调用 `begin_drain()`。执行器 `state()` 从 Running 转入 Draining，此时提交新任务返回 `NotAccepting`。等待期间继续处理 World 请求。`try_join()` 在线程退出后回收线程，状态转为 Closed。示例任务可独立完成，因此可直接让出线程等待。
- 异常回收：正常关闭完成前触发 Drop 时，句柄通知执行器取消剩余任务并 join 线程。存在积压工作时记录警告，业务结果需另行确认。

Future 自行处理业务错误、请求关联、取消和清理。应用关闭时以任务实际退出为准，丢弃 Future 后仍需确认任务状态。

## 继续阅读

- [执行器设计](DESIGN.md)
- [公开 API 测试](tests/public_api.rs)：任务自行捕获输入及发送普通进度与结果事件。
