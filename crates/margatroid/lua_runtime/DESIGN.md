# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，无内容不建空模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
System区分事件、异步结果、提交任务和oneshot回复，使用Rust名称，空项为None。
不写独立逻辑段；持有关系使用树形图。
```

# 板块格式

```text
# lib         core/src/lib.rs；plugin/src/lib.rs  VM通知扩展、公开出口与插件安装
# components  core/src/components.rs  DriverLuaVm组件
# events      core/src/events.rs  VM启停请求及退出通知
# system      plugin/src/system.rs  请求及异步结果路由
# handler     plugin/src/handler.rs；plugin/src/message.rs  VM启停、宿主注入与执行、消息回调安装
# types       plugin/src/types.rs；plugin/src/handler.rs；plugin/src/message.rs  执行上下文、诊断、启停结果及消息userdata
# types pub   core/src/types.rs；core/src/components.rs；core/src/environment.rs；core/src/services.rs；core/src/host.rs；core/src/host/data.rs；core/src/host/diagnostic.rs；core/src/host/files.rs；core/src/host/http.rs；core/src/host/image.rs；core/src/host/process.rs；core/src/host/text.rs  程序、执行环境、服务、宿主接口及各命名空间实现
# error       core/src/error.rs  LuaRuntimeError
```

# lib

## 类型

公开，定义于lua_runtime_core：
```text
WorldLuaRuntimeExt：VM通知扩展，公开trait
    driver_ready(&self, instance: &DriverLuaVmInstance) -> Result<(), LuaRuntimeError>
        行为：核对实例，取出ready发送端并发送Ok(())；已取走返回AlreadyReady。
    driver_wake(&self, instance: &DriverLuaVmInstance) -> Result<(), LuaRuntimeError>
        行为：核对实例，唤醒wake槽位。
    impl WorldLuaRuntimeExt for World
        行为：只访问DriverLuaVm组件。
```

公开，定义于lua_runtime_plugin：
```text
LuaRuntimePlugin：VM执行插件
    schedule: String
    config: LuaRuntimeConfig
    impl Plugin for LuaRuntimePlugin
        build(self, app: &mut App)
            行为：检查运行设施及预算，拒绝重复安装，初始化plugin私有VmThreads资源；依次注册：
                core_plugin::system(stop_driver_lua_vm_system).on::<StopDriverLuaVm>().on::<StopResult>()
                core_plugin::system(start_driver_lua_vm_system).on::<StartDriverLuaVm>().on::<StartResult>()
                core_plugin::system(driver_lua_vm_exit_system).on::<DriverLuaVmExited>()
                core_plugin::system(lookup_driver_turn_system).on::<LookupDriverTurn>()
```

# components

## 类型

公开：
```text
DriverLuaVm：当前VM能力，公开组件
    instance: DriverLuaVmInstance
    wake: Arc<Mutex<DriverWakeSlot>>
    ready: Arc<Mutex<Option<oneshot::Sender<Result<(), LuaRuntimeError>>>>>
    ended: Option<oneshot::Receiver<Result<(), LuaRuntimeError>>>
    cancel: CancellationToken
    impl Component for DriverLuaVm
```

# events

## 类型

公开：
```text
StartDriverLuaVm：启动请求，公开事件
    owner: Entity
    workspace: Entity
    program: LuaProgram
    environment: LuaEnvironment
    reply: Arc<Mutex<Option<oneshot::Sender<Result<DriverLuaVmInstance, LuaRuntimeError>>>>>
    impl Event for StartDriverLuaVm

StopDriverLuaVm：停止请求，公开事件
    instance: DriverLuaVmInstance
    reply: Arc<Mutex<Option<oneshot::Sender<Result<(), LuaRuntimeError>>>>>
    impl Event for StopDriverLuaVm

DriverLuaVmExited：退出通知，公开事件
    instance: DriverLuaVmInstance
    result: Result<(), LuaRuntimeError>
    impl Event for DriverLuaVmExited
```

# system

## 函数

crate公开：
```text
stop_driver_lua_vm_system(world: &mut World)
    处理事件：StopDriverLuaVm
    接收异步结果：StopResult(Result<StopOutput, StopError>)
    提交任务：submit_stop -> stop_vm(StopContext)
    产出事件：None
    任务产出事件：StopResult
    oneshot回复：Result<(), LuaRuntimeError>
    行为：StopDriverLuaVm -> handle_stop_driver_lua_vm；StopResult.0 -> handle_stop_result。

start_driver_lua_vm_system(world: &mut World)
    处理事件：StartDriverLuaVm
    接收异步结果：StartResult(Result<StartOutput, StartError>)
    提交任务：submit_start -> start_vm(StartContext)、VmThread::spawn中的join监督；已退出实例在启动确认后可触发submit_stop
    提交本地任务：run_driver(RunContext) -> LocalFuture
    产出事件：None
    任务产出事件：StartResult、StopDriverLuaVm、StopResult
    本地任务产出事件：DriverLuaVmExited、LookupDriverTurn
    oneshot回复：Result<DriverLuaVmInstance, LuaRuntimeError>
    行为：StartDriverLuaVm -> handle_start_driver_lua_vm；StartResult.0 -> handle_start_result。

driver_lua_vm_exit_system(world: &mut World)
    处理事件：DriverLuaVmExited
    接收异步结果：None
    提交任务：submit_stop -> stop_vm(StopContext)--仅启动已确认且自然退出无人收口时
    产出事件：None
    任务产出事件：StopResult
    oneshot回复：None
    行为：DriverLuaVmExited -> handle_driver_lua_vm_exited。

lookup_driver_turn_system(world: &mut World)
    处理事件：LookupDriverTurn
    接收异步结果、提交任务、产出事件：None
    oneshot回复：Option<String>
    行为：current_instance核对owner和start_id，匹配则读取Agent.turn()；不匹配或无Agent返回None。调用request.reply.send一次，接收者已离开则忽略。
