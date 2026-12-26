# 伪代码格式

```text
板块使用一级标题，一行注明文件；类型、函数使用二级标题，列出字段、签名及直接行为。
Resource在lib板块；System区分事件、任务结果、提交任务及回复。
持有关系使用树形图，仅列实际模块。
```

# 设计范围

Margatroid通过原生Router和异步任务装配Axum服务，沿用现有外部业务协议。mecs仅提供通用运行设施。服务器及长期任务由应用管理，Driver WebUI由Driver提供。

# 板块格式

```text
# lib         src/lib.rs  插件安装、路由注册与共享生命周期
# system      src/system.rs  服务启动及异步任务结果收口
# handler     src/handler.rs  Axum监听、停止及真实退出
# types       src/types.rs；src/handler.rs  服务材料、结果及CompletionOwner
# error       src/error.rs  服务错误
```

# lib

## 类型

公开：
```text
AxumPlugin：Margatroid应用层的Axum服务装配基础设施
    bind: SocketAddr
    impl Plugin
        build(self, app: &mut App)
            行为：检查Runtime、AsyncRuntime及单次安装条件；注册空AxumRoutes和AxumHandle。业务路由、协议分类和请求处理归各领域。
                STARTUP: system(start_axum_system).always()
                UPDATE: system(axum_result_system).on::<AxumStarted>().on::<AxumFinished>()

AppAxumExt：原生路由装配入口
    add_axum_routes(&mut self, router: axum::Router) -> &mut Self
        行为：启动前合并已完成with_state的Router<()>；handler、extractor、middleware及错误响应由提供该Router的插件决定。启动后路由冻结，变更时报错；重复路由触发Axum装配校验错误。
    impl AppAxumExt for App

AxumRoutes：装配阶段Router资源
    router: Option<axum::Router>--启动时取走，之后为None
    impl Resource

AxumLifetime：可克隆服务生命周期能力
    shutdown: CancellationToken--共享停止信号
    connections: TaskTracker--仅跟踪已升级连接的退出
    cancelled(&self) -> Future<Output = ()>
        行为：handler可选择监听共享停止信号，停止接收新业务并关闭本插件连接。
    track(&self) -> AxumWorkGuard
        行为：仅为一次升级工作登记RAII退出凭证。任务启动、ECS事件及网络数据解析由调用方管理。WebSocket/SSE等寿命超出普通HTTP请求的工作在升级前登记，guard移入升级回调并持有至完整连接Future退出；升级失败时释放guard。

AxumWorkGuard：一次已登记升级工作的退出凭证
    行为：包装TaskTracker token；drop仅标记完整工作已退出。guard须覆盖读写和所有子任务join，工作终止与业务结果由执行方负责。

AxumHandle：监听状态和停止能力，公开Resource
    lifetime: AxumLifetime
    local_address: Arc<RwLock<Option<SocketAddr>>>
    completion: Arc<服务结果通知状态>
    lifetime(&self) -> AxumLifetime
        行为：仅克隆共享停止与升级工作跟踪能力。
    request_shutdown(&self)
        行为：发送停止请求，完成状态由退出结果确认。
    wait_stopped(&self) -> Future<Output = Result<(), AxumError>>
        行为：等待监听服务、普通请求和全部已登记升级连接退出，保留并交付错误；以实际退出作为完成条件。
```

## 边界

```text
允许：原生Router合并、绑定端口、服务停止信号、升级工作退出跟踪、最终结果。
原生路由与领域自有状态取代以下通用桥接能力：HttpRequestReceived、WebSocketMessageReceived、WebSocketStreamOpened、mecs_stream分类、统一响应Session、Client名称索引及业务请求排队。
各插件的handler自行选择直接返回Response、自建channel/oneshot、发送所属领域事件或插件专用事件。
AxumLifetime仅协调退出，任务执行与消息传递归调用方。
DTO和UI仅为原生路由与生命周期装配依赖本基础设施。业务plugin的领域依赖仅指向core和mecs。
```

# system

## 函数

crate公开：
```text
start_axum_system(world: &mut World)
    处理事件：None
    提交任务：AsyncRuntimeHandle::spawn(async move { ... })
    产出事件：任务等待run_axum(context)后发送AxumFinished(result)
    行为：STARTUP取走Router；从World取得监听参数、AxumHandle、RuntimeEventSender与AsyncRuntimeHandle，直接提交owned单元Future。提交失败时tracing记录错误，任务释放CompletionOwner并直接发布完成结果。

axum_result_system(world: &mut World)
    处理事件：AxumStarted--本封装自己的监听生命周期通知
    接收任务结果：AxumFinished
    提交任务：None
    产出事件：None
    行为：更新可观察监听状态及最终结果；bind/serve/panic错误交付AxumHandle和应用诊断。通知仅描述服务生命周期。
```

# handler

## 函数

私有：
```text
low_latency(listener: TcpListener) -> TapIo<TcpListener, impl FnMut(&mut TcpStream)>
    行为：ListenerExt::tap_io 对每条新接入的服务端 TCP 流调用 set_nodelay(true)，失败用 tracing::warn 记录错误并继续交付连接。
run_axum(context: AxumContext) -> Future<Output = Result<AxumStopped, AxumTaskError>>
    行为：
        取出CompletionOwner，捕获serve(context)的panic并转为Panicked。serve内TcpListener::bind；成功取得真实SocketAddr写入共享句柄并发送AxumStarted。
        将AxumLifetime作为Extension注入Router，运行axum::serve(low_latency(listener), ...).with_graceful_shutdown(...)。
        收到停止请求或serve错误时取消共享shutdown；各插件handler自行响应并关闭连接。
        停止接收后等待普通HTTP请求和升级注册收口；关闭connections tracker并等待已登记Future全部退出，只有此后确认AxumStopped。
        HTTP graceful shutdown等待普通请求，升级回调由guard单独跟踪。先建立guard，再注册on_upgrade并将guard移入回调。回调取得socket后才可调用serve_connection；握手失败释放预登记guard。
        持续监督仍在运行的连接并记录诊断，等待至全部连接退出后才报告安全退出。
        即使serve出错也先通知停止并完成所属工作清理，错误交付与真实完成状态分开。
```

# types

## 类型

私有：
```text
AxumContext：owned Router、监听参数、AxumHandle、RuntimeEventSender及Option<CompletionOwner>
CompletionOwner(AxumHandle)：Drop请求停止；结果为空时写入Cancelled，已有结果原样保留。
AxumStarted：监听地址生命周期通知，插件私有Event
AxumStopped：服务及已登记工作全部退出的完成载荷
AxumTaskError：AxumError包装，由run_axum在领域内转换业务错误
AxumFinished：插件私有普通Event，持有Result<AxumStopped, AxumTaskError>，axum_result_system读取其中结果
```

# error

## 类型

公开：
```text
AxumError：安装、路由冻结、bind、serve及清理错误
    kind: AxumErrorKind
    message: String
    impl Display + std::error::Error
```

# 持有关系

```text
Margatroid App
├── mecs Runtime + AsyncRuntime
├── AxumPlugin
│   ├── AxumRoutes--只在启动前持有Router
│   └── AxumHandle--停止与真实完成
├── DtoPlugin--提供/ws Router及自有State
└── UiPlugin--提供静态Router

异步任务run_axum
├── TapIo<TcpListener, ...> + 合并后的原生Router
├── graceful shutdown Future
└── AxumLifetime
    ├── shutdown token
    └── 已升级工作退出跟踪
        └── 各插件自己的连接Future、channel或事件适配
```
