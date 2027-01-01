# MECS

MECS 是事件驱动的 Rust 实体组件系统（ECS）。宿主可用 `app.tick()` 推进一帧并检查应用状态，也可让运行循环在空闲时休眠，收到工作线程的结果后继续。

下方的购物车示例演示批量处理。开发时可查阅[帧与调度](ARCHITECTURE.md)、[插件与测试](DEVELOPMENT.md)、[常用做法](PATTERNS.md)或[故障排查](DEVELOPMENT.md#故障排查)。

## 第一个程序：把两笔商品加入购物车

顾客先加入 2 件商品，再加入 3 件。第一帧处理两笔输入，第二帧购物车仍有 5 件。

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

### 每批输入只打印一次“本次加入”

`emit_event` 把两笔 `Added` 放入队列。首帧开始时，MECS 一次投递这两笔输入。`.on::<Added>()` 让调度器在本帧有 `Added` 时调用一次 `add_items`，函数遍历整批事件。

第二帧的 `Added` 批次为空，调度器跳过 `add_items`。`Cart` 是 `World` 中的资源，保留上一帧的数量。`main` 在首帧前插入 `Cart` 并一直保留它，因此这里可以用 `unwrap()`。

**试一试：**把第二次发送改成 `app.world().emit_event_after(Added(3), 1);`。再运行一次，第一帧应有 2 件，第二帧才有 5 件。这里的 `1` 表示额外等一帧。要看两次更新之间发生了什么，继续读[一帧里发生了什么](ARCHITECTURE.md)。

## 相关示例与接口

| 目标 | 从这里开始 |
| --- | --- |
| 把购物车封装成可复用的插件，验证每笔输入只计一次 | [编写并测试插件](DEVELOPMENT.md) |
| 为每位顾客分别保存购物车 | [按实体存储状态](PATTERNS.md#按实体存储状态) |
| 处理后台线程的结果，收到后退出 | [跨线程唤醒应用](PATTERNS.md#跨线程唤醒应用) |
| 查找实体、查询、事件和调度接口 | [core_plugin](core_plugin/src/lib.rs) |
| 选择事件驱动或固定帧率 | [app_runtime_plugin](app_runtime_plugin/src/lib.rs) |
| 提交 Future，处理错误并等待执行器退出 | [async_runtime_plugin](async_runtime_plugin/src/lib.rs) |

MECS 通过 `tracing` 发出诊断，由宿主配置输出和过滤。进程信号也由宿主处理。使用事件驱动循环时，宿主设置停止标志后调用 `RuntimeHandle::wake()`，让 `run_until` 重新检查停止条件。
