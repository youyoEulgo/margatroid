# 编写并测试插件

[入门](README.md) · [帧与调度](ARCHITECTURE.md) · [常用做法](PATTERNS.md) · [故障排查](#故障排查)

购物车需要一个初始值和一个处理 `Added` 的函数。如果每个调用方都自己装配，很容易只创建了购物车，却忘了注册处理函数。用 `Plugin` 把这两件事放在一起，应用只负责选择在哪个阶段运行它。

## 把装配代码移入插件

在[入门项目](README.md)的 `src/main.rs` 中保留 `use`、`Added`、`Cart` 和 `add_items`，用以下内容替换原来的 `main` 函数及其后所有内容：

```rust
use core_plugin::Plugin;

struct CartPlugin;

impl Plugin for CartPlugin {
    fn build(self, app: &mut App) {
        app.world_mut().insert_resource(Cart(0));
        app.add_system("update", system(add_items).on::<Added>());
    }
}

fn build_app() -> App {
    let mut app = App::new();
    app.add_schedule("update".into()).add_plugin(CartPlugin);
    app.check_listener::<Added>().expect("购物车缺少输入处理函数");
    app
}

fn main() {
    let mut app = build_app();
    app.world().emit_event(Added(2));
    app.tick();
    println!("购物车共 {} 件", app.world().get_resource::<Cart>().unwrap().0);
}
```

运行 `cargo run --quiet`，应依次看到 `本次加入 2 件` 和 `购物车共 2 件`。

`add_plugin` 当场调用 `build`，所以 `update` 必须先存在。如果宿主已经安装 `RuntimePlugin`，它已经创建了该阶段，改用 `app.add_plugin(CartPlugin)` 即可。这里只安装一次购物车插件；重复注册处理函数会让同一批商品被加两次。

## 测试一批输入只处理一次

把这个测试追加到同一个 `src/main.rs`，运行 `cargo test`：

```rust
#[test]
fn cart_counts_each_item_once() {
    let mut app = build_app();
    app.world().emit_event(Added(2));
    app.world().emit_event(Added(3));

    app.tick();
    assert_eq!(app.world().get_resource::<Cart>().unwrap().0, 5);
    assert_eq!(app.schedule_snapshot().active_systems, 1);

    app.tick();
    assert_eq!(app.world().get_resource::<Cart>().unwrap().0, 5);
    assert_eq!(app.schedule_snapshot().active_systems, 0);
}
```

第一帧的断言能发现漏读第二笔输入或重复注册。第二帧验证没有新输入时不会重放。这里可以断言执行数，因为测试应用只注册了一个 System。在完整应用里，这个数字还会包含其他插件的 System，应优先断言业务结果。

**试着让测试失败。** 从 `build_app` 里去掉 `.add_plugin(CartPlugin)`，再运行 `cargo test`。程序会在 `expect` 处报告缺失的事件类型，甚至还没开始执行第一帧。恢复这行后，测试应重新通过。

## 订阅检查能发现什么

在宿主装配完所有插件后、首帧前，对每种关键输入调用 `check_listener`。让启动代码和 CI 测试共用同一个装配函数，就能检查真实的插件组合。

| 当前 App 中的情况 | `has_listener::<E>()` | `check_listener::<E>()` |
| --- | --- | --- |
| 至少有一个仍有效的订阅 | `true` | `Ok(())` |
| 没有订阅，使用 `Event` 的默认设置 | `false` | `Err(事件类型名)` |
| 没有订阅，`E::REQUIRES_LISTENER` 为 `false` | `false` | `Ok(())` |

检查按类型查询，不能证明某个指定插件已经安装，也不会扫描未列出的类型。单次阶段的订阅在首帧结束后失效。只由宿主在帧后观察、允许无人处理的通知，可以在 `impl Event` 中声明 `const REQUIRES_LISTENER: bool = false;`。这不会授予 System 读取权限。

## 故障排查

### 日志出现 `event has no registered System`

查看 `mecs::event` 日志的 `event` 字段，按类型名寻找对应的 `.on::<E>()`。尤其要检查订阅是否只在 `STARTUP` 中存在。App 在事件到期、运行阶段前检查，每个类型最多警告一次，不输出载荷。事件仍可以在帧后读取。仅调用 `World::advance_event_frame()` 不会触发这项检查。

### 程序在注册或读取时 panic

| 报错片段 | 检查位置 |
| --- | --- |
| `app has already started` | 把插件、阶段和 System 注册移到第一次 `tick()` 或 `run_until()` 之前。 |
| `recurring system requires on or always` | 为持续阶段的处理函数声明输入；确实每帧都需要运行且不读事件时才用 `.always()`。 |
| `cannot combine always and on` | 同一个 System 只能选择一种触发方式。 |
| `undeclared event input` | 查实际调用 `event_reader::<E>()` 的 System，包括它调用的辅助函数。在该 System 上声明 `.on::<E>()`。 |
| `cannot advance event frame inside a system` | 将帧推进移回宿主，避免在其他读者执行前清空输入。 |

### 没有报错，但结果一直不来

在宿主两次取得控制权时分别读取快照。它们是不同位置的观测值，不能当作一次原子采样。

1. **应用还在执行吗？** 看 `app.schedule_snapshot().total_frames` 是否增加。一次快进也只算一帧。`registered_systems` 是累计注册数，包含已移除的启动 System；`active_systems` 是最近一帧实际执行数。
2. **事件到哪了？** 看 `app.world().event_snapshot()`。`total_enqueued` 增长而 `total_delivered` 不变时，检查 `normal_event_count` 和 `nearest_normal_event_delay`。`Some(0)` 表示下次推进可投递，`None` 表示队列为空。`peak_event_count` 是历史峰值，不能用来判断当前是否积压。
3. **后台任务返回了吗？** 看 `AsyncRuntimeHandle::snapshot()` 的 `state`、`submitted_tasks`、`queued_tasks` 和 `active_tasks`。`completed_tasks` 包含正常返回但业务结果为 `Err` 的任务；`panicked_tasks` 单独计数。被拒绝的提交不计入受理数。

例如，`total_enqueued` 增加了 1，最近延迟为 `Some(0)`，但帧数始终没变。若事件来自外部线程，先查它用了哪个发送器：[仅入队不会唤醒休眠的应用](PATTERNS.md#跨线程唤醒应用)。

更多可执行用例：[订阅与调度](core_plugin/tests/public_api.rs) · [唤醒与停止](app_runtime_plugin/tests/run_until.rs) · [异步任务回收](async_runtime_plugin/tests/runtime_progress.rs)。
