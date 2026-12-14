# 伪代码格式
```text
模块：使用一级标题，只写当前设计涉及的部分

类型：使用二级标题，按私有、crate公开和公开分组
TypeName：中文类型名，可见性类型--类型说明
    field_name: RustType--中文字段名，字段说明
    method_name<Generic>(self, parameter: ParameterType) -> ReturnType
        中文方法名：可见性方法，解释参数和用途
        约束：使用标准Rust where约束；单个约束写在同一行
        行为：展开完整逻辑
    impl TraitName for TypeName
        TraitName：可见性trait实现
        trait_method_name(&self, parameter: ParameterType) -> ReturnType
            中文方法名：解释参数和用途
            行为：标准库trait的简单行为用一句话说明

函数：使用二级标题，按私有、crate公开和公开分组，只放置不属于某个类型的操作
function_name<Generic>(parameter: ParameterType) -> ReturnType
    中文函数名：可见性函数，解释参数和用途
    约束：使用标准Rust where约束；单个约束写在同一行
    行为：展开完整逻辑

逻辑：使用二级标题，按执行顺序描述对象之间的调用关系
注释：字段注释使用--，类型、方法和函数的说明直接写在标题中
属性：不写Rust Attribute，实现时自行判断
边界：对外使用泛型和具体类型，内部使用类型擦除
```

# ClosurePlugin

闭包支持只把一次性同步闭包封装为普通Event，由一个显式注册的ClosureSystem收集并执行。异步工作由该普通闭包按需提交到AsyncRuntimeHandle；所需上下文由闭包自行从World提取，不由Closure接口规定。

## 类型

公开：
```text
ClosureEvent：闭包事件，公开结构体--普通World事件，携带一个等待在System中执行的一次性闭包
    closure: Mutex<Option<Box<dyn FnOnce(&mut World) + Send + 'static>>>--待执行闭包，内部类型擦除并至多取出一次
    new<Closure>(closure: Closure) -> Self
        构造事件：公开关联函数
        约束：Closure: FnOnce(&mut World) + Send + 'static
        行为：擦除并保存闭包；事件可作为普通Event排队
    take(&self) -> Option<Box<dyn FnOnce(&mut World) + Send + 'static>>
        取出闭包：私有方法
        行为：锁定一次性槽位并take；闭包不存在或已经取出时返回None
    impl Event for ClosureEvent
        Event：公开trait实现
        行为：作为普通事件排入World队列；没有等待、完成状态或结果句柄

ClosureSystem：闭包系统，公开单元结构体--收集本次更新的ClosureEvent并同步调用其中的闭包
    impl System for ClosureSystem
        input(&self, input: &mut SystemInput) 只订阅ClosureEvent
        System：公开trait实现
        run(&mut self, world: &mut World)
            执行闭包：System方法
            行为：
                在独立读取作用域遍历world.event_reader::<ClosureEvent>()
                依次调用每个事件的take并将取出的闭包收集到局部Vec
                结束读取器作用域，释放对World的共享借用
                按事件队列顺序逐个调用closure(world)
                闭包panic沿当前System调用传播，不捕获
```

## 逻辑

```text
注册闭包System：
    App::add_system(schedule, ClosureSystem)
    ClosureSystem作为普通System位于调用方选择的Schedule
    一个World只注册一个ClosureSystem，由应用的Schedule装配保证
    Closure支持不保存Schedule注册表，也不为每个ClosureEvent指定Schedule

发送同步闭包：
    World::emit_event(ClosureEvent::new(closure))将普通闭包事件加入Core队列
    如果World使用EventDriven运行时且发送方可能处于运行线程之外，使用RuntimeEventSender::send_event
    RuntimeEventSender完成普通事件入队并唤醒Runtime
    下一次tick时ClosureEvent装入普通事件读取存储
    ClosureSystem在结束共享读取借用后，逐个调用closure(&mut World)
    普通EventReader仍可由其他System共享读取；ClosureEvent自身通过一次性槽位转移闭包，因此每个闭包最多执行一次

发送异步工作：
    World::emit_event(ClosureEvent::new(move |world| { ... }))
    闭包从world自行读取或克隆所需Resource、请求数据、关联标识及结果事件发送器
    闭包调用AsyncRuntimeHandle::spawn提交持有所需上下文的owned Future，随后立即返回
    Future不持有World借用，不关闭Runtime gate，不阻止主循环推进
    Future完成后使用已有RuntimeEventSender发送调用方定义的普通结果Event
    结果Event在后续tick由对应业务System关联请求并更新状态
    Closure支持不定义async闭包变体、AsyncContext、pending回复或Await模式

边界：
    ClosureEvent只提供FnOnce(&mut World)，异步任务上下文及结果类型由发送闭包决定
    闭包在同步System调用中执行，不跨System调用保存World借用
    Core Event仍采用广播读取语义；一次性执行由ClosureEvent::take保证，不扩展通用EventReader消费语义
    多个ClosureSystem会争用并消费同一批一次性闭包事件，因此应用只注册一个ClosureSystem
    ClosureSystem位于哪个Schedule由App::add_system位置决定，事件本身无Schedule路由字段
    异步任务的错误、取消和请求关联由该任务及其调用方定义的结果Event表达
```

## 职责

```text
ClosureEvent：仅封装一次性同步FnOnce(&mut World)，实现普通Event
ClosureSystem：从本次更新事件中取出闭包、结束共享读取后调用闭包
应用：通过App::add_system选择唯一ClosureSystem的Schedule
RuntimeEventSender：按普通事件语义入队并在EventDriven运行时唤醒主循环
AsyncRuntimeHandle：执行闭包自行提交的owned Future，不提供标准化闭包上下文或全局Await gate
业务闭包：自行捕获异步任务需要的数据，并定义对应的普通结果Event
```

## 持有关系

```text
App
└── Schedule
    └── ClosureSystem--应用通过add_system显式注册一次

World
├── Core EventQueue
│   └── ClosureEvent--普通排队事件
│       └── Mutex<Option<Box<dyn FnOnce(&mut World) + Send>>>
├── EventReadStorage<ClosureEvent>
│   └── 本次更新ClosureEvent切片
└── AsyncRuntimeHandle Resource

Future由ClosureEvent中的外层闭包提交；其捕获上下文由该闭包决定。
Future完成时构造并发送调用方定义的普通结果Event。
```