```

# handler

## 函数

```text
-- plugin/src/message.rs
install(lua: &Lua, callbacks: &Table, host: Arc<dyn Host>) -> mlua::Result<()>
    行为：调用install_operations安装异步操作，并将mcl_expression、mcl_effect、message_from_table写入传给Margatroid::enable的回调表。execute_lua在当前实例具备MessageGateway时安装GatewayHost。
        前两者调用Expression::parse、Effect::new；后者要求消息数组，拒绝显式sequence和超过65536条的输入，再反序列化为MessageSequence。
failure(stage: &str, step: Option<usize>, error: Failure) -> Value
    行为：调用core/src/host.rs的message_failure，保留stage、kind、message、retryable及存在的step、request_id和details。
message_failure(stage: &str, step: Option<usize>, kind: &str, message: &str, retryable: bool, details: Option<Value>, request_id: Option<String>) -> Value
    行为：构造错误对象；可选字段有值才写入，不从上游详情推断宿主请求号。
args<const N: usize>(values: MultiValue) -> mlua::Result<[mlua::Value; N]>--严格检查数量
integer(value: mlua::Value) -> mlua::Result<i64>--仅接受整数
bounds(values: MultiValue) -> mlua::Result<(Option<i64>, Option<i64>)>--要求两个整数或nil端点
```

crate公开：
```text
handle_start_driver_lua_vm(world: &mut World, request: StartDriverLuaVm)
    行为：
        认领reply，检查owner、workspace及预算，拒绝已有VM
        owner为调用方分配的Lua执行宿主实体，不能默认视为Agent或Workspace；此嵌入VM入口不参与新的Driver工具启动链，Driver工具在其runner进程内运行。
        运行线程归本次VM，不由Workspace组件持有；日志使用注入回调，不在core引用AgentStorage。
        安装新实例和VM通知组件，submit_start先提交等待StartContext的监督，拒绝则移除组件并回复Closed。VmThread::spawn创建受监督线程；将线程控制存入VmThreads后交付StartContext，交接失败取消实例、回复Closed并请求停止。
        task、workspace、日志、Agent创建等能力均来自LuaServices及宿主回调；本plugin不依赖workspace_core的专属执行线程，不重复创建工具任务。
        受理时只从真实owner.ToolTasks按实际execution_id匹配当前实例，成功则克隆为RunContext.execution_task；无匹配则为None，不因HostKind、Lua参数或owner拥有其他任务就推定任务归属。
        VmThread创建失败撤销本次安装并回复错误，不修改启动事件字段

handle_start_result(world: &mut World, result: Result<StartOutput, StartError>)
    行为：核对实例，通过原reply回复；失败且无退出证明时保留组件。

handle_stop_driver_lua_vm(world: &mut World, request: StopDriverLuaVm)
    行为：认领reply，核对实例并取走原ended；从VmThreads克隆本实例的线程控制，请求cancel、关闭wake并提交stop_vm；重复等待返回StopAlreadyWaiting。

handle_stop_result(world: &mut World, result: Result<StopOutput, StopError>)
    行为：核对实例；成功移除本次VM组件及VmThreads条目；通过原reply回复；失败保留控制能力；不销毁owner或Workspace。

handle_driver_lua_vm_exited(world: &mut World, event: DriverLuaVmExited)
    行为：
        核对实例并报告已完成原始诊断记录的简洁执行错误
        不重复记录入口已捕获的同一Lua异常
        不修改Agent状态；若尚无停止等待者，取出ended并克隆线程控制，直接提交stop_vm自动收口，内部reply=None，不生成公共停止完成事件。
        已有停止等待者时只记录实际退出，不重复取ended；自动收口结果仍由stop_driver_lua_vm_system接收处理。

current_instance(world: &World, instance: &DriverLuaVmInstance) -> bool
    行为：读取instance.owner上的DriverLuaVm，仅组件存在且完整实例相等时返回true。

stop_vm(context: StopContext) -> Future<Output = Result<StopOutput, StopError>>
    行为：等待原ended后调用thread.wait_finished()；Lua、process registry及线程真实退出才返回成功。ended丢失时仍join线程再报告EndNotificationLost，不丢弃线程控制。
```

私有：
```text
submit_start(runtime: &AsyncRuntimeHandle, pending: oneshot::Receiver<StartContext>) -> Result<(), AsyncRuntimeError>
    行为：直接返回runtime.spawn的提交结果。监督等待pending，发送端丢失则退出；收到上下文后tokio::spawn(start_vm(context))并等待JoinHandle。
        成功取得原领域Result；JoinError panic/cancel转CleanupFailed，保留instance及原reply，cancel后发送StopDriverLuaVm并等待清理回复，记录cleanup_completed；发送StartResult。
submit_stop(world: &World, context: StopContext)
    行为：取走thread.drain_stop，通过AsyncRuntimeHandle::spawn直接提交监督，受理后交付StopContext；监督内部tokio::spawn(stop_vm(context))并等待JoinHandle。
        拒绝或交接失败时改由已受理的join监督接收原StopContext；两者都无法接收则回复CleanupFailed，无回复端时记录错误。
        成功取得原领域Result；JoinError panic/cancel时仍等待thread.wait_finished，保留instance及可选原reply并转CleanupFailed；发送StopResult。
start_vm(context: StartContext) -> Future<Output = Result<StartOutput, StartError>>
    行为：等待ready；失败或超时请求cancel，发送StopDriverLuaVm并等待oneshot，返回错误及退出事实。

