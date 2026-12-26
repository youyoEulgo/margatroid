# 编写并测试插件

[入门](README.md) · [帧与调度](ARCHITECTURE.md) · [常用做法](PATTERNS.md) · [故障排查](#故障排查)

`Plugin` 统一设置购物车初值并注册 `Added` 处理函数，应用负责准备运行阶段。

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

`add_plugin` 当场调用 `build`，因此先创建 `update` 阶段。如果宿主已经安装 `RuntimePlugin`，它已经创建了该阶段，改用 `app.add_plugin(CartPlugin)` 即可。这里只安装一次购物车插件；重复注册处理函数会让同一批商品被加两次。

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

第一帧检查两笔输入各计入一次，可发现漏读和重复注册。第二帧输入为空，购物车仍为 5 件，执行数为 0。示例只注册一个 System，可直接断言执行数。完整应用的执行数包含其他插件的 System，优先断言业务结果。

**验证缺少订阅的错误。** 从 `build_app` 中移除 `.add_plugin(CartPlugin)`，运行 `cargo test`。程序在首帧前通过 `expect` 报告缺少订阅的事件类型。恢复这行后测试通过。

## 订阅检查范围

在宿主装配完所有插件后、首帧前，对每种关键输入调用 `check_listener`。让启动代码和 CI 测试共用同一个装配函数，就能检查真实的插件组合。

| 当前 App 中的情况 | `has_listener::<E>()` | `check_listener::<E>()` |
| --- | --- | --- |
| 至少有一个仍有效的订阅 | `true` | `Ok(())` |
| 订阅数为 0，使用 `Event` 的默认设置 | `false` | `Err(事件类型名)` |
| 订阅数为 0，`E::REQUIRES_LISTENER` 为 `false` | `false` | `Ok(())` |

检查只查询指定事件类型的订阅，插件安装情况需单独确认。单次阶段的订阅在首帧结束后失效。

仅供宿主帧后观察的通知允许零订阅。在 `impl Event` 中声明 `const REQUIRES_LISTENER: bool = false;` 即可。System 的读取权限仍由 `on` 声明。

## 故障排查

### 日志出现 `event has no registered System`

查看 `mecs::event` 日志的 `event` 字段，按类型名查找 `.on::<E>()`，检查订阅是否仅在 `STARTUP` 中生效。App 在事件到期后、执行阶段前检查订阅，每个类型最多警告一次，日志只标明类型。事件仍可在帧后读取。`World::advance_event_frame()` 只推进事件帧，订阅检查由 App 执行。

### 程序在注册或读取时 panic

| 报错片段 | 检查位置 |
| --- | --- |
| `app has already started` | 把插件、阶段和 System 注册移到第一次 `tick()` 或 `run_until()` 之前。 |
| `recurring system requires on or always` | 为持续阶段声明事件输入。每帧都运行且事件读取权限为空时用 `.always()`。 |
| `cannot combine always and on` | 同一个 System 只能选择一种触发方式。 |
| `undeclared event input` | 查实际调用 `event_reader::<E>()` 的 System，包括它调用的辅助函数。在该 System 上声明 `.on::<E>()`。 |
| `cannot advance event frame inside a system` | 由宿主在各读者处理完本批输入后推进事件帧。 |

### 排查结果延迟

在宿主两次取得控制权时分别读取快照。各快照独立采样，按各自的观测时点比较。

1. **帧进度。** 检查 `app.schedule_snapshot().total_frames` 的增量。一次快进只算一帧。`registered_systems` 是累计注册数，包含已移除的启动 System；`active_systems` 是最近一帧实际执行数。
2. **事件队列。** 查看 `app.world().event_snapshot()`。`total_enqueued` 增长而 `total_delivered` 增量为 0 时，检查 `normal_event_count` 和 `nearest_normal_event_delay`。`Some(0)` 表示下次推进可投递，`None` 表示队列为空。用 `normal_event_count` 判断当前积压，`peak_event_count` 只记录历史峰值。
3. **后台任务。** 查看 `AsyncRuntimeHandle::snapshot()` 的 `state`、`submitted_tasks`、`queued_tasks` 和 `active_tasks`。`submitted_tasks` 只统计成功受理的任务。`completed_tasks` 包含正常返回且业务结果为 `Err` 的任务；`panicked_tasks` 单独计数。

例如，`total_enqueued` 增加 1，最近延迟为 `Some(0)`，帧数增量为 0。若事件来自外部线程，检查发送器是否同时执行了[入队和唤醒](PATTERNS.md#跨线程唤醒应用)。

更多可执行用例：[订阅与调度](core_plugin/tests/public_api.rs) · [唤醒与停止](app_runtime_plugin/tests/run_until.rs) · [异步任务回收](async_runtime_plugin/tests/runtime_progress.rs)。
