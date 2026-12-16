# MECS

MECS 是一个由事件驱动的 Rust 实体组件系统（ECS）。你可以把一批输入交给它，用 `app.tick()` 推进一帧，然后直接检查应用状态。也可以让运行循环在空闲时休眠，等工作线程发来结果再继续。

第一次使用？从下面的购物车开始。已经在写程序？查阅[帧与调度](ARCHITECTURE.md)、[插件与测试](DEVELOPMENT.md)、[常用做法](PATTERNS.md)或[故障排查](DEVELOPMENT.md#故障排查)。

## 第一个程序：把两笔商品加入购物车

顾客先加了 2 件商品，又加了 3 件。我们希望一次更新就能处理两笔输入，并且在下一次更新时仍然记得购物车里有 5 件商品。

### 创建项目

需要 Rust、Cargo 和本仓库的源码。从包含 `crates/mecs/` 的仓库根目录开始，在仓库外创建一个示例项目：

```sh
MECS="$PWD/crates/mecs"
cargo new --bin ../cart-demo
cd ../cart-demo
cargo add core_plugin --path "$MECS/core_plugin"
```

### 处理输入

将 `src/main.rs` 替换为：

```rust
use core_plugin::{system, App, Event, Resource, World};

struct Added(u32);
impl Event for Added {}

struct Cart(u32);
impl Resource for Cart {}

fn add_items(world: &mut World) {
    let batch = world.event_reader::<Added>();
    let units: u32 = batch.into_iter().map(|item| item.0).sum();
    println!("本次加入 {units} 件");
    world.get_resource_mut::<Cart>().unwrap().0 += units;
}

fn main() {
    let mut app = App::new();
    app.world_mut().insert_resource(Cart(0));
    app.add_schedule("update".into())
        .add_system("update", system(add_items).on::<Added>());

    app.world().emit_event(Added(2));
    app.world().emit_event(Added(3));

    for frame in 1..=2 {
        app.tick();
        let cart = app.world().get_resource::<Cart>().unwrap();
        println!("第 {frame} 帧：购物车共 {} 件", cart.0);
    }
}
```

运行 `cargo run --quiet`，输出为：

```text
本次加入 5 件
第 1 帧：购物车共 5 件
第 2 帧：购物车共 5 件
```

### 为什么只打印了一次“本次加入”？

`emit_event` 把两笔 `Added` 放入队列。到第一帧开始时，MECS 才把它们一起交给 `add_items`。`.on::<Added>()` 告诉调度器：只要本帧有这种输入，就调用一次这个函数。函数要自己遍历整批事件。

第二帧没有新的 `Added`，所以 `add_items` 没有运行。`Cart` 是保存在 `World` 中的资源，上一帧写入的数量仍然可用。这里可以 `unwrap()`，因为 `main` 在第一帧前就放入了 `Cart`，之后也没有移除它。

**试一试：**把第二次发送改成 `app.world().emit_event_after(Added(3), 1);`。再运行一次，第一帧应有 2 件，第二帧才有 5 件。这里的 `1` 表示额外等一帧。要看两次更新之间发生了什么，继续读[一帧里发生了什么](ARCHITECTURE.md)。

## 接下来做什么

| 目标 | 从这里开始 |
| --- | --- |
| 把购物车封装成可复用的插件，并验证它没有重复计数 | [编写并测试插件](DEVELOPMENT.md) |
| 为每位顾客分别保存购物车 | [按实体存储状态](PATTERNS.md#按实体存储状态) |
| 处理后台线程的结果，收到后退出 | [跨线程唤醒应用](PATTERNS.md#跨线程唤醒应用) |
| 查找实体、查询、事件和调度接口 | [core_plugin](core_plugin/README.md) |
| 选择事件驱动或固定帧率 | [app_runtime_plugin](app_runtime_plugin/README.md) |
| 提交 Future，处理错误并等待执行器退出 | [async_runtime_plugin](async_runtime_plugin/README.md) |

MECS 通过 `tracing` 发出诊断，由宿主配置输出和过滤。进程信号也由宿主处理。使用事件驱动循环时，宿主设置停止标志后调用 `RuntimeHandle::wake()`，让 `run_until` 重新检查停止条件。