pub(crate) run_driver(context: RunContext) -> LocalFuture
    行为：沿本次VM线程运行execute_lua，捕获诊断；日志只用宿主注入回调，有实际Agent则沿存储提交，无Agent则tracing，不创建独立日志库。
        执行完成后等待process registry真实cleanup；仅RunContext.execution_task为Some时调用LuaServices.execution_finished，等待本次实际任务的创建交接和子Agent关闭。None时独立VM只关闭自身资源、发ended并join线程，不触及owner的其他任务。Agent清理由公共服务登记的关闭句柄监督完成，不发送StopAgent关闭自身所属任务；独立VM不拥有Agent领域清理逻辑。
        具有实际任务能力时进程清理后通过LuaServices.execution_finished交付执行诊断，等待创建交接、绑定Agent真实停止及日志提交，再完成ended及DriverLuaVmExited；服务清理失败设置cleanup_result/ended错误且不确认task清理完成；尚未交接启动则短任务正常结束确认成功、失败确认原错误。
validate_environment(environment: &LuaEnvironment) -> Result<(), LuaRuntimeError>
    行为：全局名和模块名不得为空或含控制字符；全局名禁止mcl、wait、require、margatroid、arguments、binding、context。
execute_lua(context, environment, logger, processes) -> Future<Output = Result<(), LuaRuntimeError>>
    行为：调用共享create_environment，安装取消hook后复用configuration_globals/load_program；configure返回ToolConfiguration，纯阶段能力未启用。
        从environment.globals取出argument数据，省略时为空对象；另取execution_context或缺省的agent_info对象，三项不能是函数。独立VM未注册工具，configure和execute分别调用entry_arguments(lua, &argument, None)，第二参为nil。
        enable_execution加载同一标准库并恢复保存全局，Margatroid.enable安装相同公共方法；读取execute并异步调用，配置超时同时约束CPU及等待。
        source为实际执行Entity/执行instance，目标由方法显式指定；margatroid.context按来源提供workspace，覆盖project_root/resource_dir/task_id/task_address，不预造Agent，不从Lua副本判定Driver身份。
        公共服务回调通过LuaServices，文件/data/text/process/http沿共享安装器；全程不按HostKind裁剪API。
        创建本次HttpContext并安装http_request回调；HTTP在执行者线程的异步runtime内执行，不经World或业务服务代理。execute_lua返回前close并等待HTTP在途Future释放，之后才能完成VM退出。

```

# types

## 类型

```text
-- plugin/src/message.rs
Failure：重导出mcl_core::MessageFailure
GatewayHost：gateway: MessageGateway、identity: LuaExecutionIdentity
    source() -> MclSource::Entity--使用当前owner、地址及启动实例
    host(action: HostAction)--同一来源、目标与子令牌规则，等待MessageGateway::host
    call(&self, action: MessageAction) -> Computation--固定当前VM的owner、地址及实例，以owner为目标并传入实例取消子令牌。
    impl Host--evaluate提交Evaluate，execute提交Execute，不经文本命令转换。
Computation = BoxFuture<'static, Result<MessageSequence, Failure>>
Host：Send + Sync + 'static
    evaluate(&self, expression: Expression) -> Computation
    host(&self, action: HostAction) -> BoxFuture<'static, Result<HostOutput, Failure>>--未提供实现时报Unavailable
    execute(&self, step: Arc<EffectStep>, input: MessageSequence) -> Computation
Bound<T>(Arc<dyn Host>, T)：为Expression和MessageSequence分别实现UserData；相加要求同一宿主且同类，消息合并上限65536条。
Plan(Effect)：实现UserData的右移组合，调用Effect::then。
Outcome(Result<Bound<MessageSequence>, Value>)：实现UserData的unwrap，重复解包不重复执行。
```

私有：
```text
StartContext：启动等待上下文--instance、ready接收端、cancel、events: RuntimeEventSender、原reply、config
StopContext：停止等待上下文--instance、ended接收端、thread: VmThread、可选原reply；内部自动收口不带业务reply
InstalledRuntime：plugin私有Resource--config: LuaRuntimeConfig
LookupDriverTurn：plugin私有事件，impl Event + Clone
    instance: DriverLuaVmInstance
    reply: async_runtime_plugin::Reply<Option<String>>
DriverLogger：私有诊断上下文--可选storage、LuaServices、真实LuaExecutionIdentity、events: RuntimeEventSender、instance、source_address、origin及待捕获诊断
    append：用Reply::channel()创建回复对，events.send_event(LookupDriverTurn { instance, reply })后等待当前turn，通道断开返回Closed。已有存储沿blocking提交，无存储的普通日志可经execution_log转交，未接收时沿既有tracing输出；故障通过execution_finished完成对应任务诊断。
VmThreads：lua_runtime_plugin私有Resource
    entries: BTreeMap<String, VmThread>--按start_id定位，取用时复核完整owner Entity
VmThread：lua_runtime_plugin私有共享线程控制
    drain_stop: Arc<Mutex<Option<oneshot::Sender<StopContext>>>>--停止提交被拒绝时向join监督交接一次
    joined: watch::Receiver<Option<Result<(), LuaRuntimeError>>>--独立join监督的真实完成结果
    start_settled: Arc<AtomicBool>--启动reply已交接，允许自然退出自动收口
    exited: Arc<AtomicBool>--实际退出通知已抵达
    spawn(context: RunContext, runtime: &AsyncRuntimeHandle) -> Result<Self, LuaRuntimeError>
        行为：先runtime.spawn登记独立join监督，拒绝返回Closed；再创建std::thread，交付JoinHandle成功后放行线程建立当前线程Runtime和LocalSet运行run_driver。交接失败关闭门闩并回收尚未执行Lua的线程。
            监督等待ThreadDone后在blocking worker执行JoinHandle::join，并发布joined最终结果；若drain_stop交付了停止上下文则调用stop_vm并发送StopResult。
    wait_finished(&self) -> Future<Output = Result<(), LuaRuntimeError>>
        行为：克隆joined接收端等待最终结果；多个等待者共享同一真实join结果，等待者取消不取消join监督，World线程不join。
    impl Clone
        行为：共享drain_stop、joined观察与启动/退出标记，不创建新线程。
