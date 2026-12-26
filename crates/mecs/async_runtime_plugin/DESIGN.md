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

函数：使用二级标题，按私有、crate公开和公开分组，只列模块级自由函数
function_name<Generic>(parameter: ParameterType) -> ReturnType
    中文函数名：可见性函数，解释参数和用途
    约束：使用标准Rust where约束；单个约束写在同一行
    行为：展开完整逻辑

逻辑：使用二级标题，按执行顺序描述对象之间的调用关系
注释：字段注释使用--，类型、方法和函数的说明直接写在标题中
属性：Rust Attribute仅在实现时按需添加
边界：对外使用泛型和具体类型，内部使用类型擦除
```

# AsyncRuntimePlugin

AsyncRuntimePlugin启动专用线程及Tokio Runtime，提供owned Future执行器。调用方接收ECS事件、构造回复并决定Future上下文和等待方式。

## 类型

公开：
```text
AsyncRuntimeError：异步Runtime错误，公开枚举--描述执行器安装及运行错误
    AsyncRuntimePluginAlreadyInstalled
    ExecutorThreadStartFailed { source: io::Error }
    ExecutorRuntimeBuildFailed { source: io::Error }
    ExecutorDisconnected
    NotAccepting
    ExecutorPanicked
    panic(self) -> !
        终止：crate公开方法，消费错误并使用Display文本panic
    impl fmt::Display for AsyncRuntimeError
        Display：公开trait实现，格式化稳定错误文本
    impl std::error::Error for AsyncRuntimeError
        Error：公开trait实现，线程启动和Runtime构建错误提供source

AsyncRuntimePlugin：异步Runtime插件，公开单元结构体
    impl Plugin for AsyncRuntimePlugin
        build(self, app: &mut App)
            安装执行器：重复安装报告AsyncRuntimePluginAlreadyInstalled，否则启动执行器并将AsyncRuntimeHandle插入World

Reply<T>(Arc<Mutex<Option<oneshot::Sender<T>>>>)：Clone共享一次发送权
    new(sender: oneshot::Sender<T>) -> Self
    channel() -> (Self, oneshot::Receiver<T>)
    send(&self, value: T) -> Result<(), T>：锁内取出发送端，锁外发送，已消费或接收端关闭时返还原值
AsyncRuntimeState：Running、Draining、Closed
AsyncRuntimeSnapshot：执行器快照，公开结构体，字段均公开
    state: AsyncRuntimeState--句柄生命周期状态
    queued_tasks: usize--已受理且仍在排队的任务数
    active_tasks: usize--已启动且待回收的任务数
    submitted_tasks: u64--累计受理数
    completed_tasks: u64--累计正常返回并回收数
    panicked_tasks: u64--累计panic并回收数
