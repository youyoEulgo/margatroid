本文为共享Client槽位及统一同步入口/监控的实际装配设计；运行进程需使用相应构建。

# 伪代码格式

```text
板块使用一级标题，每行注明文件，仅列出实际模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
Resource写在lib板块；持有关系在文末使用树形图。
行为写在对应接口下，进度、计划及验证记录写入README。
```

# 设计范围

Margatroid使用原生Axum和具名领域事件。网络服务与长期任务由应用管理，mecs仅提供通用运行与异步任务监督。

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
    行为：构造插件、读取启动配置、安装基础设施和业务插件，返回App供宿主启动运行循环。
shutdown_app(app: &mut App) -> Future<Output = Result<(), ComposeError>>
    行为：调用handler::shutdown_application，持续推进World，等待已受理的生产任务与退出清理完成。

```

# handler

## 函数

私有：
```text
prepare(options: &ApplicationOptions) -> Result<ApplicationParts, ComposeError>
    行为：通过ConfigPlugin与InferencePlugin::open读取配置，按数据根构造WorkspacePlugin { root }，准备资源根及runner路径。创建App和安装插件前，调用resolve_tool_limits补齐并校验config的tools预算，预算错误映射到config领域及config.toml路径。任一步失败即返回错误；工作区由单独的启动流程激活。

resolve_tool_limits(config: &FileToolConfig) -> Result<ToolExecutionLimits, ConfigError>
    行为：将lua_vm_memory_limit和task_output_buffer_window分别映射到lua_vm_memory_bytes和cache_bytes，缺省时采用工具领域默认值2GiB和128MiB。显式零值触发错误并报告对应tools字段路径。lua_vm_memory_bytes仅限制工具Lua VM分配器，cache_bytes仅约束任务输出窗口；Rust、外部进程和返回结果容量沿用各自规则。

install_tracing(level: LogLevel, filter: Option<&str>) -> Result<(), String>
    行为：锁定函数内静态INSTALLED: Mutex<Option<(LogLevel, Option<String>)>>，锁中毒时panic。
        已安装时比较level与filter，两者均相同则返回Ok(())，否则返回配置冲突错误。
        首次安装用filter，缺省时用level对应的小写指令；EnvFilter::try_new解析失败则返回错误。
        调用tracing_subscriber::fmt配置compact、stderr和EnvFilter，try_init失败返回错误，仅成功后保存配置。

install(app: &mut App, parts: ApplicationParts) -> Result<(), ComposeError>
    行为：以配置的log_level和log_filter调用install_tracing，失败映射为config领域及数据根下config.toml路径。
        仅按options.resource_root构造address::ResourceRoots并作为Resource插入World。
        创建唯一Clients，只调用一次dto_plugin::sync_bindings(clients.clone())，取得共享AgentUpdateContext衍生的通用绑定包；WorkspaceSyncBinding与任务来源分别持有自己的视图。
        将唯一Clients、WorkspaceUpdateContext、AgentUpdateContext及推理和包装器core定义的ObserverFactory作为Resource插入同一World。DTO plugin持有网络探针和集合绑定状态，其他plugin仅使用core通用入口或装配方注入的回调。
        ClientPlugin和DtoPlugin复用同一Clients Resource；WorkspaceUpdateContext与AgentUpdateContext保存core定义的通用回调，由DTO构造，安装前注入World。
        Tools::new()与ToolTasks::new()分别以空参数构造。绑定包的生命周期回调在Installed时绑定工具和任务。ToolPlugin同时接收tasks通用回调，供Agent以外的对象使用，按集合身份幂等去重。
        领域plugin只调用自身或其他领域core入口。compose组装DTO函数返回的绑定，通过owned回调注入wire编码函数。
        依次安装RuntimePlugin、AsyncRuntimePlugin、AxumPlugin、配置、Client、ToolResource、WrapperResource、Inference、Tool、Storage、LuaRuntime、Mcl、Agent、Workspace、Dto及Ui插件。消息资源由求值器按地址直接读取。
        将已校验Lua预算通过ToolPlugin::with_limits注入工具插件，runner路径通过with_runner_path传入，绑定包tasks回调通过with_task_observer传入。
        HTTP/WebSocket使用原生路由；bind参数交AxumPlugin，ingress由config_core持有并由DTO handler直接校验。
        Client共享槽位统一持有连接身份和sender，World与Axum共享同一Arc，取代ConnState副本。发送源每次按当前Client筛选sender。
        DtoPlugin在build中注册/ws原生Router及自有State；UiPlugin在build中自行注册静态Router，取代Compose手动调用UiPlugin::router和add_http_routes的流程。
        各插件使用AppAxumExt::add_axum_routes提交已完成with_state的Router；所有插件build完成后STARTUP直接通过AsyncRuntimeHandle::spawn运行Axum服务，ECS继续推进。
        handler自行选择直接返回Response、使用专用channel/oneshot或发送领域事件。
        DTO/UI仅将AxumPlugin作为基础设施依赖。业务plugin的领域依赖仅指向core和mecs。
        沿用mecs调度实现及现有metadata。安装时将abort_control_system固定在RuntimePlugin::PRE_UPDATE；mcl_command_system、inference_system和tool_execute_system仅接受UPDATE或POST_UPDATE，PRE_UPDATE及顺序待定的自定义schedule触发安装错误。
        同帧中止先清turn，再取消已受理的推理和仍待return的工具。业务System在执行前校验turn并拦截旧turn事件。
        Workspace仅在初始化schedule扫描目录；Installed探针以实际数据库提交watch取代Workspace YAML监控。创建和删除提交及Workspace状态变化沿各自统一入口更新公共视图。
        Agent Installed绑定组件和工具/任务集合探针；实际UI及存储SourcesInstalled后建立UI、设置和已提交记录的异步监控，SourcesClosing取消并等待真实monitor/worker退出，再退休视图。
        所有跨领域绑定均通过core通用回调或compose注入。
        探针和监控在实际变化后直接投递更新，取代dto_sync_system、WebSocketMessageSend、sync中转通道及活动帧轮询。业务命令、生命周期及中止控制沿用原事件链。
        沿用API目录的sync类别及现有网络事件。仅状态源按版本覆盖，有序记录和chunk逐帧投递。

