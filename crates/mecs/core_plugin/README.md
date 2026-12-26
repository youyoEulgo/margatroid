# core_plugin

`core_plugin` 提供 mecs 的同步 ECS：应用拥有 World 和调度阶段，System 在阶段内读取事件、查询组件并修改资源。适合构建由调用方逐帧推进的程序，也作为运行循环与异步插件的基础。

## 从一个事件开始

```rust
use core_plugin::{system, App, Event, Resource};

struct Notice(u32);
impl Event for Notice {}

#[derive(Default)]
struct Total(u32);
impl Resource for Total {}

fn main() {
    let mut app = App::new();
    app.world_mut().insert_resource(Total::default());
    app.add_schedule("update".into())
        .add_system("update", system(|world| {
            let sum: u32 = world.event_reader::<Notice>()
                .into_iter().map(|notice| notice.0).sum();
            world.get_resource_mut::<Total>().unwrap().0 += sum;
        }).on::<Notice>());
    app.world().emit_event(Notice(7));
    app.tick();
    assert_eq!(app.world().get_resource::<Total>().unwrap().0, 7);
}
```

先创建 Schedule，再按执行顺序注册 System。`tick()` 更新本帧事件读取存储，然后按 Schedule 注册顺序运行各阶段；同一阶段内被激活的 System 按注册顺序串行执行。独立使用 `Schedule::run` 时，由调用方在阶段外调用 `World::advance_event_frame()` 推进事件帧。

函数和闭包用 `system(f)` 显式包装。`system(f).on::<A>().on::<B>()` 在本帧有 A 或 B 时执行。多条事件、多个类型同时命中或重复声明同一类型，每次阶段运行都只执行一次。

自定义 `System` 在 `fn input(&self, input: &mut SystemInput)` 中调用 `input.on::<A>().on::<B>();`，在 `fn run(&mut self, world: &mut World)` 中处理事件。注册时只调用一次 `input`。

每次阶段运行都要执行的 System 可用 `system(f).always()` 或 `input.always();`，单次阶段也适用。`always` 与 `on` 混用会 panic。每帧阶段和独立 Schedule 注册空输入会 panic。单次阶段允许空输入，声明事件时只在首帧匹配时执行。

调度期间，`event_reader` 只允许读取 `on` 声明的类型。已声明类型在本帧事件数为 0 时返回空视图。读取声明范围外的类型会 panic，包括历史事件数为 0 的类型。`always` 和空输入的读取权限均为空。

在 System 内推进事件帧会 panic。System 正常返回或 panic 展开时恢复外层读取权限。调度之外可读取任意事件类型。

帧开始时，World 在队列写锁内取出本帧到期事件并更新倒计时与快照。释放锁后，World 线程先析构上帧事件，再装入本帧事件。慢析构会推迟 System 执行，期间队列写锁可供其他线程使用。析构时可向同一队列发送事件，普通事件下一帧可见，延迟事件从下一帧开始倒计时。

装配后用 `app.has_listener::<E>()` 查询当前订阅。启动和 CI 中用 `app.check_listener::<E>()` 检查必需类型，缺少订阅时返回 `Err(类型名)`。仅供外部观察、允许零订阅的通知可在 `impl Event` 中设置 `const REQUIRES_LISTENER: bool = false;`。单次阶段的订阅只在首帧结束前有效。

订阅检查由 App 在事件到期后、执行阶段前完成。`mecs::event` 对缺少订阅的必需类型各警告一次，只记录类型，事件仍可在帧后读取。独立推进 World 或运行 Schedule 时，订阅检查由调用方安排。

`world.event_snapshot()` 包含当前队列长度、最近延迟、历史峰值和累计入队、到期出队数。`app.schedule_snapshot()` 返回累计注册数（含单次阶段）、最近一帧实际执行数（含 `always`，多输入去重）和已完成帧数。一次快进只算一帧。字段和排查方法见[开发与诊断](../DEVELOPMENT.md)。

## 核心对象

- `App`：装配插件、Schedule 与 System，提供 `tick()` 和 `fast_forward_tick()`。
- `World`：持有实体、组件、资源和事件队列，提供查询与修改入口。
- `Entity` / `Component`：实体标识与按实体保存的类型化数据。
- `Resource`：按 Rust 类型保存的 World 级单例。
- `Event` / `EventReader`：事件数据与当前帧的共享读取视图。
- `System` / `Schedule`：同步执行单元与有序执行阶段。
- `Plugin`：通过 `build(self, &mut App)` 装配应用能力。

## 数据与事件生命周期

`Entity` 包含索引与 generation。删除实体后，复用索引会推进 generation；实体标识的作用域是创建它的 World。资源随 World 持有，组件随所属实体持有。

`emit_event` 将事件加入队列。本帧 System 发送的事件在后续帧进入读取存储；多个 System 可在同一帧读取同一批 `&E`。读取存储每帧更新，需要长期使用的值由业务复制到资源或组件中。

`World::emit_event` 只将完整的通知或结果入队。操作结果通过显式实现 `Event` 的具名事件发送，载荷可包含 `Result<T, E>`。需要关联请求时，领域事件载荷携带关联标识。

`RuntimeEventSender` 发送普通事件并唤醒 EventDriven 主循环。`World::emit_event` 和 `EventEmitter` 只负责入队。异步工作完成后，外层任务发送普通结果事件。等待期间，core 继续处理其他事件并执行 System。

## 继续阅读

- [公开入口](src/lib.rs)、[App 装配与逐帧执行](src/app.rs)、[World 数据访问](src/world.rs)。
- [外部 crate 接入测试](tests/public_api.rs)：组件、资源、插件及独立 Schedule 的组合。
- [设计与完整接口](DESIGN.md)。
