# MECS 常用做法

[入门](README.md) · [帧与调度](ARCHITECTURE.md) · [开发与诊断](DEVELOPMENT.md)

下面两个程序都可以独立替换[入门项目](README.md)的 `src/main.rs`。第一个只需要 `core_plugin`，第二个还需要应用运行循环。

## 按实体存储状态

一个 `World` 只能保存一份 `Cart` 资源。要为多位顾客分别保存购物车，可以给每位顾客创建一个实体（`Entity`），把 `Cart` 作为组件（`Component`）附在实体上。每笔输入携带目标实体，处理函数据此选择要修改的购物车。

```rust
use core_plugin::{system, App, Component, Entity, Event, World};

struct Cart(u32);
impl Component for Cart {}

#[derive(Clone, Copy)]
struct Added(Entity, u32);
impl Event for Added {}

fn add_items(world: &mut World) {
    let batch: Vec<_> = world.event_reader::<Added>().into_iter().copied().collect();
    for Added(customer, units) in batch {
        if let Some(cart) = world.get_component_mut::<Cart>(customer) {
            cart.0 += units;
        }
    }
}

fn main() {
    let mut app = App::new();
    app.add_schedule("update".into())
        .add_system("update", system(add_items).on::<Added>());
    let alice = app.world_mut().spawn();
    let bob = app.world_mut().spawn();
    for customer in [alice, bob] {
        assert!(app.world_mut().insert_component(customer, Cart(0)));
    }

    app.world().emit_event(Added(alice, 2));
    app.world().emit_event(Added(bob, 3));
    app.tick();
    for customer in [alice, bob] {
        println!("{} 件", app.world().get_component::<Cart>(customer).unwrap().0);
    }
}
```

运行 `cargo run --quiet`，依次输出 `2 件` 和 `3 件`。

- **先读取，再修改。** `EventReader` 在迭代期间共享借用 `World`。示例先复制实体和数量，结束共享借用后再可变借用 `World` 修改组件。大事件只需复制用到的字段。
- **处理已离开的顾客。** 事件排队期间实体可能被删除。实体标识通过代数区分复用同一索引的新旧顾客，旧输入只匹配原实体。示例跳过失效输入；调用方需要获知失败时，返回明确的业务结果。

查询全部购物车时，用 `world.query_with::<Cart>().result()` 取得实体列表，再逐个读取或修改组件。

## 配对输入

结账需要同一订单的价格和库存。`.on::<Priced>().on::<StockChecked>()` 在任一结果到达时执行。两个后台任务可能乱序返回，按位置 `zip` 可能配错订单，应按订单标识配对。

| 帧 | 到达的结果 | 本帧可以结算 | 留到下一帧的数据 |
| --- | --- | --- | --- |
| 1 | 订单 7 的价格、订单 8 的库存 | 空 | 7 的价格、8 的库存 |
| 2 | 订单 8 的价格 | 订单 8 | 7 的价格 |
| 3 | 订单 7 的库存 | 订单 7 | 空 |

在资源里按订单标识保存待配对的数据。每帧只检查本帧涉及的订单。配齐后取出记录并发送一次结果，取消、失败或超时也要清理记录。重试时为每次尝试分配独立的请求标识，让迟到的回复只匹配原请求。

## 跨线程唤醒应用

宿主主动调用 `app.tick()` 时，工作线程用 `EventEmitter` 入队即可。`RuntimePlugin::default()` 在空闲时休眠，恢复运行需要唤醒通知。通过 `WorldEventExt::event_sender()` 取得 `RuntimeEventSender`，一次调用完成入队和唤醒。

在入门示例的终端中执行以下命令。若换过终端，先把 `MECS` 设为仓库中 `crates/mecs` 的绝对路径。

```sh
cargo add app_runtime_plugin --path "$MECS/app_runtime_plugin"
```

下面的程序在工作线程解析数量，主线程读到结果后停止运行循环：

```rust
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use app_runtime_plugin::{AppRunExt, RuntimePlugin, WorldEventExt};
use core_plugin::{system, App, Event};

struct Loaded(Result<u32, String>);
impl Event for Loaded {}

fn main() {
    let mut app = App::new();
    let done = Arc::new(AtomicBool::new(false));
    let observed = done.clone();
    app.add_plugin(RuntimePlugin::default())
        .add_system(RuntimePlugin::UPDATE, system(move |w| {
            for result in w.event_reader::<Loaded>() {
                match &result.0 {
                    Ok(units) => println!("收到 {units} 件"),
                    Err(error) => eprintln!("数量无效：{error}"),
                }
                observed.store(true, Ordering::Release);
            }
        }).on::<Loaded>());
    let sender = app.world().event_sender();
    let worker = std::thread::spawn(move || {
        let value = "42".parse::<u32>().map_err(|e| e.to_string());
        sender.send_event(Loaded(value));
    });
    app.run_until(|| done.load(Ordering::Acquire));
    worker.join().unwrap();
}
```

运行 `cargo run --quiet`，程序打印 `收到 42 件` 后退出。把 `"42"` 换成 `"?"` 再运行一次，程序会报告解析错误，也能退出。关键在于成功和失败都发送 `Loaded`，两条路径都会设置停止标志。`worker.join()` 则确认工作线程已经返回。

外部线程只更新停止标志时，更新后调用 `RuntimeHandle::wake()`，让应用重新检查停止条件。

## 异步任务与回复

- 多个观察者需要结果：让 `AsyncRuntimeHandle::spawn` 接收 `async move`，捕获自有输入、请求标识和发送器。用具名事件携带标识与 `Result`，区分提交失败和业务失败。参见[异步运行时源码](async_runtime_plugin/src/lib.rs)。
- 只有一个等待者：用 `Reply::<T>::channel()`，把回复端随请求发送，在异步侧等待接收端。克隆回复端仍只有一次发送机会；重复发送或接收端关闭会返回原值。
- 关闭时先停生产者并安排清理，再调用 `begin_drain()` 关闭提交入口。任务仍需 World 回复时继续推进应用，直到 `try_join()` 返回 `Ok(true)`。调用方另行等待自行派生的任务和 worker。

需要后续帧回复的任务在异步侧等待，System 及时返回以便推进下一帧。在 System 内阻塞等待会造成双方互等。`spawn` 成功只表示已受理。发送取消、丢弃 Future 或收到部分结果后，仍需等待任务实际退出。

## 让事件链有终点

收到新请求后执行一次操作，结果事件用于更新状态。再次执行需要新业务输入或真实外部变化。

`.always()` 每帧固定发出事件，或用完成事件反复触发“调查 → 完成 → 再调查”，都会让队列持续有输入，事件驱动循环持续运行。每步间隔一帧或增加延迟只会改变触发时机。调查只由新输入或实际变化触发，队列排空后循环即可休眠。