AsyncRuntimeHandle：异步Runtime句柄，公开结构体--提交调用方构造的owned Future
    counts: Arc<Mutex<TaskCounts>>--与执行器线程共享的直接任务计数
    sender: Option<UnboundedSender<ErasedExecutionTask>>--任务发送端，私有
    thread: Option<JoinHandle<()>>--执行器线程，私有
    abort: Option<oneshot::Sender<()>>--异常退出信号
    new(sender: UnboundedSender<ErasedExecutionTask>, thread: JoinHandle<()>, abort: oneshot::Sender<()>, counts: Arc<Mutex<TaskCounts>>) -> Self
        构造：保存任务发送端、执行器线程、异常退出信号和共享计数
    snapshot(&self) -> AsyncRuntimeSnapshot：公开方法，在同一计数锁内调用state()并复制五项计数，仅供观察；受理和排空独立判断
    state(&self) -> AsyncRuntimeState：线程句柄已回收为Closed，仅发送端已移除为Draining，否则Running
    begin_drain(&mut self)：移除唯一提交端，保留所有已受理工作
    try_join(&mut self) -> Result<bool,AsyncRuntimeError>：线程仍在运行时返回false，已退出则取走句柄join，成功返回true，线程panic返回ExecutorPanicked
    spawn(&self, task: impl Future<Output = ()> + Send + 'static) -> Result<(),AsyncRuntimeError>
        发送端已关闭返回NotAccepting，成功只表示已入队
        提交任务：公开方法，装箱后在计数锁内发送擦除类型的Future，仅成功时将queued和submitted各加一；解锁后处理发送结果，断开时报告ExecutorDisconnected；提交后立即返回，Future由执行器运行
    impl Drop for AsyncRuntimeHandle
        drop(&mut self)
            异常回收：发出abort、关闭发送端并join待回收的线程，线程panic写tracing
    impl Resource for AsyncRuntimeHandle
        Resource：公开trait实现
```

crate公开：
```text
ErasedExecutionTask：擦除任务，Pin<Box<dyn Future<Output = ()> + Send + 'static>>
TaskCounts：直接任务计数，crate公开结构体，初值全零
    queued: usize--排队数
    active: usize--活动数
    submitted: u64--累计受理数，私有
    completed: u64--累计正常回收数
    panicked: u64--累计panic回收数
```

## 函数

crate公开：
```text
start_executor() -> AsyncRuntimeHandle
    启动执行器：创建unbounded任务队列、共享计数和专用线程，向run_executor传入计数Arc的克隆，等待Tokio Runtime成功建立后返回持有同一计数的句柄
    行为：创建线程失败时报告ExecutorThreadStartFailed；Runtime建立失败时join已创建的线程后报告ExecutorRuntimeBuildFailed
```

私有：
```text
run_executor(task_receiver: UnboundedReceiver<ErasedExecutionTask>, startup_sender: SyncSender<Result<(), io::Error>>, interrupted: oneshot::Receiver<()>, counts: Arc<Mutex<TaskCounts>>)
    执行任务：在专用线程建立current-thread Tokio Runtime并运行接收循环
    行为：报告创建结果；select接收Future放入JoinSet后在同一锁内queued减一、active加一。
        join_next每回收一项，在同一锁内active减一，正常返回则completed加一，panic则panicked加一；解锁后报告失败。
        队列读尽后继续join至空；异常退出时报告积压并shutdown任务集合。
```

## 逻辑

```text
安装：
    App::add_plugin(AsyncRuntimePlugin)
        -> 检查AsyncRuntimeHandle，重复安装时报告AsyncRuntimePluginAlreadyInstalled
        -> start_executor
        -> 将句柄作为World Resource插入

提交：
    调用方取得AsyncRuntimeHandle
    调用方自行从当前边界准备Future所需owned输入及资源句柄
    AsyncRuntimeHandle::spawn将Future提交到专用Runtime
    Future的结果、错误、取消和清理由调用方处理
    需要向ECS报告进度或完成时，调用方通过RuntimeEventSender发送普通事件
    工作期间ECS主循环继续根据自身事件和运行模式推进

回收：
    begin_drain关闭提交端，调用方维持必要的World进度直到try_join回收线程；正常关闭完成前触发Drop时执行异常回收
```

## 职责

```text
AsyncRuntimePlugin：启动并持有专用异步执行线程及Tokio Runtime
AsyncRuntimeHandle：提交owned Future，调用方定义Future的业务输入、输出及通知形式
调用方：决定异步上下文、结果事件、取消策略及任务清理
Core事件：仅在通知或结果构造完成后入队，内容由调用方定义
Runtime：按运行模式、事件和外部唤醒休眠或推进，帧推进独立于单个Future的等待状态
```

## 持有关系

```text
App
└── World
    └── AsyncRuntimeHandle Resource
        ├── Arc<Mutex<TaskCounts>>--与执行器线程共享
        ├── UnboundedSender<ErasedExecutionTask>
        └── JoinHandle<executor thread>

executor thread
├── Arc<Mutex<TaskCounts>>
└── Tokio current-thread Runtime
    └── JoinSet<()>--持有直接提交的任务
```
