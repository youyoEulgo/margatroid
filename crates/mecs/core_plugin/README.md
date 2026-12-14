# core_plugin

`core_plugin` 提供 mecs 的同步 ECS：应用拥有 World 和调度阶段，System 在阶段内读取事件、查询组件并修改资源。适合构建由调用方逐帧推进的程序，也作为运行循环与异步插件的基础。

## 从一个事件开始

```rust
use core_plugin::{App, Event, Resource, World};

struct Notice(u32);
impl Event for Notice {}

#[derive(Default)]
struct Total(u32);
impl Resource for Total {}

fn main() {
    let mut app = App::new();
    app.world_mut().insert_resource(Total::default());
    app.add_schedule("update".into())
        .add_system("update", |world: &mut World| {
            let sum: u32 = world.event_reader::<Notice>()
                .into_iter().map(|notice| notice.0).sum();
            world.get_resource_mut::<Total>().unwrap().0 += sum;
        });
    app.world().emit_event(Notice(7));
    app.tick();
    assert_eq!(app.world().get_resource::<Total>().unwrap().0, 7);
}
```

先创建 Schedule，再按执行顺序注册 System。`tick()` 更新本帧事件读取存储，然后按 Schedule 注册顺序运行各阶段；同一阶段内的 System 串行执行。

帧开始时，World 在队列写锁内取出本帧到期事件并更新倒计时与快照。释放锁后，在 World 线程析构上帧事件，再装入本帧读取区。析构时可向同一队列发送事件，普通事件下一帧可见，延迟事件从下一帧开始倒计时。慢析构仍会延迟 System 执行，但不会占用事件队列写锁。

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

`World::emit_event`发送完整事件，事件只表达已经发生的通知或结果；操作结果通过显式实现Event的具名事件入队，其载荷可包含`Result<T, E>`。操作需要关联请求时，由领域事件载荷携带关联标识。事件队列不预留待完成节点，事件读取器仍提供本次更新的共享读取视图。

RuntimeEventSender通过普通事件队列发送并唤醒EventDriven主循环。World::emit_event及EventEmitter只负责入队，不自行唤醒运行循环。异步工作完成后，由外层任务发送普通结果事件；core不等待工作结果，不阻塞其他事件或System。

## 继续阅读

- [公开入口](src/lib.rs)、[App 装配与逐帧执行](src/app.rs)、[World 数据访问](src/world.rs)。
- [外部 crate 接入测试](tests/public_api.rs)：组件、资源、插件及独立 Schedule 的组合。
- [设计与完整接口](DESIGN.md)。
