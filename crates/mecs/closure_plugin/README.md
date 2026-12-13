# closure_plugin

`closure_plugin` 提供普通 `ClosureEvent` 和同步 `ClosureSystem`。应用将 `ClosureSystem` 作为普通 System 显式注册到唯一的目标 Schedule；闭包事件由 Core EventQueue 调度，闭包取得 `&mut World` 后立即执行。

## 注册System并发送闭包事件

```rust
use app_runtime_plugin::{RuntimePlugin, WorldEventExt};
use closure_plugin::{ClosureEvent, ClosureSystem};
use core_plugin::{App, Resource};

struct Counter(u32);
impl Resource for Counter {}

fn main() {
    let mut app = App::new();
    app.add_plugin(RuntimePlugin::default())
        .add_system(RuntimePlugin::UPDATE, ClosureSystem);
    app.world_mut().insert_resource(Counter(0));
    app.world()
        .send_event(ClosureEvent::new(|world| {
            world.get_resource_mut::<Counter>().unwrap().0 += 1;
        }));
    app.tick();
    assert_eq!(app.world().get_resource::<Counter>().unwrap().0, 1);
}
```

## 公开对象与执行时机

- `ClosureEvent::new`：将 `FnOnce(&mut World) + Send + 'static` 封装为普通事件。
- `ClosureSystem`：读取本次更新中的闭包事件，释放共享读取后依事件顺序调用闭包。
- `RuntimeEventSender::send_event`：可克隆并跨线程发送闭包事件，同时唤醒 EventDriven Runtime。

闭包通过一次性槽位取出，因此每个事件最多执行一次。应用只注册一个 `ClosureSystem`；它所在的 Schedule 由普通 System 装配顺序决定，闭包事件本身没有 Schedule 路由。

异步工作由外层闭包自行准备上下文，再调用 `AsyncRuntimeHandle::spawn` 提交 owned Future。Future 不持有 World 借用，不阻塞主循环。需要返回结果时，调用方定义结果事件并从 Future 中通过 RuntimeEventSender 发送。Closure 接口不注入统一 AsyncContext，也没有 Await 模式。

[闭包事件测试](src/plugin.rs)及[跨线程发送测试](tests/sender.rs)展示执行顺序；完整接口见 [DESIGN.md](DESIGN.md)。
