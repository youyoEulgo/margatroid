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

# AsyncRuntimePlugin

AsyncRuntimePlugin启动专用线程及Tokio Runtime，提供owned Future执行器。不接收ECS事件、不构造回复、不定义Future上下文或全局等待模式。

## 类型

公开：
```text
AsyncRuntimeError：异步Runtime错误，公开枚举--描述执行器安装及运行错误
    AsyncRuntimePluginAlreadyInstalled
    ExecutorThreadStartFailed { source: io::Error }
    ExecutorRuntimeBuildFailed { source: io::Error }
    ExecutorDisconnected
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

AsyncRuntimeHandle：异步Runtime句柄，公开结构体--提交调用方构造的owned Future
    sender: Option<UnboundedSender<ErasedExecutionTask>>--任务发送端，私有
    thread: Option<JoinHandle<()>>--执行器线程，私有
    new(sender: UnboundedSender<ErasedExecutionTask>, thread: JoinHandle<()>) -> Self
        构造：保存任务发送端和执行器线程
    spawn(&self, task: impl Future<Output = ()> + Send + 'static)
        提交任务：公开方法，擦除Future类型后发送至执行器；通道断开时报告ExecutorDisconnected；不返回任务结果、不创建事件、不等待Future
    impl Drop for AsyncRuntimeHandle
        drop(&mut self)
            回收执行器：关闭发送端并join执行器线程
    impl Resource for AsyncRuntimeHandle
        Resource：公开trait实现
```

crate公开：
```text
ErasedExecutionTask：擦除任务，Pin<Box<dyn Future<Output = ()> + Send + 'static>>
```

## 函数

crate公开：
```text
start_executor() -> AsyncRuntimeHandle
    启动执行器：创建unbounded任务队列和专用线程，等待Tokio Runtime成功建立后返回句柄
    行为：创建线程失败时报告ExecutorThreadStartFailed；Runtime建立失败时join已创建的线程后报告ExecutorRuntimeBuildFailed
```

私有：
```text
run_executor(task_receiver: UnboundedReceiver<ErasedExecutionTask>, startup_sender: SyncSender<Result<(), io::Error>>)
    执行任务：在专用线程建立current-thread Tokio Runtime并运行接收循环
    行为：向启动发送端报告Runtime创建结果；逐个接收Future并以tokio::spawn提交该Runtime
```

## 逻辑

```text
安装：
    App::add_plugin(AsyncRuntimePlugin)
        -> 检查AsyncRuntimeHandle尚未安装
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
    AsyncRuntimeHandle::drop关闭任务提交通道并join执行器线程
```

## 职责

```text
AsyncRuntimePlugin：启动并持有专用异步执行线程及Tokio Runtime
AsyncRuntimeHandle：提交owned Future，不约定Future输入、输出或通知形式
调用方：决定异步上下文、结果事件、取消策略及任务清理
Core事件：仅承载调用方定义的普通通知和结果，不预留待完成节点
Runtime：仅因运行模式、事件和外部唤醒休眠或推进，不被单个Future关闭帧推进
```

## 持有关系

```text
App
└── World
    └── AsyncRuntimeHandle Resource
        ├── UnboundedSender<ErasedExecutionTask>
        └── JoinHandle<executor thread>

executor thread
└── Tokio current-thread Runtime
    └── tokio::spawn(caller-owned Future)
```