ThreadDone：plugin私有线程退出guard
    done: watch::Sender<bool>
    impl Drop
        行为：线程执行返回或panic时将done置true，独立join监督随后取得真实线程结果。
RunContext：执行上下文--instance、program、environment、wake、ready发送端存储、ended发送端、cancel、events: RuntimeEventSender、workspace、LuaServices及宿主注入的日志/任务回调
    message_gateway: Option<MessageGateway>--启动时从World克隆
    execution_task: Option<tool_core::ToolTaskHandle>--plugin捕获并校验的本次真实任务能力，不由Lua提供
StartResult(Result<StartOutput, StartError>)：plugin私有具名事件，impl Event + Clone
StopResult(Result<StopOutput, StopError>)：plugin私有具名事件，impl Event + Clone
StartOutput：启动成功载荷--instance、原reply
StartError：启动失败载荷--instance、原reply、LuaRuntimeError、cleanup_completed
StopOutput：停止成功载荷--instance、可选原reply
StopError：停止失败载荷--instance、可选原reply、LuaRuntimeError；线程控制仍留在VmThreads中
```

# types pub

## 类型

公开：
```text

LuaExecutionIdentity
    source: Entity--实际Lua执行实体，独立于任意目标Agent
    workspace: Entity
    address: String
    instance: String
    cancel: CancellationToken
LuaServices：Resource + Clone
    invoke: Arc<dyn Fn(LuaExecutionIdentity, String, Value) -> LuaServiceFuture + Send + Sync>
    行为：公共宿主服务边界，由应用宿主绑定既有World/event能力；工具worker经已有双向管道转发，同源执行环境不按Driver/Tool裁剪方法。
create_environment(definition: HostDefinition, memory_limit: usize) -> mlua::Result<(Lua, AnyUserData)>
    行为：统一TABLE/STRING/MATH/UTF8标准库、Lua allocator预算、readonly Margatroid安装及configure阶段隐藏项。
