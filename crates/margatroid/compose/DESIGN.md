本文为共享Client槽位及统一同步入口/监控的实际装配设计；运行进程需使用相应构建。

# 伪代码格式

```text
板块使用一级标题，一行注明文件，无内容不建空模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
Resource写在lib板块；持有关系在文末使用树形图。
不写独立逻辑段、进度、计划或验证记录。
```

# 设计范围

Margatroid领域使用原生Axum装配及具名领域事件。网络服务属于本应用基础设施；mecs提供通用运行与异步任务监督，不提供服务器封装或长期任务专用接口。

# 板块格式

```text
# lib     src/lib.rs      应用装配入口
# handler src/handler.rs  插件构造、进程诊断初始化、安装与退出
# types   src/types.rs    应用路径及装配参数
# error   src/error.rs    装配错误
```

# lib

## 函数

公开：
```text
build_app(options: ApplicationOptions) -> Result<App, ComposeError>
    行为：构造插件、读取启动配置、安装基础设施和业务插件，返回未进入运行循环的App。
shutdown_app(app: &mut App) -> Future<Output = Result<(), ComposeError>>
    行为：调用handler::shutdown_application；保持World推进到已受理生产和真实清理完成，不使用删除事件代替退出。

```

# handler

## 函数

私有：
```text
prepare(options: &ApplicationOptions) -> Result<ApplicationParts, ComposeError>
    行为：读取ConfigPlugin与InferencePlugin::open，按数据根构造WorkspacePlugin { root }，准备资源根及runner路径；将config自有tools经resolve_tool_limits补齐并校验预算，失败映射config领域及config.toml路径，先于App创建和插件安装；任一失败返回，不自动启动工作区。

resolve_tool_limits(config: &FileToolConfig) -> Result<ToolExecutionLimits, ConfigError>
    行为：将lua_vm_memory_limit和task_output_buffer_window直接映射到lua_vm_memory_bytes和cache_bytes；缺省值只取工具领域默认2GiB及128MiB，两项拒绝显式零值并报告tools字段路径；lua_vm_memory_bytes只限制工具Lua VM分配器，cache_bytes独立约束任务输出窗口，不限制Rust或外部进程，不限制返回结果容量。

install_tracing(level: LogLevel, filter: Option<&str>) -> Result<(), String>
    行为：锁定函数内静态INSTALLED: Mutex<Option<(LogLevel, Option<String>)>>，锁中毒时panic。
        已安装时比较level与filter，两者均相同则返回Ok(())，否则返回配置冲突错误。
        首次安装用filter，缺省时用level对应的小写指令；EnvFilter::try_new解析失败则返回错误。
        调用tracing_subscriber::fmt配置compact、stderr和EnvFilter，try_init失败返回错误，仅成功后保存配置。

install(app: &mut App, parts: ApplicationParts) -> Result<(), ComposeError>
    行为：以配置的log_level和log_filter调用install_tracing，失败映射为config领域及数据根下config.toml路径。
        按options.data_root构造address::ResourceRoots并作为Resource插入World；不扫描目录或启动监控。
        创建唯一Clients，只调用一次dto_plugin::sync_bindings(clients.clone())，取得共享AgentUpdateContext衍生的通用绑定包；WorkspaceSyncBinding与任务来源分别持有自己的视图。
        将唯一Clients、WorkspaceUpdateContext、AgentUpdateContext以及推理和包装器core定义的ObserverFactory作为Resource插入同一World；网络探针和集合绑定状态由DTO plugin持有，其他plugin只取得core通用入口或装配方注入的回调，不依赖DTO或资源plugin的类型。
        ClientPlugin和DtoPlugin复用同一Clients Resource；WorkspaceUpdateContext与AgentUpdateContext保存core定义的通用回调，由DTO构造，安装前注入World。
        Tools::new()与ToolTasks::new()保持无参独立构造；绑定包内部生命周期回调在实际Installed时绑定工具/任务，ToolPlugin同时接收tasks通用回调用于非Agent对象，按集合身份幂等去重。
        领域plugin只调用自身或其他领域core入口，不依赖DTO plugin；DTO函数返回的绑定由compose组装，wire编码函数通过owned回调注入。
        依次安装RuntimePlugin、AsyncRuntimePlugin、AxumPlugin、配置、Client、ToolResource、WrapperResource、Inference、Tool、Storage、LuaRuntime、Mcl、Agent、Workspace、Dto及Ui插件。消息资源由求值器按地址直接读取。
        将已校验Lua预算通过ToolPlugin::with_limits注入工具插件，runner路径通过with_runner_path传入，绑定包tasks回调通过with_task_observer传入。
        不注册统一通用HTTP/WebSocket事件路由；bind参数交AxumPlugin，ingress由config_core拥有并由DTO handler直接校验。
        Client共享槽位同时拥有连接身份及sender，World与Axum持有同一Arc；取消ConnState副本和长期固定sender快照，发送源每次直接筛选当前Client。
        DtoPlugin在build中自行注册/ws原生Router及自有State，UiPlugin自行注册静态Router；Compose不再手工调用UiPlugin::router后add_http_routes。
        各插件使用AppAxumExt::add_axum_routes提交已完成with_state的Router；所有插件build完成后STARTUP直接通过AsyncRuntimeHandle::spawn运行Axum服务，ECS继续推进。
        handler可直接返回Response、使用专用channel/oneshot或发送自己的事件，不要求统一通用网络事件。
        AxumPlugin仅作为领域基础设施允许DTO/UI依赖；业务plugin之间仍不得互相依赖。
        安装时固定abort_control_system于RuntimePlugin::PRE_UPDATE；mcl_command_system、inference_system和tool_execute_system只允许UPDATE或POST_UPDATE，拒绝PRE_UPDATE及无法证明顺序的自定义schedule；不新增调度metadata，不修改mecs调度实现。
        同帧中止先清turn，再取消已受理推理及尚未return工具；之后到达业务System的旧turn事件必须拒绝，不能先执行再回查。
        Workspace仅在初始化schedule扫描目录；Installed探针绑定其实际数据库提交watch，不再安装Workspace YAML监控。创建和删除提交及Workspace状态变化沿各自统一入口更新公共视图。
        Agent Installed绑定组件和工具/任务集合探针；实际UI及存储SourcesInstalled后建立UI、设置和已提交记录的异步监控，SourcesClosing取消并等待真实monitor/worker退出，再退休视图。
        所有绑定通过core通用回调或compose注入，不让任何业务plugin直接调用其他业务plugin。
        不安装dto_sync_system，不创建WebSocketMessageSend或sync中转通道，不用活动帧轮询获得更新；业务命令、生命周期及中止控制的原事件链保持。
        现有API目录的sync类别保持；状态源按版本覆盖，有序记录和chunk不作状态覆盖，不因补充探针另增网络事件。

shutdown_application(app: &mut App) -> Future<Output = Result<(), ComposeError>>--handler私有
    行为：关闭外部新业务受理并请求Axum停止；保持World和AsyncRuntime推进。
        进入循环前执行一次app.tick，保留普通启动帧；每轮发现新增Workspace，异步初始化加载和已受理创建须先交接到实体，再按正常关闭清理。
        World阶段逐个Workspace关闭database及ToolTasks的受理门，克隆所有实际工具任务及在途操作等待；不删除Workspace或Agent持久目录。
        ApplicationDraining私有组件区分应用关停与已受理DeleteWorkspace；后者继续由原监督和reply完成，不被应用退出抢占。
        每个Workspace从AsyncRuntimeHandle::spawn启动独立清理，顺序等待已取消的任务finish；无任务错误才等待database.wait_idle，经原oneshot返回database或错误。
        每轮try_recv pending；失败保留ApplicationDraining实体及任务能力返回ComposeError，后续显式调用可重试；不能丢弃已受理清理Future。
        仅pending为空、Workspace实体集合为空、WorkspacePendingWork.is_idle、server.is_stopped且事件队列为空时调用begin_drain；否则异步等待1ms，调用app.fast_forward_tick推进到最近事件帧后继续循环，空队列仍推进普通帧。提交失败通过ComposeError返回。
        停止受理后反复try_join，事件非空时fast_forward_tick，等待期间空闲则异步等待1ms。执行器线程已回收且队列为空才返回服务结果；join错误映射runtime错误。
        调用Workspace探针Closing失效来源，再关闭实际数据库连接；watch收到None后结束，monitor的真实退出由AxumWorkGuard跟踪，不借用World或数据库连接。
        World阶段移除已清理Workspace并notify(Removed)，最终Axum停止等待也覆盖这些monitor guard；正常退出不删除目录。普通退出不发DeleteWorkspace，不删除文件。
        等所有UI、配置、记录、模型监控和客户端prepare worker退出，再等待socket writer及AxumHandle真实停止，最后释放World运行设施。

```

