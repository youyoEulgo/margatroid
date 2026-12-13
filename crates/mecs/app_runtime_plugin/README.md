# app_runtime_plugin

`app_runtime_plugin` 为 MECS 提供 fixed-frame 和 event-driven 两种运行循环，以及跨线程普通事件发送时使用的唤醒能力。EventDriven Runtime 在没有待处理事件时休眠；有事件时推进到最近事件帧再运行 App。单个异步任务的等待不会暂停 World。

## 运行到外部停止条件

```rust
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use app_runtime_plugin::{AppRunExt, RuntimePlugin};
use core_plugin::App;

fn main() {
    let mut app = App::new();
    app.add_plugin(RuntimePlugin::default());
    let stop = Arc::new(AtomicBool::new(false));
    let stop_signal = Arc::clone(&stop);
    let handle = app.world().get_resource::<app_runtime_plugin::RuntimeHandle>().unwrap().clone();
    std::thread::spawn(move || {
        // 应用自己的关闭逻辑在此处发出信号并唤醒 Runtime。
        stop_signal.store(true, Ordering::Release);
        handle.wake();
    });
    app.run_until(|| stop.load(Ordering::Acquire));
}
```

`run_until` 驱动启动帧及运行循环，并在谓词成立后返回。停止谓词由宿主提供；等待条件发生在帧之间，主循环不等待某个 ECS 请求的结果。

## 运行模式和事件唤醒

- `RuntimePlugin::default()`：EventDriven 模式，无待处理事件时休眠；普通事件待处理时推进到下一个事件帧。
- `RuntimePlugin::fixed(fps)`：固定帧率推进，fps 必须大于 0。
- `RuntimePlugin::STARTUP`、`PRE_UPDATE`、`UPDATE`、`POST_UPDATE`：默认 Schedule，按此顺序执行。
- `RuntimeHandle::wake()`：唤醒正在休眠的循环。停止标志改变后，宿主应显式调用它。
- `WorldEventExt` / `RuntimeEventSender`：跨线程发出普通事件并唤醒 Runtime。
- `World::emit_event`、`EventEmitter`：向 Core 队列写入普通事件，本身不请求 Runtime 唤醒。

```rust
use app_runtime_plugin::{RuntimePlugin, WorldEventExt};
use core_plugin::{App, Event};

struct Loaded;
impl Event for Loaded {}

let mut app = App::new();
app.add_plugin(RuntimePlugin::default());
let sender = app.world().event_sender();
std::thread::spawn(move || sender.send_event(Loaded));
```

Runtime 只负责调度已排队的事件。事件没有待完成状态；操作成功、失败和取消由各调用方设计普通结果事件。

## 停止与句柄生命周期

`run_until` 返回时 RuntimeControl 会归还 World，应用可以再次运行或手动 `tick()`。event-driven 休眠只等待外部唤醒通知，用于避免空转；它不代表正在等待某个任务完成。`RuntimeHandle` 可克隆并发送给工作线程，应用回收 Runtime 后继续调用 `wake()` 会因通知通道断开而 panic。

## 继续阅读

- [运行循环设计](DESIGN.md)
- [运行到停止条件测试](tests/run_until.rs)：外部唤醒、停止条件、延迟事件和再次运行。