configuration_globals(lua: &Lua) -> mlua::Result<Vec<(&'static str, Value)>>
    行为：保存并隐藏pcall/xpcall/load/setmetatable/dofile/loadfile/warn，Driver与工具同源加载配置阶段。
enable_execution(lua: &Lua, saved: Vec<(&'static str, Value)>) -> mlua::Result<()>
    行为：两种启动方式共同加载IO/OS/COROUTINE、恢复保存全局并提供package.config。
load_program(lua: &Lua, source: &str, origin: &Path) -> mlua::Result<()>
    行为：同一来源命名规则加载程序一次，供configure/execute两阶段使用。
LuaAgentMonitor：Component（不持VM所有权）
    unlink: Option<Box<dyn FnOnce() + Send + Sync>>
    new(unlink) -> Self
    impl Drop：取出并调用精确解绑动作，Agent旧会话不再接收执行故障；不等待、不取消源VM。
Agent等待能力：由LuaServices转交agent_core::Agent.wake，不在lua_runtime_core重复定义Agent槽位组件
    关闭通知来自Agent关闭句柄，不由Lua对象Drop代替。
    行为：wait(agent)登记一次唤醒，wake取出发送；取消/关闭解除并结束等待，保留未消费唤醒避免注册竞态。

DriverLuaVmInstance：VM实例
    owner: Entity
    start_id: String

LuaProgram：本次程序
    source: String
    origin: PathBuf

LuaEnvironment：注入环境
    globals: BTreeMap<String, LuaBinding>
    modules: BTreeMap<String, LuaBinding>

LuaBinding：绑定，公开枚举
    Value(LuaValue)
    Function(Arc<dyn LuaHostFunction>)

LuaValue：宿主值，公开枚举
    Nil | Boolean(bool) | Integer(i64) | Number(f64) | String(String)
    Array(Vec<LuaValue>) | Object(BTreeMap<String, LuaValue>)

LuaHostFunction：异步宿主接口，公开trait
    call(&self, arguments: Vec<LuaValue>, cancel: CancellationToken) -> HostFuture
        行为：返回异步结果，不借用World。

Margatroid：共享Lua userdata
    context: serde_json::Value--只读宿主执行身份和调用关联快照
    files: 文件操作子对象--read、write、list、info、create_directory、matches
    data: 数据转换子对象--encode、decode、image_prepare及null标记
    text: 文本搜索子对象--search
    process: 子进程子对象--start
    http: HTTP子对象--request，只有execute阶段可调用
    mcl: expression、effect
    message: from_table
    block: create、set、append、insert、remove、clear、move、take、snapshot、snapshots、restore
    config: get、set、delete
    inference: set_model
    turn: start、finish
    agent: create、stop、info、data_dir、creator、get_data、list_data、set_data、delete_data、ready、set_driver_state、notify
    workspace: agents--实时成员
    wait(agent_address: String)--根对象异步方法
    tools: 工具定义子对象--register、import、import_wrapper、set_wrapper
    task: 运行任务子对象--return_result、finish、append_output、replace_output、read_output、list、send、receive、self、wait_closed

HostNamespace：只读子对象
    task_self: Option<AnyUserData>--仅Task持有固定TaskSelf，不接受普通表
    kind: NamespaceKind = Files | Data | Text | Process | Http | Tools | Task | Workspace | Mcl | Block | Config | Inference | Turn | Message | Agent
    callbacks: Arc<Mutex<Option<BTreeMap<String, Function>>>>--execute阶段冻结，不暴露可写表

TaskSelf：无字段userdata，send第三参显式选择实际执行来源
Peer：只读userdata，agent、task_id、execution_id均为String；仅前两个字段可读，Eq比较全部字段
peer_value(lua: &Lua, value: Value) -> mlua::Result<mlua::Value>
    行为：null返回nil，其他必须是字段完整非空且无额外字段的Peer对象，创建userdata。
send_arguments(lua: &Lua, args: MultiValue) -> mlua::Result<Value>
    行为：严格三参；目标为非空id、仅含task_id及可选agent的对象或Peer，Peer另提取expected执行代际；值按data::from_lua转换；来源仅nil或TaskSelf，返回{target,value,with_source,expected}。
peer_arguments(lua: &Lua, method: &str, args: MultiValue) -> mlua::Result<Value>
    行为：creator及delete_data接收非空字符串，wait_closed只接受Peer；get_data和list_data可带仅含agent的选项，set_data接收键值或非空键值表，选项只接受visibility，默认private。
install_peer_operations<F,Fut>(lua: &Lua, callbacks: &Table, call: F) -> mlua::Result<()>
    行为：两种执行环境安装PEER_METHODS异步回调；peer_arguments校验后调用宿主。creator交peer_value；get_data空对象返回nil、有value则转Lua（保留JSON null）；list_data要求字符串数组；其他要求true。

HostDefinition：两种执行环境共用的宿主定义
    kind: HostKind
    context: serde_json::Value--真实宿主上下文

HostKind：执行身份
    Driver | Tool

LuaHostContext字段约定：JSON对象保存真实执行元数据
    kind: Driver | Tool
    agent_info: Option<LuaValue>--按需工具的调用方Agent信息；自动执行尚未创建Agent时缺省
    project_root: Option<PathBuf>--只在当前环境确实提供时存在
    workspace: Option<LuaValue>
    agent_address: Option<String>
    task_id: String--实际执行任务id
    task_address: String--自动执行任务所在完整execution Address，供同Workspace结构化任务引用
    call_id, alias: Option<String>--有模型调用时提供
    owner_task_id: Option<String>
    owner_agent: Option<String>
    resource_dir: Option<PathBuf>--实际Lua资源来源目录
    不公开data_dir或temp_dir；持久目录通过margatroid.agent:data_dir(address)按明确Agent查询

LuaFailureDiagnostic：从类型化Lua错误提取的诊断
    class: LuaFailureClass
    message: String--经过分类的可展示说明
    traceback: Option<String>
    capture(error: &LuaError) -> Self
        行为：
            递归解开Callback、WithContext和嵌套External错误，保存可用traceback
            仅对Lua Runtime或Syntax来源位置进行清理，不改写任意业务或成功文本
    capture_with(error: &LuaError, external_message: Fn(&dyn Error) -> Option<String>) -> Self
        行为：
            允许领域适配器从真实类型化ExternalError取得简洁说明
            调用方在提取前保存error.to_string()作为raw_error，stage和origin由执行上下文补齐

LuaFailureClass：错误分类
    Syntax | Runtime | Callback | External | Memory | Other

entry_arguments(lua: &Lua, argument: &serde_json::Value, binding: Option<&serde_json::Value>) -> mlua::Result<(mlua::Value, mlua::Value)>
    行为：使用data::to_lua分别转换调用参数和已提供的注册绑定；无绑定时第二项为Lua nil。每次构建独立值，不读取或写入宿主上下文。

Margatroid::install(lua: &Lua, definition: HostDefinition) -> Result<AnyUserData, LuaError>
    行为：
        两种运行时复用同一userdata、字段getter和值转换，不在plugin间互相调用
        拒绝非对象以及包含argument、arguments或binding的宿主元数据；强制context.kind匹配宿主身份，getter每次返回独立副本
        files、data、text、process、http、mcl、message、block、config、inference、turn、agent、workspace、tools、task均为不可替换子对象，未enable时方法均明确拒绝
        data.null保留空值身份，根对象不再提供version、arguments或null字段
        不保留旧全局mcl、wait、agent_info、顶层文件编解码方法或tool命名空间作为兼容入口

Margatroid::enable(object: &AnyUserData, callbacks: Table) -> Result<(), LuaError>
    行为：
        选取统一公共方法，冻结为不向Lua公开的私有回调集合
        公共方法按files、data、text、process、http绑定，log、wait和wait_any保留在根对象
        消息、宿主操作及agent/workspace/tools/task对所有Lua执行者同等开放，缺失实际目标或任务能力明确失败
        tools负责登记、导入和包装器选择，task只控制运行任务，不能因owner字段或命名重叠隐式联动
        拒绝重复enable；HostKind只用于来源元数据，不决定能力集合
        每次调用均核对固定身份，不从Lua可写字段推断权限
        无能力或错误身份时返回明确宿主调用错误，不返回nil索引错误
        异步方法先克隆执行句柄并释放userdata借用，再await

margatroid:log(level: String, message: String, details: Option<LuaValue>) -> Future<Output = ()>
    行为：
        校验等级和可表达的附加数据；通过日志回调补齐当前Agent、执行身份、来源、实例和可用关联
        Driver回合关联在调用时由宿主取得，空闲时为None，不把启动时的turn缓存为全VM关联
        Tool回合与调用关联取已受理请求的固定材料
        Driver回调使用owned AgentStorage并spawn_blocking调用append_agent_log，等待真实写入完成
        Tool回调通过私有worker协议请求宿主写入同一张agent_logs并等待确认
        共享绑定只调用传入回调，不引用storage_core或私有工具协议类型
        脚本不能指定或覆盖可信关联；不追加历史、不触发推理、不结束回合
        失败返回写入错误，不递归log；工具configure阶段不开放该IO方法

margatroid.data:image_prepare(bytes: LuaString, options?: ImagePrepareOptions) -> ImagePreview
    行为：execute阶段开放的纯数据同步转换，共享data::install自动向嵌入VM与工具worker提供data_image_prepare回调，不调用外部进程、不写临时文件。
        Rust image库按实际内容识别PNG/JPEG/GIF/WebP，完整解码首帧；腐坏或不支持格式明确失败，不只检查magic伪装成功。
        以max_dimension限制最长边、维持长宽比至像素取整，小图不放大；存在非不透明像素时用lossless WebP保留alpha，其余转JPEG。
        JPEG先用quality，再依次min(quality,70)、min(quality,60)，当前尺寸首个符合target_bytes的输出成功；WebP不应用JPEG质量。
        仍超目标时根据目标与实际编码体积比例缩小最长边，再从原图等比重采样，重复编码；最小1x1仍无法达到目标则明确失败。
        原始字节不变，错误不返回损坏或超目标预览；选项只有显式格式/整数范围，不额外添加预览尺寸或体积硬quota。解码器本身的可分配内存及格式有效性检查照常。
ImagePrepareOptions：Lua选项表，由core/src/host/image.rs的私有类型Options解析
    max_dimension: u32--默认1280，正整数
    target_bytes: usize--默认307200，正整数
    quality: u8--默认80，1..=100
ImagePreview：Lua返回对象
    data: LuaString--实际预览字节
    media_type: String--image/jpeg或image/webp
    width: u32
    height: u32
    original_width: u32
    original_height: u32
    original_bytes: usize
    行为：实际编码字节数由#data取得；不带供应商、file_id或持久化身份。

margatroid.http:request(options: HttpRequestOptions) -> Future<HttpResponse>
    行为：绑定core/src/host/http.rs的共享安装器，回调名http_request；先取得执行能力并释放userdata借用，再校验请求、认领在途槽位并异步执行。
        只在execute阶段开放；Driver工具worker与独立嵌入VM使用同一实现，HttpContext属于实际执行者，不能通过Lua伪造或切换。
        不读取Agent配置、API Key或环境凭据，不添加厂商参数、鉴权或固定地址；上层工具自行从真实调用Agent配置读取并构造请求。
        返回2xx至5xx等所有有效HTTP最终响应，状态码失败不是传输错误；3xx也原样返回，不自动跳转。HEAD返回空body。
        请求、读响应和取消均不持World或阻塞VM线程；无后台脱离执行的HTTP任务、无进度事件、无自动历史或任务输出写入。

install_http(lua: &Lua, context: HttpContext) -> Result<Function, LuaError>
    行为：共享安装器返回异步http_request回调，严格解析Lua表和原始Lua字符串；不经serde_json转换body，不依赖业务core或外部curl。
HttpContext::request(&self, options: HttpRequestOptions) -> Future<Result<HttpResponse, HttpError>>
    行为：拒绝已关闭执行；最多8个并发请求，超过立即Busy，不创建无限等待队列。认领槽位后建立RAII guard，所有返回、取消、panic释放槽位并通知idle。
        每次发送前校验绝对http/https URL、host及端口，拒绝userinfo、fragment及其他scheme；保留query而不写日志，不猜测厂商。允许目标地址范围仍受实际执行者的OS网络权限约束，不绕过沙箱。
        TLS正常验证系统信任根，不能通过options关闭；Client关闭自动redirect、retry、cookie持久化和环境proxy，不自动携带Basic认证；不调用shell或外部程序。
        校验method及headers后设置显式正文；Content-Length由实际字节数计算，拒绝调用者设置Host、Content-Length、Transfer-Encoding、Connection、Upgrade、Proxy-Authorization等传输/代理控制头。
        header name严格HTTP token、value拒绝CR/LF/NUL；请求headers总计最多64KiB、最多128项，超过在发送前失败。响应header限制相同，名称规范化小写并保留重复项和实际值字节。
        超时覆盖DNS、连接、TLS、发送、响应头和完整body；有效deadline取request timeout、执行整体deadline及执行cancel三者最早者，connect至多10秒且不延长总deadline。
        响应Content-Length提前超过上限可立即失败；实际按分片累积并检查字节上限，不靠Content-Length证明大小，不截断后冒充完整响应。
        不请求或自动解压gzip/br/deflate/zstd，默认Accept-Encoding: identity；若调用方显式要求压缩，返回原始压缩字节，由工具自行解码。协议重组去掉chunk framing，不更改实体正文。
        取消/超时立即丢弃当前reqwest请求或body流并停止本地读取，释放响应和槽位；不等待远端业务回滚，也不声称远端未执行副作用。默认不重试任何方法。
HttpContext::close_and_wait(&self) -> Future<Output = ()>
    行为：关闭受理并cancel本次上下文，等active计数归零。调用Future被wait_any淘汰时由Drop释放请求流，不留下后台HTTP；整体执行退出先完成此收口再发退出确认。

```

```text
-- plugin/src/message.rs在提供MessageGateway时安装的Lua接口
margatroid.mcl:expression(text: String) -> Expression
    行为：只构造消息表达式。引用和组合均为Expression，不将字符串自动当作已求值消息。
margatroid.mcl:effect(name: String, options?: Table) -> Effect
    行为：仅构造inference或toolcall；前者选项为turn、tag，后者为turn；选项不持有可变Lua表引用。
Expression
    同类相加、索引、slice(start, end) -> Expression
    eval() -> Result--等待宿主完成本次求值，保留返回序列的惰性引用；不能run或直接访问消息内容
Effect
    右移组合(Effect) -> Effect--按书写顺序连接行为，不执行；无run方法
MessageSequence
    同类相加、索引、slice(start, end) -> MessageSequence
    run(effect: Effect) -> Result--只接受一个行为，等待宿主执行；无eval方法
    len() -> Integer--实际条数
    empty() -> Boolean--条数是否为零
    len、empty、拼接、索引和切片不物化。以下属性和to_table在VM或worker宿主中await spawn_blocking，has_*调用try_any，to_table调用export_json，单条属性调用materialize；属性失败直接抛Lua错误。
    has_tool_calls()、has_reasoning()、has_data() -> Boolean--只检查物化结果
    kind()、content()、tag()--message_property!只读取单条对应字段，kind为system/user/assistant/tool_call，缺失字段返回nil
    stop_reason()、usage()--只接受单条Assistant，其他形状报告调用错误
    to_table() -> Result--逐批物化并移交扩展，组装完整JSON数组；worker仅此转换显式传回完整数组，其他操作继续使用会话句柄或属性值。
    table_outcome(lua, result) -> AnyUserData--共享TableOutcome保存success，数组或stage=to_table的错误表放入Lua user_value，修改数组不改变原MessageSequence。
Result
    unwrap() -> (MessageSequence或Table, nil) | (nil, Error)--唯一公开方法，无run、隐式解包或自动传播
调用边界
    构造、组合和方法调用严格检查接收者、实参数量与类型；不忽略多余参数，不隐式混合MessageSequence与Expression。
    构造语法错误和接口误用报告Lua错误；eval和run受理及执行失败经Result交付。
    Rust侧结果、管道中间值及传入下一次run的消息均不经Lua Table往返。
    宿主以Arc身份区分，eval调用Host::evaluate，run通过Effect::run逐步调用Host::execute；等待前释放userdata借用。
    宿主message:from_table显式校验并构造MessageSequence。
-- 实际Host分别绑定真实来源和目标代际；Block写入仅接收MessageSequence，不隐式求值、不自动转换Table。
```

```text
-- 现行接口
namespace_methods()--连接NAMESPACE_METHODS与OPERATIONS，供方法注册、接收者检查与回调冻结。
args、integer、bounds--两种消息实现共用定长参数、整数索引、可空切片边界检查；message_failure统一构造错误对象。
HostOperation--可序列化的小参数枚举；各变体对应上列block/config/inference/turn操作和tools导入、选择及agent就绪、状态、通知，不含消息、来源或目标。
install_operations(lua, callbacks, call)--按OPERATIONS注册异步回调。operation严格解析参数，分离可选消息userdata；返回(value,nil)或(nil,error)。参数错误为InvalidArguments。
    block.create仅一个字符串或从1开始连续的字符串数组，检查全部键值和长度，不强制转换数字；按序构造HostOperation::Create(Vec<String>)，经decode_host_action!交付Create{blocks}；snapshot无参、nil或字符串→Snapshot{name: Option<String>}；snapshots无参→Snapshots；restore仅一个非负整数→Restore{id: u64}。
    agent.set_driver_state仅一个table或nil→SetDriverState(Option<Value>)；notify仅一个JSON对象→Notify(Value)；两者成功返回(true,nil)。set_model要求对象；set_wrapper接受字符串或nil。
    Driver要求Bound<MessageSequence>与目标Arc相同；decode_host_action!匹配操作与可选消息，复核状态为数组、对象或无值且通知为对象，构造HostAction后调用Host::host。
    HostOutput::Message重新绑定同一宿主；host_value将空值转true，其他值由data::to_lua转换。失败保留kind、message、retryable和可选details，stage为host。
margatroid.agent:stop(target: String) -> Future<Value>
    行为：同工具bin公共注入服务，不走MCL，提交原StopAgent并外部监督，不拥有或终止创建者VM。
margatroid.agent:create({node_name: Option<String>, alias: Option<String>, project_root: String, config_path: String, ui_path: String}) -> Future<Value>
    行为：Lua绑定只把参数交给LuaServices，真实实现由tool_plugin注入；执行上下文固定Driver实际路径、原arguments、Workspace、parent与task_id。
        公共服务按Tool设计检查节点归属、准备文件、连接存储、登记记录，再发送携带已连接句柄的StartAgent等待原reply；创建的Agent绑定真实创建任务，Lua Future取消不丢失创建监督。
margatroid:wait(agent_address: String) -> Future<()>
    行为：公共服务取得目标Agent.wake并调用agent_core::AgentWakeSlot::wait，唤醒和取消只操作相同等待代号；初次等待交接自动执行启动，Agent.ready不拥有VM。
margatroid.task:list() -> Future<Value>
    行为：共享namespace将严格无参调用映射task_list，执行阶段才启用。插件通过既有LuaServices或工具worker Host回调转交当前Agent的ToolTasks::list_returned，纯值数组返回，不触及任务缓存及cursor。

HostNamespace::callback(name: &str) -> Result<Function, LuaError>
    行为：
        根据命名空间和固定执行身份查找冻结的回调，具体共享方法签名见Tool设计
        所有公共namespace共享可用方法，执行阶段确认后按宿主能力调用
        文件、数据、文本、进程、HTTP和日志沿真实执行环境的权限和阶段启用
        缺失能力或错误namespace明确失败，TaskHandle和取消归属由宿主真实注入

HttpRequestOptions：core/src/host/http.rs共享Lua HTTP请求值，不是网络DTO或新的ECS事件
    url: String--必填绝对http/https URL
    method: String--可选，默认GET；只接受GET、HEAD、POST、PUT、PATCH、DELETE、OPTIONS大写值
    headers: Vec<HttpHeader>--可选，默认[]；严格连续Lua数组
    body: Option<Vec<u8>>--可选原始Lua字节字符串；省略为无正文，空字符串为零字节正文；GET/HEAD禁止提供body
    timeout_ms: u64--可选默认30000；1..=120000，不能越过执行整体deadline
    max_response_bytes: usize--可选默认8MiB，1..=16MiB；请求body固定最多8MiB
    行为：未知字段、非法类型、null冒充省略、稀疏/混合数组均拒绝；options不能指定TLS/proxy/redirect/retry配置。
HttpHeader
    name: String
    value: Vec<u8>--Lua原始字符串，敏感值只存在本次请求，不自动记录
HttpResponse
    status: u16
    headers: Vec<HttpHeader>--Lua连续数组，重复header不丢失
    body: Vec<u8>--完整响应实体的Lua字节字符串，不自动JSON解析、不自动base64
HttpContext：每个执行实例创建一个，共享安装器使用，非World Resource
    client: reqwest::Client--rustls跨平台TLS，池只在本次执行生命周期内复用
    cancel: CancellationToken--本次执行cancel的child，不可反向取消父执行
    deadline: Option<Instant>
    shared: Arc<Shared>
    new(cancel: CancellationToken, deadline: Option<Instant>) -> Result<Self, HttpError>
    行为：只依赖通用HTTP与异步库，无Agent/Workspace/Tool业务类型；被工具worker及lua_runtime_plugin各自安装，不互相依赖plugin。
Shared：HTTP模块私有
    admission: Mutex<Admission>
    idle: Notify
Admission
    accepting: bool
    active: usize
RequestGuard(Arc<Shared>)：私有RAII在途计数凭证
    Drop：释放active并唤醒idle；不spawn异步收尾。
HttpError：共享类型化错误，不在全局保存响应或认证材料
    kind: InvalidRequest | Busy | Closed | Cancelled | Timeout | Transport | ResponseTooLarge | HeadersTooLarge
    message: &'static str--固定分类说明，原始reqwest错误不直接展示，避免URL query或凭据进入日志
    行为：用mlua ExternalError传播，Lua可pcall处理；未处理沿现有宿主故障链。HTTP状态码本身不抛此错误，不自动打印body或headers。

HostFuture：公开类型别名
    Pin<Box<dyn Future<Output = Result<LuaValue, LuaRuntimeError>> + Send>>

DriverWakeSlot：等待槽位
    sender: Option<oneshot::Sender<()>>
    pending_wake: bool
    waiting: bool
    closed: bool
    wait(slot: Arc<Mutex<Self>>) -> Future<Output = Result<(), LuaRuntimeError>>
        行为：短锁消费提前wake或建立等待；await前释放锁；拒绝并发wait。
    wake(&mut self) -> Result<(), LuaRuntimeError>
        行为：有sender则通知，否则锁存一次wake。
    close(&mut self)
        行为：关闭槽位并释放sender。

LuaRuntimeConfig：执行预算
    max_source_bytes: usize
    max_memory_bytes: usize
    instruction_check_interval: u32
    startup_timeout: Option<Duration>
NamespaceKind::Workspace
    name: "workspace"
    agents()--异步，只在执行能力安装后提供，工具端经RunnerFrame::WorkspaceAgents请求实时成员
margatroid.agent:info(address: String) -> Future<Output = Value>
    行为：执行阶段通过公共agent_info服务取得同Workspace目标Agent的一次实时快照；参数为完整Agent地址，工具worker及独立VM使用同一服务，具体读取由tool plugin组合领域组件。
    返回：address、workspace、parent、task_id、project_root、state、turn；inference为实际激活参数或null，model为当前路由公共信息或null；tools包含描述和schema值及script_path，wrappers为alias/path数组，wrapper与data_dir可为null。
margatroid.agent:data_dir(address: String) -> Future<Output = String>
    行为：必须提供实际Agent完整Address，通过公共agent_data_dir服务按确切执行身份和同Workspace边界查询AgentStorage::data_dir；不创建目录，不读取配置正文，不公开临时目录。
margatroid.context.workspace
    address: String
    alias: String
    project_root: PathBuf
    行为：运行环境注入所属Workspace固定身份；不注入会过期的成员快照，不暴露Entity或VM实例。
task:receive()--独立VM由LuaServices取{value,source}，将data::to_lua和peer_value结果作为两个返回值；worker从输入帧取得对应二元组。
工具task.read_output/send/finish
    目标：TaskReference { agent: Option<String>, task_id: String }
    行为：字符串仍作为当前Agent任务id的便捷输入；结构化目标支持同Workspace其他Agent，后端每次校验实际实例。


```

# error

## 类型

公开：
```text
LuaRuntimeError：VM错误
    kind: LuaRuntimeErrorKind
    description: String
    impl Clone + Display + std::error::Error

LuaRuntimeErrorKind：错误类别，公开枚举，Clone
    InvalidRequest | InstanceNotFound | InstanceMismatch | AlreadyReady
    SourceTooLarge | EnvironmentFailed | CompileFailed | ExecutionFailed
    StartupTimeout | Cancelled | CleanupFailed | StopAlreadyWaiting
    EndNotificationLost | AlreadyWaiting | Closed

```

# 持有关系

```text
工具Driver调用
└── ToolTask监督 → runner子进程内Lua VM
    ├── 宿主执行上下文；独立的调用参数与注册绑定副本
    ├── 公共LuaServices → tool_plugin注入的宿主实现
    └── 创建的Agent → 任务的异步子关闭能力

独立嵌入VM调用
└── Lua执行宿主Entity → DriverLuaVm
    ├── 实例、通知及取消能力
    └── VmThread → run_driver及当前线程Runtime/LocalSet

mecs全局异步设施（spawn提交Output=() Future并返回Result，Reply提供一次性类型化回复）
├── submit_start监督Future → Tokio JoinHandle → start_vm(StartContext) → StartResult
├── VmThread::spawn监督Future → 真实join → 发布joined；停止提交拒绝时继续stop_vm → StopResult
└── submit_stop监督Future → Tokio JoinHandle → stop_vm(StopContext) → StopResult
```