# types

## 类型

公开：
```text
ApplicationOptions：应用装配参数
    data_root: PathBuf
    runner_path: PathBuf
```

私有：
```text
ApplicationParts：安装前材料
    options: ApplicationOptions--规范化数据根及runner路径
    config: config_plugin::ConfigPlugin
    tool_limits: tool_core::ToolExecutionLimits
    inference: inference_plugin::InferencePlugin
    workspace: workspace_plugin::WorkspacePlugin
ApplicationDraining：私有无字段Component
    行为：应用退出受理时挂载；仅标记本应用退出拥有的Workspace收口，与用户DeleteWorkspace的Deleting区分。
```

# error

## 类型

公开：
```text
ComposeError：装配错误--保留失败领域、文件路径及原错误，不输出凭据
    impl Display + std::error::Error
```

# 持有关系

```text
Daemon
├── 进程全局tracing subscriber--Compose初始化，输出至stderr
└── build_app
    ├── ApplicationOptions
    ├── mecs Runtime / AsyncRuntime
    ├── Margatroid AxumPlugin
    │   └── Router集合、AxumHandle及共享退出跟踪
    └── 各领域Plugin
        ├── DtoPlugin--/ws原生handler，自有协议/连接State
        ├── UiPlugin--静态资源handler，直接响应
        └── 各自core--业务状态、专用事件、通道与退出责任

应用退出编排
├── 关闭新受理，通知Axum和Workspace停止
├── 保持World继续处理在途事件和异步任务结果
├── 等待领域真实收口及Axum/升级工作退出
└── 最后释放mecs设施
```
