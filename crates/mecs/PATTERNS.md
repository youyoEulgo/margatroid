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

运行 `cargo run --quiet`，依次输出 `2 件` 和 `3 件`。这里有两个值得保留的细节：

- **先读取，再修改。** `EventReader` 借用了 `World`，迭代期间不能再可变借用它。示例先复制实体和数量，再逐个修改组件。事件很大时，只提取要用的字段，不必克隆整个载荷。
- **处理已经离开的顾客。** 事件排队期间实体可能被删除。实体标识包含代数，即使索引被复用，旧输入也不会写到新顾客的购物车里。示例忽略已失效的输入；需要让调用方知道失败时，应返回明确的业务结果。

如果要找出所有购物车，而不是查找某位顾客，使用 `world.query_with::<Cart>().result()` 取得实体列表，再逐个读取或修改组件。

## 配对输入

结账需要同一订单的价格和库存。`.on::<Priced>().on::<StockChecked>()` 会在任一结果到达时执行。不能把两批事件按位置 `zip`：两个后台任务返回的顺序可能不同。

| 帧 | 到达的结果 | 本帧可以结算 | 留到下一帧的数据 |
| --- | --- | --- | --- |
| 1 | 订单 7 的价格、订单 8 的库存 | 无 | 7 的价格、8 的库存 |
| 2 | 订单 8 的价格 | 订单 8 | 7 的价格 |
| 3 | 订单 7 的库存 | 订单 7 | 无 |

在资源里用订单标识索引未配齐的数据。每次只检查本帧涉及的订单，配齐后取出记录并发送一次结果。取消、失败或超时也要清理记录。如果同一订单可能重试，用请求标识区分不同尝试，避免把上次的迟到回复配给本次请求。

## 跨线程唤醒应用

`app.tick()` 由宿主主动调用，此时工作线程用 `EventEmitter` 入队即可。但 `RuntimePlugin::default()` 在空闲时会休眠，等待它自行发现新事件可能会一直等下去。用 `WorldEventExt::event_sender()` 取得 `RuntimeEventSender`，一次调用完成入队和唤醒。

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

如果外部线程只改停止标志、没有事件要发，改完后调用 `RuntimeHandle::wake()`，让应用有机会重新检查停止条件。

## 异步任务与回复

- 多个观察者需要结果：让 `AsyncRuntimeHandle::spawn` 接收 `async move`，捕获自有输入、请求标识和发送器。用具名事件携带标识与 `Result`，区分提交失败和业务失败。参见[完整异步示例](async_runtime_plugin/README.md)。
- 只有一个等待者：用 `Reply::<T>::channel()`，把回复端随请求发送，在异步侧等待接收端。克隆回复端仍只有一次发送机会；重复发送或接收端关闭会返回原值。
- 关闭时先停生产者并安排清理，再调用 `begin_drain()` 拒绝新任务。任务仍需 World 回复时继续推进应用，直到 `try_join()` 返回 `Ok(true)`。调用方另行等待自行派生的任务和 worker。

**反例：**在 System 内阻塞等待需要后续帧回复的任务，会让双方互等。`spawn` 成功只说明已受理，发送取消、丢弃 Future 或收到部分结果都不能证明任务退出。

## 让事件链有终点

收到新请求后执行一次操作，结果事件用于更新状态。再次执行需要新业务输入或真实外部变化。

**反例：**`.always()` 每帧无条件发送事件，或让“调查 → 完成 → 再调查”在没有变化时循环。即使每步都隔一帧，队列也不会空，事件驱动循环无法休眠。把触发点放回真实输入处，不靠增加延迟掩盖循环。
