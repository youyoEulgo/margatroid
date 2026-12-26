# app_runtime_plugin

`app_runtime_plugin` 为 MECS 提供固定帧率（fixed-frame）和事件驱动（event-driven）两种运行循环，支持跨线程发送普通事件并唤醒 Runtime。EventDriven 模式在队列为空时休眠，有事件时快进到最近事件帧并运行 App。单个异步任务等待期间，World 仍按运行模式推进。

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

`run_until` 驱动启动帧和运行循环，在宿主提供的停止谓词成立时返回。主循环只在帧间等待，帧推进独立于单个 ECS 请求的结果。

## 运行模式和事件唤醒

- `RuntimePlugin::default()`：EventDriven 模式，队列为空时休眠，有普通事件时推进到下一个事件帧。
- `RuntimePlugin::fixed(fps)`：固定帧率推进，fps 取正数。
- `RuntimePlugin::STARTUP`、`PRE_UPDATE`、`UPDATE`、`POST_UPDATE`：默认 Schedule，按此顺序执行。
- `RuntimeHandle::wake()`：唤醒正在休眠的循环。停止标志改变后，宿主应显式调用它。
- `WorldEventExt` / `RuntimeEventSender`：跨线程发出普通事件并唤醒 Runtime。
- `World::emit_event`、`EventEmitter`：只向 Core 队列写入普通事件。唤醒 Runtime 需另行调用 `RuntimeHandle::wake()`。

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

Runtime 只调度已构造并入队的事件。调用方用普通结果事件表达操作成功、失败和取消。

## 停止与句柄生命周期

`run_until` 正常返回时，应用把 `RuntimeControl` 放回 World，随后可再次运行或手动 `tick()`。事件驱动循环休眠时只等待外部唤醒通知，任务完成由调用方确认。

`RuntimeHandle` 可克隆并发送给工作线程。应用回收 Runtime 后，通知通道断开，此时调用 `wake()` 会 panic。

## 继续阅读

- [运行循环设计](DESIGN.md)
- [运行到停止条件测试](tests/run_until.rs)：外部唤醒、停止条件、延迟事件和再次运行。