shutdown_application(app: &mut App) -> Future<Output = Result<(), ComposeError>>--handler私有
    行为：关闭外部新业务受理并请求Axum停止；保持World和AsyncRuntime推进。
        进入循环前执行一次app.tick，保留普通启动帧；每轮发现新增Workspace，异步初始化加载和已受理创建须先交接到实体，再按正常关闭清理。
        World阶段逐个Workspace关闭database及ToolTasks的受理门，克隆并等待所有实际工具任务及在途操作；保留Workspace和Agent持久目录。
        ApplicationDraining私有组件区分应用关停与已受理的DeleteWorkspace；后者继续由原监督和reply完成。
        每个Workspace通过AsyncRuntimeHandle::spawn启动独立清理，顺序等待已取消的任务finish；所有任务成功后才等待database.wait_idle，经原oneshot返回database或错误。
        每轮对pending调用try_recv，持有已受理的清理Future直至完成。失败时保留ApplicationDraining实体及任务能力，返回ComposeError供后续显式重试。
        仅pending为空、Workspace实体集合为空、WorkspacePendingWork.is_idle、server.is_stopped且事件队列为空时调用begin_drain；否则异步等待1ms，调用app.fast_forward_tick推进到最近事件帧后继续循环，空队列仍推进普通帧。提交失败通过ComposeError返回。
        停止受理后反复try_join，队列有事件时调用fast_forward_tick，空闲时异步等待1ms。执行器线程回收且队列为空后返回服务结果；join错误映射到runtime错误。
        调用Workspace探针Closing使来源失效，再关闭数据库连接。monitor独立于World和数据库连接运行，watch收到None后结束，AxumWorkGuard跟踪monitor的实际退出。
        World阶段移除已清理的Workspace并notify(Removed)，Axum停止时等待这些monitor guard释放。普通退出仅清理运行状态，保留目录和文件。
        等所有UI、配置、记录、模型监控和客户端prepare worker退出，再等待socket writer及AxumHandle真实停止，最后释放World运行设施。

```

# types

## 类型

公开：
```text
ApplicationOptions：应用装配参数
    resource_root: PathBuf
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
ApplicationDraining：私有单元结构Component
    行为：应用退出受理时挂载；仅标记本应用退出拥有的Workspace收口，与用户DeleteWorkspace的Deleting区分。
```

# error

## 类型

公开：
```text
ComposeError：装配错误--保留失败领域、文件路径及原错误，输出时隐藏凭据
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
