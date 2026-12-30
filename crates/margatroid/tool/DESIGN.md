# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，仅列出有内容的模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
System分别列出事件、闭包结果、提交闭包和oneshot回复，使用Rust名称，空项为None。
逻辑写在对应函数或方法的行为中；持有关系使用树形图。
方法使用下列层级；--仅承载简短说明，执行逻辑写入行为。
method(args) -> xxx
    行为：
        xxx
```

# 板块定义

```text
# lib         core/src/lib.rs；plugin/src/lib.rs；plugin/src/bin/tool_runner.rs  校验入口、插件安装与独立runner进程入口
# components  core/src/components.rs；core/src/execution.rs  ToolTasks与LuaExecutionTask
# events      core/src/events.rs  ToolExecuteRequest
# system      plugin/src/system.rs；plugin/src/handler.rs；plugin/src/services.rs  工具请求、宿主请求及服务事件路由
# handler     plugin/src/handler.rs；plugin/src/handler/diagnostics.rs；plugin/src/services.rs；plugin/src/message.rs；core/src/sync.rs  执行监督、诊断、消息会话、宿主服务和任务更新
# types       plugin/src/types.rs；plugin/src/handler.rs；plugin/src/services.rs；plugin/src/message.rs；core/src/execution.rs；core/src/types.rs  执行上下文、消息凭证、runner协议与服务绑定
# types pub   core/src/types.rs；core/src/lifetime.rs；core/src/sync.rs；core/src/components.rs  工具调用、结果、任务生命周期与同步观察
# error       core/src/error.rs  ToolError
```

# lib

## 函数

公开，定义于tool_core：
```text
parse_tool_result(value: &serde_json::Value) -> Result<ToolExecuteResponse, ToolError>
    行为：
        字符串原样作为文本，其他值序列化为content；
        识别ok/content/images结果信封；
        校验结果信封、图片编码与格式；接受任意数量和字节大小的图片，结果仅使用工具领域类型。
```

## 类型

公开，定义于tool_plugin：
```text
ToolPlugin：工具执行插件
    schedule: String
    runner_path: PathBuf
    limits: ToolExecutionLimits
    observe_tasks: Option<Arc<dyn Fn(Entity, String, &tool_core::ToolTasks) + Send + Sync>>--装配方注入回调并负责对接dto_plugin
    with_task_observer(self, observe: Arc<dyn Fn(Entity, String, &tool_core::ToolTasks) + Send + Sync>) -> Self
        行为：plugin只保存装配方提供的通用集合绑定回调。
    impl Plugin for ToolPlugin
        build(self, app: &mut App)
            行为：
                require 执行设施可用、预算有效、首次安装
                require schedule in [RuntimePlugin::UPDATE, RuntimePlugin::POST_UPDATE]
                services::install(app)
                install system(tool_execute_system).on::<ToolExecuteRequest>()

TaskObserverBinder = Arc<dyn Fn(Entity, String, &tool_core::ToolTasks) + Send + Sync>
ToolRuntime(Arc<RuntimeEventSender>)：plugin私有Resource
    行为：插件安装时保存独立于schedule的World事件发送器；owned执行材料只持Weak。

```

# components

## 类型

公开：
```text
ToolTasks：通用工具任务句柄集合，tool_core公开组件
    shared: Arc<TaskSetShared>--唯一集合及版本，内部可变字段私有
    updates: TaskUpdateContext--更新能力只绑定集合，独立于Entity、地址和客户端
    new() -> Self
        行为：仅创建accepting=true的空TaskSetShared及其TaskUpdateContext；owner、address、TaskObserverBinder、组件挂载与网络同步来源由外部按需配置。
    close_admission(&self)
        行为：在与register共用的短锁内置accepting=false；后续Path/Registered登记返回错误，已登记任务继续清理。
    is_accepting(&self) -> bool
        行为：仅读取受理门，适用于各类Entity。
    update_context(&self) -> TaskUpdateContext
    snapshot_source(&self) -> Arc<dyn Fn() -> Option<(u64, Vec<ToolTaskSnapshot>)> + Send + Sync>
        行为：返回只捕获集合Weak的读取闭包，在同一更新门读取版本及完整快照；集合释放后返回None。
    observe(&self, changed: TaskChangeObserver, retired: TaskRetireObserver)
        行为：登记集合变更及释放回调；观察者可选，集合操作独立于客户端类型及观察者登记状态。
    register(&self, id: String, handle: ToolTaskHandle) -> Result<(), ToolError>
        行为：调用update_task登记，在集合短锁内检查accepting、task_id唯一性及更新身份归属。受理门关闭时登记失败；仅登记成功后启动监督任务。
    cancel(&self, id: &str) -> Result<(), ToolError>
        行为：
            向对应句柄请求取消，保留监督任务和句柄直到清理完成。
    list(&self) -> Vec<(String, ToolTaskHandle)>
        行为：
            return entries中的活任务句柄克隆
    list_returned(&self) -> Vec<TaskListEntry>
        行为：在集合更新门内按entries的task_id排序调用handle.list_entry；仅返回returned且cleanup_complete=false的任务摘要。output保持原位，发布、消费与清理各自独立。
    snapshot(&self) -> Vec<ToolTaskSnapshot>
        行为：在TaskSetShared更新门内取得当前完整活跃集合，按task_id稳定排序；快照版本与该次读取一致。
            每项包含完整保留窗口；快照与read各自独立，cursor、replaced、reply及取消和finish状态保持原值。
            同一集合的更新门串行化所有可观察更新；编码、投递与IO等待均在锁外执行。
    read(&self, id: &str) -> Result<TaskReadResult, ToolError>
        行为：
            取得集合中的存活任务后，在同一短锁内读取output[cursor..]，直接拼接相邻字符串，其余值保持原值与顺序；
            读取活任务error，将cursor推进至当前末尾，返回并清除replaced标记。
    send(&self, id: &str, value: serde_json::Value) -> Result<(), ToolError>
        行为：
            向目标Lua输入通道投递一个值；
            目标已finish返回TaskMissing；
            通道关闭或已满时返回错误；成功仅表示入队。
    finish(&self, id: &str) -> Future<Output = Result<(), ToolError>>
        行为：
            request cancel(id)
            await Lua、进程及后代、管道、临时资源真实清理
            success: 调用update_task执行真实CompleteCleanup移除并释放缓存，随后返回Ok(())
            failure: return error; retain supervision
    abort_unreturned(&self, turn: &str) -> 工具中止交接结果
        行为：
            for handle in entries where handle.turn == Some(turn):
                atomic if !handle.returned:
                    reply 原call_id/alias的中止结果
                    通过update_task执行AbortReturn，原子更新returned
                    请求该句柄取消
                    同步触发取消，清理异步进行
    impl Clone for ToolTasks
        行为：
            克隆句柄共享同一集合，生命周期独立于World借用。
    impl Component for ToolTasks
```

# events

## 类型

公开：
```text
ToolExecuteRequest：单次工具请求，公开事件枚举
    Registered
        id: String
        agent: Entity
        turn: Option<String>--显式回合关联
        alias: String--工具集合中的注册别名
        call_id: String
        arguments: serde_json::Value
        reply: Arc<Mutex<Option<oneshot::Sender<Result<ToolExecuteResponse, ToolError>>>>>
    Path
        initiator: Entity--发起者，只要求实体存在并挂载ToolTasks
        path: PathBuf--实际工具入口文件路径
        arguments: serde_json::Value
        reply: Arc<Mutex<Option<oneshot::Sender<Result<ToolExecuteResponse, ToolError>>>>>
    impl Event for ToolExecuteRequest
```

# system

## 函数

crate公开：
```text
tool_execute_system(world: &mut World)
    处理事件：ToolExecuteRequest
    接收闭包结果：None
    提交闭包：None
    产出事件：None
    oneshot回复：Result<ToolExecuteResponse, ToolError>
    行为：
        在中止schedule之后执行；
        克隆本帧ToolExecuteRequest，逐个调用handle_tool_execute。
        Registered变体逐请求复检原Agent身份、回合及权限；Path变体仅要求initiator实体存在并拥有ToolTasks，Agent、Tools和AgentStorage均可选。

install_host_requests(app: &mut App)（plugin/src/handler.rs）
    行为：在PRE_UPDATE注册host_requests，声明HostEvent与CleanupToolTask。
host_requests(world: &mut World)
    处理事件：HostEvent(Mutex<Option<HostRequest>>)、CleanupToolTask
    接收闭包结果：None
    提交闭包：None
    产出事件：注册作用域释放时发送HostEvent::Revoke对应请求
    oneshot回复：ToolReply<T> = Reply<Result<T, ToolError>>
    行为：顺序取走HostRequest，处理Check、Register、Revoke、Revoked、Agents、Target、Read、Send、Services、Message、Logs。Message调用resolve_services再交message_route。
        Caller携带实体、任务ID与实际句柄；逐次调用核对身份，注册与撤销使用同一队列。随后提交CleanupToolTask::supervise，提交失败时回复CleanupFailed。
host_request<T: Send + 'static>(sender: &Weak<RuntimeEventSender>, build: impl FnOnce(ToolReply<T>) -> HostRequest) -> Future<Output=Result<T, ToolError>>
    行为：创建Reply通道，就地构造并发送具名请求，释放sender后等待结果；来源或回复丢失报CleanupFailed。

service_system(world: &mut World)（plugin/src/services.rs）
    处理事件：ServiceEvent
    接收闭包结果：None
    提交闭包：None
    产出事件：按请求发送agent_core::StopAgent、agent_core::StartAgent
    oneshot回复：Result<T, LuaRuntimeError>，T由ServiceRequest变体确定
    行为：PRE_UPDATE按event_reader顺序访问每个事件的Mutex<Option<_>>，仅在值为Some时取走请求。
        释放锁后按变体调用对应handle_*，将结果交给reply；等待者退出后仍执行处理，业务回复由系统外部等待。
```

# handler

## 函数

crate公开：
```text
handle_tool_execute(world: &mut World, request: ToolExecuteRequest)
    行为：
        按变体分派，认领该变体的原reply。
        Path变体核对完整initiator及ToolTasks受理门，生成实际task_id/execution_id。同步登记ToolTaskHandle，仅登记成功后提交启动Future并启动VM。
            从实际initiator的Workspace或Agent组件取得所属Workspace及工作根。仅有ToolTasks的对象也可执行独立于工作根的通用工具；Agent、Execution和AgentStorage均可选。目录相关方法在所需能力缺失时报错。
            宿主ToolExecutionContext固定规范tool_path及原始arguments，worker负责读取和运行。修改参数副本或Lua context时，宿主材料保持原值。
            仅当实际Address和observe_tasks齐备时，登记后为该集合绑定公共来源。通用执行对象仅使用自身已有的网络地址。
            工具监督独占原reply，在内部生成task_id及call_id；Path结果call_id为实际task_id，alias为工具路径，请求字段保持原样。
            创建Agent前使用发起方的有效AgentStorage；存储缺失时按实际级别输出tracing。创建成功后仅按执行绑定选择目标。
        Registered变体核对Agent完整Entity、实际Agent.instance、调用身份与权限、取消状态及任务受理组件；Closing时返回错误。
        turn=None为自由调用，Starting/Running可受理；省略turn时保持None，独立于当前Agent和调用者的turn。初始化工具可直接使用自由调用。
        turn=Some(id)要求id长度大于零、Agent为Running且当前有效turn等于id。校验失败时在登记任务、启动闭包或进程前直接返回中止工具结果，保留call_id/alias。
        Registered变体entry = Tools.get(request.alias) or return 对应工具错误
        使用entry.input_schema校验arguments
        按entry.script_path读取实际脚本执行；
        owner_task_id属于宿主上下文，binding作为RunnerRequest的独立注册绑定传递
        Registered变体从SelectedWrapper及Wrappers取得可选脚本入口；Path仅使用发起者已有的包装器脚本，组件缺失时按原进程权限直接启动worker。
        宿主独占context标记的设置权，模型参数单独传递
        固定本次工具、脚本路径和目录参数，准备owned执行材料，在await前释放World借用。
        受理后ToolTask独立持有执行材料；删除Tools记录后，已受理任务继续运行。
        在plugin构造独立cleanup异步锁、cleanup_proven及TaskFinish回调，从ToolTasks.updates衍生同一来源的ToolTaskHandle，经统一Register入口登记，再把该能力克隆交给工作任务；
        构造ToolLaunchGuard::new(context)，从World取得AsyncRuntimeHandle并spawn(launch_tool(launch))。运行时缺失、提交失败或Future在交接前被丢弃时由guard析构收口，提交失败另记tracing错误。
        每次提交都从World获取执行器Handle。
```

私有：
```text
update_task<R>(context: &TaskUpdateContext, change: impl FnOnce() -> Result<(R, bool), ToolError>) -> Result<R, ToolError>
    行为：取得必需的context.gate，在同一更新门内修改。仅当修改成功且可观察状态实际变化时返回changed=true并发布。
        在同一门内递增revision，释放门后调用已登记的通用变更回调；plugin绑定的回调负责客户端投递。
    生产唯一写能力由ToolTaskHandle/ToolTasks方法构造具体闭包，内部可变字段保持私有；网络准备只持Weak集合，读取完整快照时取得同一更新门。

launch_tool(launch: ToolLaunchGuard) -> Future<Output = ()>
    行为：
        guard留在catch_unwind外，使用AssertUnwindSafe包装借用guard调用handoff_tool的闭包。
        成功置armed=false；返回错误直接调用launch.fail，panic转SubmitFailed后调用launch.fail。

handoff_tool(launch: &ToolLaunchGuard) -> Result<(), ToolError>
    行为：
        克隆slot，tokio::spawn监督任务等待私有start oneshot；接收失败直接退出，成功则取出slot中的context并在存在时await supervise_tool(context)。
        先把真实JoinHandle通过attach_task交给已登记的ToolTaskHandle，失败原样返回；再发送start，接收端已关闭则返回SubmitFailed。

supervise_tool(context: ToolExecutionContext) -> Future<Output = ()>
    行为：
        blocking worker读取程序；Registered变体使用受理时固定的ToolEntry及Schema，Path变体独立于Tools记录，直接按main.lua入口读取同目录description.md、input.schema.json及脚本；
        wrapper_resource_core::read_wrapper读取并校验包装器脚本，取得规范入口路径。
        校验arguments与本入口的有效schema，后端策略由资源脚本处理；
        检查本任务取消状态后启动run_runner，动态入口只用本入口schema。宿主快照包含owner_task_id及resource_dir；两个入口分别经entry_arguments构造本次调用参数和注册绑定，身份仅取自宿主。
        接收runner的Return时通过共享句柄的原子return裁决交付结果，runner继续运行；
        中止、错误与正常Return共用唯一回复端，回复状态仅保存在共享句柄内；
        缓存写入、覆盖、正常/强制Return、错误及清理移除均调用update_task；任务输入与脚本read只保留各自原语义。
        自然退出/finish/到期/中止:
            TaskScope.close取出并调用工具注册撤销句柄；各动作排入World按alias及RegistrationId注销
            先等待所有已受理agent_create的创建交接完成，再调用ToolTaskHandle.finish_children()等待子Agent实际关闭。子关闭仅作用于子Agent，独立于StopAgent和父任务finish。
            注销与其他已受理ToolTask独立执行；cleanup_owner等待同一World发送器上的后续屏障，确认之前撤销操作已处理
            仍在等待return时交付对应失败结果
            await VM、runner、后代、管道、临时文件真实清理
            调用统一CompleteCleanup入口移除本任务并释放缓存，触发通用集合变更回调
        已回复调用保留首次交付结果；
        后台异常记录于对应任务error，等待回复的调用按实际错误完成。
        清理失败及时交付CleanupFailed；
        任务保持清理中，保留本次runner管理能力，清理完成后才结束finish。

read_program(path: &Path) -> Result<String, ToolError>
    行为：读取指定script_path的UTF-8脚本正文，IO或编码错误返回ReadFailed。
register_from_execution(weak: Weak<RuntimeEventSender>, source: Entity, task_id: String, invocation: ToolTaskHandle, registration: RegisterToolsRequest) -> Future<Output=Result<(),ToolError>>
    行为：先在World核对真实调用身份，再由blocking worker通过read_injected_definition取得每项description和schema值、规范script_path并读取脚本；结果返回World再次核对调用、目标和lifetime。
        lifetime凭证沿既有TaskScope绑定撤销闭包，最后insert_registered_batch原子发布description/input_schema/script_path及归属、binding。失败整批释放待登记凭证，现有条目保持。
        注册脚本来自显式script_path，实际执行上下文以该脚本父目录为resource_dir。

supervise_tool执行结束收口
    行为：受保护执行Future正常返回代表runner和临时目录清理路径已实际结束，业务结果可为Err；panic转换为CleanupFailed，cleanup_proven保持false。
        完成cleanup_owner后才设置context.cleanup_proven=true，drop执行材料并请求handle.finish；TaskFinish在独立任务中异步等待本监督退出。

run_runner(context: &mut ToolExecutionContext, request: RunnerRequest, wrapper_script: Option<PathBuf>) -> Future<Output = Result<(), ToolError>>
    行为：
        直接启动可信supervisor，传递执行材料及可选规范包装器脚本路径；--wrapper后只跟脚本路径。
        外部进程沿用执行环境的内存额度，内存cgroup、systemd scope和全局MemoryPool保持原状。
        独立writer任务串行写RunnerRequest和HostFrame，diagnostic_drain独立读取stderr；主select循环持续读取stdout及任务输入。
        仅配置通过且input_ready时从ToolTaskInput.recv_from取一条发HostFrame::Input{value,source}，置input_ready=false；收到RunnerFrame::InputConsumed才重新开放。
        worker_host_input用容量1的通道try_send，其他响应继续处理；worker的task_receive取一条后异步回执。邮箱外至多一条在途输入。
        RunnerFrame::Host的message请求进入独立pending_messages，最多1024个；其他调用进入pending_hosts。Host调用在stdout读取分支外await，响应完成后经writer发送。
        退出交换时先取消Session并等全部在途消息请求结束，再丢弃句柄表。
        主循环同时受cancel及lifetime_expired驱动；取消pending Host调用的等待后，create_agent独立spawn的创建监督继续运行，finish_task仍等待实际创建watch。
        取消或超时向supervisor发送终止请求，继续等待真实后代回收证明、supervisor退出和两端管道收口。
        清理失败或调用方丢弃Future后继续监督。Return仅交付调用结果。
        Linux/macOS清理证明要求Stopped(cleanup_proven=true)，Windows由宿主确认Job内活动进程数为零；各平台等待child.wait及writer/diagnostics实际join全部完成。持续监督至取得证明后才可complete_cleanup。

diagnostic_drain<R: AsyncRead + Unpin>(pipe: R) -> Future<Output = Result<(), ToolError>>
    行为：以8192字节固定缓冲并发排空真实stderr至EOF，读取失败返回RunnerProtocolFailed；等待真实管道结束，后端专有诊断格式由资源脚本管理。

SupervisorProcesses：工具监督的私有平台进程管理
    macOS tracker: MacProcessTracker
    new() -> io::Result<Self>
        行为：Linux设置child subreaper；macOS建立kqueue与监督器进程身份。
    started(&mut self, pid: i32) -> io::Result<()>
        行为：macOS记录worker进程组并立即poll；Linux返回成功。
    poll(&mut self) -> io::Result<()>
        行为：macOS更新进程身份集合；Linux返回成功。
    cleanup(&mut self) -> Future<Output=bool>
        行为：Linux调用cleanup_descendants；macOS调用tracker.cleanup。
MacUniqueProcess：macOS libproc flavor17的repr(C)身份结构
    uuid: [u8;16], unique: u64, parent_unique: u64
    version: i32, original_parent_version: i32, reserved: [u64;2]
MacShortProcess：macOS libproc flavor13的repr(C)状态结构
    pid: u32, parent: u32, group: u32, status: u32, command: [u8;16]
    flags: u32, uid: u32, gid: u32, real_uid: u32, real_gid: u32
    saved_uid: u32, saved_gid: u32, reserved: u32
mac_process(pid: i32) -> io::Result<Option<(MacUniqueProcess,MacShortProcess)>>
    行为：通过proc_pidinfo依次读取身份、状态和第二次身份；完整长度、身份一致且状态pid匹配时返回对象；进程消失或身份已变返回None，其他读取错误返回Err。
MacProcessTracker：macOS已观察进程集合
    queue: OwnedFd, owner: i32, group: Option<i32>, identities: BTreeMap<u64,i32>
    new() -> io::Result<Self>
        行为：创建带FD_CLOEXEC的kqueue，取得监督器身份并remember。
    remember(&mut self, pid: i32, identity: u64) -> io::Result<()>
        行为：新身份登记EVFILT_PROC的NOTE_FORK与NOTE_EXIT；ESRCH时保留祖先身份供后续关联，其他登记错误返回Err。
    poll(&mut self) -> io::Result<()>
        行为：零超时排空kqueue，通过proc_listallpids取得快照并读取身份；按已知parent_unique迭代补齐关联至固定点；worker组匹配要求实时核验到同组、身份一致的已知存活进程作为锚点；历史祖先身份保留至监督结束。其他用户进程的EPERM/EACCES略过，已跟踪身份或其他错误返回Err。
    alive(&self) -> io::Result<Vec<i32>>
        行为：仅返回身份仍匹配且status为执行态的已跟踪后代pid；SZOMB归直接父进程回收。
    cleanup(&mut self) -> Future<Output=bool>
        行为：poll并复核存活集合；空集合返回true。按身份逐项SIGSTOP、补扫、SIGKILL，每次信号前复核unique；每10ms重查，读取或信号错误返回false供外层继续监督。
    平台范围：macOS清理证明覆盖已观察身份及可枚举worker进程组；快速fork、退出与重归属存在系统跟踪竞态。

windows_job::Job(OwnedHandle)：仅Windows，宿主持有不可继承的Job句柄
    attach(child: &tokio::process::Child) -> io::Result<Self>
        行为：创建匿名Job并设置KILL_ON_JOB_CLOSE；在写出RunnerRequest前绑定可信监督进程，失败时宿主终止并等待该进程。
    terminate_and_check(&self) -> io::Result<bool>
        行为：查询ActiveProcesses，归零才返回true；否则请求TerminateJobObject并由调用方等待后复查，失败保留监督。

supervisor_main(args: Vec<OsString>) -> Future<Output = i32>
    行为：
        Linux与macOS入口建立SupervisorProcesses，解析可选wrapper参数，校验私有请求协议和Lua限额。
        Windows复用请求校验与帧转发，在宿主Job内执行，选中包装器时构造系统cmd.exe /d /v:off /s /c，固定命令模板使用引号包围的MARGATROID_WRAPPER和MARGATROID_WORKER环境变量传递入口及可执行路径，末参数为--margatroid-tool-worker，MARGATROID_TASK_TEMP指向本任务临时目录。通过Done交付执行结果，由宿主终止Job并复核退出。
        以下为Linux和macOS分支。选中包装器时构造/bin/sh <script> <current_exe> --margatroid-tool-worker，脚本包装该原始命令；其余情况直接current_exe --margatroid-tool-worker。macOS启动前setpgid建立独立组。
        worker stderr独立piped并由diagnostic_drain按固定缓冲持续读取至EOF；等待后代清理、worker实际wait及管道结束，原错误经Stopped回复与日志链交付，后端专用stderr格式留给资源脚本管理。
        传递Configured与原host/worker协议，等待终结结果、取消或退出信号；交换期间每20ms调用poll，跟踪错误进入CleanupFailed清理流程。
        Linux扫描、终止并回收收养的全部后代；macOS终止并确认已观察身份与worker组成员退出，最后等待worker及输出管道结束。
        平台清理完成后发送Stopped(cleanup_proven=true)；失败发送cleanup_proven=false并继续持有监督能力。
        其他平台入口返回3。

run_tool_worker(request: RunnerRequest) -> Result<(), ToolError>
    行为：
        在受沙箱限制的worker内创建Lua，先以纯计算环境加载脚本并运行configure(argument, binding)，Lua VM内存上限始终生效，执行hook只处理取消及工具声明的deadline；
        创建只读元数据对象margatroid，context只含宿主执行信息；configure阶段仅提供元数据访问。
        Lua全局唯一宿主入口为margatroid对象；宿主方法、json表、args及context均留在全局命名空间之外，margatroid仅支持对象访问，使用margatroid()调用时报错。
        公共实现独立于Tool、Execution和Storage领域；本plugin通过其core契约构造能力回调并填入共享定义
        字段getter返回独立数据，Lua修改取得的表时宿主调用标记保持原值。
        异步方法同步取得内部共享句柄并释放userdata借用，再执行等待，支持同一对象并发调用。
        安装共享Margatroid对象定义，按tool身份、configure阶段和当前执行边界绑定允许的能力
        配置经Configured帧往返确认后启用公共执行方法及margatroid.tools与margatroid.task方法，再用已加载的脚本运行execute(argument, binding)
        创建执行级HttpContext并用lua_runtime_core共享install_http绑定http_request；HTTP仅在当前沙箱worker内执行，独立于通往daemon的HostFrame/LuaServices转发路径。
        HttpContext使用当前执行cancel和整体deadline；worker自然退出先close_and_wait释放在途请求流，再进入原进程与任务清理。worker被强制终止时由OS关闭socket，父监督仍等待原worker真实退出。
        沿用现有System、事件和进程协议。HTTP复用Lua Runtime实现，输入、响应、固定预算与错误定义见Lua Runtime设计。
        margatroid.driver方法始终返回错误；宿主绑定时固定执行身份，arguments或可写Lua表变化时身份保持原值
        执行阶段os.execute和io.popen报错并提示使用margatroid.process:start。自然退出也进入清理；
        task_finish自身以控制退出终止后续Lua语句，由外层监督等待JoinHandle。
        在宿主入口边界捕获加载、configure与execute的Lua异常，先保留原始错误、程序来源、行号与traceback
        脚本加载前建立内部诊断发送能力，configure阶段仅提供元数据，日志及其他IO方法在execute阶段开放
        supervisor允许配置确认前的私有LuaDiagnostic帧，主动Log仍只允许execute阶段
        自动日志通过扩展的私有worker协议交给宿主，宿主补齐Agent、回合、任务和调用关联后写入agent_logs
        等待原始诊断写入处理完成，再交付简洁失败或释放本次执行存储能力
        原始诊断只写日志；返回给LLM的工具失败使用分类后的简洁说明，成功输出保持原样
        task_finish控制退出、主动取消和工具超时各自沿原控制流程处理，Lua脚本异常另行诊断
        已task_return后发生异常时只记录诊断，保留原回复；后台任务error只保存可对外展示的说明
        同一异常仅由该入口捕获边界自动记录一次
        诊断写入失败时仅通过现有stderr通道报告，保留原执行错误
    persist_log(context: &ToolExecutionContext, record: AgentLogRecord) -> Future<Output=Result<(),ToolError>>
        行为：driver_bound为真时通过HostRequest::Logs按execution_id调用log_targets，Lua日志标记Driver，Host故障保留Host。driver_bound为假时使用发起方存储。
        目标为空时按Debug/Info/Warn/Error原级别输出tracing及任务、调用和重试关联。存在目标时在blocking worker逐一写入，等待结束并报告写入错误。
```

## Lua宿主对象

```text
Margatroid：共享Rust userdata，Lua全局对象名margatroid
    context: serde_json::Value--只读身份、路径与调用关联，返回独立副本
    files: 文件操作子对象
    data: 数据格式转换子对象，含null空值标记
    text: 通用文本搜索子对象
    process: 子进程启动子对象
    http: 通用HTTP子对象--request，execute阶段开放；实现和类型由lua_runtime_core共享
    driver: Driver协调子对象
    tools: 工具定义注册子对象
    task: ToolTask执行及交互子对象

margatroid:log(level: String, message: String, details: Option<LuaValue>) -> Future<Output = ()>
    行为：
        仅允许debug、info、warn、error；details须为对象或省略
        经私有Log帧交宿主写入agent_logs，关联与来源由宿主固定
        等待SQLite写入确认后返回；失败直接报错。操作仅写日志，会话与推理状态保持原状
        configure阶段仅由入口自动记录异常

margatroid:wait_any(operations: Table<String, Function>) -> Future<Output = (String, LuaValue)>
    行为：
        并发等待命名操作，返回首个完成操作的名称与结果；操作失败则传播错误
        返回后仅释放剩余等待，对应Task或进程继续运行；空表报错
        异步方法先克隆内部句柄并释放userdata借用，再await

margatroid.files:read(path: LuaString) -> Future<Output = LuaString>
    行为：
        相对路径基于当前执行环境的项目根，在既有沙箱和权限内读取原始字节
        直接返回完整原始内容；路径缺失、读取失败或取消时返回实际错误

margatroid.files:write(path: LuaString, content: LuaString) -> Future<Output = ()>
    行为：
        要求父目录已存在，写入范围仅限指定路径的原始字节
        相对路径基于项目根；写入失败或取消时返回实际错误

margatroid.files:create_directory(path: LuaString, recursive: bool) -> Future<Output = ()>
    行为：
        recursive=false时只创建指定目录，父目录缺失时报错
        recursive=true时显式创建缺失的父目录；目标已是目录时成功，目标为文件时报错
        在当前执行环境权限内直接调用文件系统接口，独立于shell及外部mkdir进程

margatroid.files:info(path: LuaString) -> Future<Output = FileInfo>
    行为：
        合并文件属性与路径解析，path为本次查询项的绝对路径
        kind、size、modified_at_ns描述查询项自身，符号链接返回链接自身属性
        resolved_path为解析链接后的真实目标；失效链接的目标解析失败时为None
        查询项缺失或属性访问失败时返回错误；路径和名称始终保留原始字节，包括UTF-8解码失败的字节
        路径解析仅提供目标信息，访问边界沿用现有沙箱

margatroid.files:list(path: LuaString) -> Future<Output = Vec<DirectoryEntry>>
    行为：
        列出目录直接子项，按name排列，返回name及与info相同的文件信息
        包含隐藏文件，子目录及目录符号链接仅作为直接子项列出
        工具负责递归、忽略规则、排序及结果格式；读取失败或取消时返回错误

margatroid.files:matches(path: LuaString, pattern: String) -> bool
    行为：
        仅对路径字符串做glob匹配，独立于文件系统及文件存在状态
        保留现有工具使用的分隔符、通配符、**、字符组及组合模式语义
        仅含文件名的模式匹配文件名，含斜杠的模式匹配相对路径，遵循现有ripgrep glob契约
        模式语法错误时直接返回glob错误；pattern仅按glob语法解析

margatroid.data:image_prepare(bytes: LuaString, options?: ImagePrepareOptions) -> ImagePreview
    行为：直接复用lua_runtime_core的data::install纯Rust图片预览转换，共享helper在当前进程内完成处理；完整类型与算法见Lua Runtime设计。
        read-image资源对超过5MiB的原文件也先解码并压缩，再交付预览；默认max_dimension=1280、target_bytes=307200、quality=80，可由本次工具入参显式调整。
        图片结果仅使用预览字节，正文记录原尺寸与预览尺寸、编码和大小；原文件与已有消息历史保持原样。

margatroid.data:decode(format: String, content: LuaString) -> LuaValue
    行为：
        仅通过当前方法解析，format须显式指定为json、yaml、toml或base64
        JSON返回完整结构值，保留对象、数组、空容器、数字及null区别
        YAML解析单个文档，映射键须为字符串；重复键、超出解析器支持范围的标签、NaN及正负Infinity报错
        TOML返回对象，日期时间转标准文本，字符串保持原值
        Base64校验标准编码并返回原始字节；编码校验失败时报错
        空值以margatroid.data.null保留在原字段中

margatroid.data:encode(format: String, value: LuaValue) -> LuaString
    行为：
        format仅接受json、yaml、toml、base64，保留各标准支持的数据语义
        JSON与YAML编码可表达的结构化值；类型超出格式支持范围、循环表、NaN及正负Infinity时报错
        TOML要求对象根值，null或超出格式表达范围的值直接报错，字段与值类型保持原样
        Base64只接受字节字符串并输出标准编码

margatroid.text:search(pattern: String, content: LuaString) -> Vec<TextMatch>
    行为：
        用通用Rust正则引擎依次查找内容中的匹配，每次从上次匹配结束处继续，保留ripgrep默认正则及内联flags语义
        返回原始内容中的零基半开区间[start,end)，Unicode内容也按字节计偏移
        零宽匹配按引擎规则前进，确保搜索终止；表达式语法错误时返回明确错误
        引擎仅按Rust正则语法将pattern与输入内容匹配；文件遍历、忽略规则及grep输出由调用方处理
        行号、逐行搜索、二进制处理与结果截断由具体Lua工具决定

margatroid.process:start(program: String, arguments: Vec<String>) -> Future<Output = ProcessSession>
    行为：
        program须为明确可执行路径，arguments直接作为argv传入；shell调用须显式指定
        在当前执行环境的项目根及既有沙箱内启动原始stdin/stdout/stderr管道
        子进程归当前VM或ToolTask，随所属执行环境的取消、超时及真实清理回收
        仅Bash或终端工具显式启动shell-client，文件类工具直接使用文件接口

message::install(lua,callbacks,bridge)
    行为：复用lua_runtime_core::host::install_operations。消息参数须是当前Client的Remote，保持Lease直至回复；HostReply::Message构造新Remote，Value交host_value，Failure返回nil及错误表。
margatroid.agent:info(address: String) -> Future<Value>
    行为：工具worker经RunnerFrame::Host转交同一LuaServices；handle_agent_info验证实际执行身份，调用agent_info按完整Address唯一定位Agent，核对同Workspace并读取快照。
agent_info(world: &World, identity: &LuaExecutionIdentity, target: &str) -> Result<Value, LuaRuntimeError>
    行为：读取Agent的workspace、parent、task_id、project_root、state和turn；相关节点地址要求实际存在。
        inference读取AgentInferenceConfig.parameters；model按当前路由生成安全公共字段，缺失配置或路由时对应字段为null。
        tools读取登记描述、schema、script_path及任务绑定，wrappers读取alias/path；wrapper读取当前选择，data_dir读取实际AgentStorage目录，可选组件缺失时分别交付空集合或null。
        同一次请求内完成快照读取，执行过程保持来源身份、配置、集合与游标原值。
margatroid.agent:stop(target: String) -> Future<Value>
    行为：核对实际来源，调用agent_core::StopAgent定位目标创建任务；在调用者任务外独立监督并等待原reply，目标Driver的execute在提交后即可继续。
        Lua返回{}仅表示关闭请求已接受，任务最终清理仍由外部监督确认；网络或外部事件调用者可直接等待StopAgent.reply的实际完成。

margatroid:wait(target: String) -> Future<()>
    行为：与自动Lua相同，在指定Agent上等待一次唤醒，VM归属保持原样。
margatroid.agent:create({node_name: Option<String>, alias: Option<String>, project_root: String, config_path: String, ui_path: String}) -> Future<Value>
    行为：仅从宿主ToolExecutionContext取得实际Workspace、initiator、task_id、规范tool_path和原始arguments。Lua可写context仅供脚本使用。
        node_name、alias和工作目录是 Driver 专用参数，来自工具arguments及Driver实际create调用。arguments声明node_name时，create须使用同一节点名。例如，声明nodeA、请求创建nodeB时返回错误。省略节点名时创建临时Agent。
        取得WorkspaceDatabase.try_operation的节点凭证；正在创建或归档时返回Busy。普通节点要求原Driver及parent_node同时匹配；任一冲突、已有运行Agent或Closing实体时返回错误。
        调用prepare_agent取得原记录或新候选记录。完整节点由实际initiator地址和runtime_name组成；省略节点名时使用~temporary-<id>，父节点仅取实际initiator。
        在blocking worker中准备agents/normal/<node_name>或agents/temporary/<id>；数据库为state.sqlite、配置为setting.toml、Block布局沿storage_core。
        新目录独占创建，已有记录复用其目录。已有配置保持原样，缺失配置从config_path原文复制并做通用TOML语法校验。
        校验Driver提供的project_root为现有绝对目录，原路径和解析symlink后的实际路径均须位于initiator工作范围内。arguments.path的解释和拼接由Driver负责。
        同一worker调用storage_core::open_storage打开该Agent数据库，取得已连接可用的AgentStorage，再调用commit_agent保存可信Driver路径和完整tool_arguments，确认提交才通知目录变化。
        发送agent_core::StartAgent<AgentStorage>，传workspace、parent=initiator、task_id、完整节点、project_root、ui_path、已连接句柄及原创建reply；Driver仅启动一次。
        独立创建监督持有节点凭证、存储及StartAgent接收端，等待AgentHandle返回，确认System已绑定实际创建任务及完成首次来源安装；成功向Lua返回{address: String}，AgentHandle仅由宿主及父任务保存。
        Lua调用者取消或任务关闭后，创建监督继续执行。创建失败时在blocking worker关闭已打开存储；agents记录提交前只回收本次独占创建的目录，保留已有记录的目录。回收失败时保留诊断路径。
        创建成功时调用AgentHandle.close并等待实体移除。最后释放凭证和创建完成观察，此路径仅完成清理。
        提交前失败时先关闭本次部分连接，再回收本次独占目录，保留旧记录目录。
        close_storage或本次目录回收失败时，把仍持有存储、已验证目录及operation Arc的重试回调交给creator_task.retain_cleanup；创建Completion置settled错误，资源仍待清理。
        父任务继续执行retry_cleanups。创建监督可在交接后退出，重试回调保管连接和凭证；仅回调成功后释放最后的operation Arc，允许CompleteCleanup及Workspace删除数据。
        提交结果待确认时先核验agents中本次id。核验结果仍待定时返回错误，保留文件及已打开能力的关闭监督。
        确认提交后实体创建失败时保留该记录和已准备文件供Existing重试，返回带registered=true及phase的错误。
        提交前失败时记录表保持原状。新Driver须独占创建目录，遇到登记前残留目录时报错。

margatroid.tools:register(registration: RegisterToolsRequest) -> Future<Output = ()>
    行为：仅工具execute可用。注册批次指定目标Agent，每项lifetime独立指定任务；Agent默认为当前Agent，省略lifetime时注册独立于发起任务。
        inject_tools通过Check与Register请求校验实际发起任务身份和同Workspace当前目标，原子登记完整批次。
        绑定任务关闭时通过现有作用域直接撤销该批次对应注册，已受理调用独立运行。同步事件和监听任务保持原状。
        MCP资源用同一脚本的binding.kind区分mcp_tool和mcp_update，binding为空时执行首次注册；当前任务ID来自margatroid.context，服务任务ID和远端工具名仅来自注册时的binding，模型参数独立传递。
        业务与更新定义均可绑定同一服务任务；已受理的更新独立执行，关闭旧服务后仍可注册新定义并使自身成为服务任务。MCP沿用宿主通用分流与持久化接口。
margatroid.workspace:agents() -> Future<Output = Vec<Value>>
    行为：工具execute异步请求WorkspaceAgents，宿主核对实际调用任务后，每次实时查询同Workspace成员address/name/state。
inject_tools(context: &ToolExecutionContext, registration: RegisterToolsRequest) -> Future<Output = Result<(), ToolError>>
    行为：逐项解析lifetime为实际TaskHandle，以其TaskScope.bind创建撤销句柄；动作捕获Weak World发送能力、完整目标Entity、alias及RegistrationId。
        Tools.insert_registered_batch先完整校验并核对绑定可用性，再同时提交定义和凭证并发布一次；任一失败释放已建立凭证，目标工具集合保持原状。
cleanup_owner(context: &ToolExecutionContext) -> Future<Output = Result<(), ToolError>>
    行为：handle.cancel关闭注册作用域并请求执行取消；在同一World队列提交屏障并等待，以屏障确认Tools撤销完成。
resolve_agent(world: &World, source: Entity, address: Option<&str>) -> Result<Entity, ToolError>
    行为：先取得source的Workspace；指定address时用Address::validate校验，再用world.entity_by_address定位当前Entity，省略address时使用source；核对目标为同Workspace且处于Starting或Running的Agent，Closing时返回错误。
resolve_task_entity(world: &World, source: Entity, address: Option<&str>, operation_target: bool) -> Result<Entity, ToolError>
    行为：指定address时用Address::validate校验并用world.entity_by_address定位，省略address时使用source。仅operation_target时标记目标地址定位失败的TaskMissing。要求目标有ToolTasks，跨实体时核对同Workspace。
ensure_invocation(world: &World, agent: Entity, task_id: &str, expected: &ToolTaskHandle) -> Result<(), ToolError>
    行为：核对任务表实际句柄same_task、取消令牌仍开放且cleanup_complete=false；仅允许当前执行实例操作。
task_target(world: &World, source: Entity, target: &TaskReference) -> Result<ToolTaskHandle, ToolError>
    行为：调用者通过检查后，Target、Read、Send以operation_target=true解析；仅标记集合内目标get失败的TaskMissing，Read另标记read时已清理。集合缺失、注册生命周期或finish清理错误保持原样。
send_input(handle: &ToolTaskHandle, expected: Option<&str>, value: Value, source: Option<TaskSource>) -> Result<Value, ToolError>
    行为：expected若存在须匹配execution_id；按source选择send_from或send，目标已替换或已清理时标记TaskMissing，成功返回Null。
workspace_agents(context: &ToolExecutionContext) -> Future<Output = Result<Value, ToolError>>
    行为：逐次通过HostRequest::Agents请求获取当前成员。
task_reference(lua: &Lua, value: LuaValue) -> mlua::Result<TaskReference>
    行为：字符串为当前Agent任务id；对象严格读取TaskReference，有Agent地址时仅用Address::validate校验。

margatroid.task:append_output(value: LuaValue) -> Future<Output = ()>
    行为：
        仅execute阶段可用，向当前任务缓冲追加值
        窗口超限滚出旧项并调整cursor；超长字符串保留UTF-8尾部，超出容量的结构项整项滚出

margatroid.task:replace_output(value: LuaValue) -> Future<Output = ()>
    行为：
        仅execute阶段可用，替换当前输出缓冲，cursor=0且replaced=true
        替换与读取共用短锁，任务存活状态保持原值

margatroid.task:list() -> Future<Output = Vec<TaskListEntry>>
    行为：仅execute阶段开放，参数数量须为零；经既有task_list公共宿主回调核对执行身份，只从当前调用Agent的ToolTasks读取list_returned。
        任务集合缺失时报错。当前任务在return前处于等待回复状态，列表仅包含已回复活动任务。空数组保留JSON数组身份。
        仅提取摘要字段，原调用参数与缓存正文保持原位，cursor、replaced及revision保持原值；sync仅由实际变化触发。

margatroid.task:read_output(target: TaskReference | String) -> Future<Output = TaskReadResult>
    行为：
        仅execute阶段可用，按结构化目标读取同Workspace实际任务的增量缓冲并推进cursor
        活任务结果仅含replaced、output和error；已finish的目标以TaskMissing表示，completed字段始终省略

margatroid.task:return_result(value: LuaValue) -> Future<Output = ()>
    行为：
        仅execute阶段可用，原子交付原调用一次结果，VM继续运行，输入保持开放
        与中止共用原reply裁决，重复回复报错，成功交付后异常仍只记录日志

margatroid.task:finish(target: TaskReference | String) -> Future<Output = ()>
    行为：
        仅execute阶段可用；结构化引用支持同Workspace任务，省略Agent时选择当前执行任务集合
        自身以控制退出结束Lua，由外层监督等待JoinHandle并完成清理
        其他任务在真实清理并移除后才返回成功，已finish目标返回TaskMissing

margatroid.task:send(target: TaskReference | String | Peer, value: LuaValue, source: nil | TaskSelf) -> Future<Output = ()>
    行为：
        仅execute阶段可用，通过真实TaskReference定位同Workspace任务并向其输入通道投递结构化值；省略Agent使用当前执行任务集合
        host::send_arguments校验三参，HostRequest::Send核对Caller，按with_source用实际调用者地址、任务id与execution_id构造TaskSource；send_input核验expected并投递。成功仅表示已入队，目标随后处理

margatroid.task:receive() -> Future<Output = (LuaValue, Option<Peer>)>
    行为：
        仅execute阶段可用，在缓存锁外等待当前任务的一条输入
        消息协议由Lua工具解释，等待服从当前任务取消及timeout；host::peer_value还原来源。
margatroid.task:wait_closed(peer: Peer) -> Future<Output = bool>
    行为：invoke在目标为当前任务时报错，ResolveTask定位后比对execution_id；调用方取消返回错误，目标wait_closed返回true。

ProcessSession：原始子进程userdata
    write(bytes: LuaString) -> Future<Output = ()>
        行为：
            按写入顺序写入完整stdin字节，保持取消后同帧续写及背压语义
    read() -> Future<Output = {data: LuaString, eof: bool}>
        行为：
            读取stdout字节块及EOF，消息边界由工具解释
    read_stderr() -> Future<Output = {data: LuaString, eof: bool}>
        行为：
            独立读取stderr字节块及EOF
    wait() -> Future<Output = {exit_code: Option<i32>, signal: Option<i32>}>
        行为：
            等待子进程退出并回收，返回真实退出状态
    close() -> Future<Output = ()>
        行为：
            终止并回收进程及管道，当前ToolTask保持活动
```

# types

## 类型

```text
-- plugin/src/message.rs，独立worker执行实例
Id = [u8; 16]--随机句柄
Step = (String, Map<String, Value>)
Request：release: Vec<Id>、op: Op，额外字段触发解析错误
Op：FromTable(Value) | Inspect(Id,String) | Add(Id,Id) | Index(Id,i64) | Slice(Id,Option<i64>,Option<i64>) | Eval(Vec<Token>) | Run(Id,Vec<Step>) | Host(HostOperation,Option<Id>)
HostReply：Message(Id) | Value(Value) | Failure(Value)
Token：Text(String) | Add | Index(i64) | Slice(Option<i64>,Option<i64>)
Handles：live: HashMap<Id,MessageSequence>、pending: HashMap<Id,usize>
    get(id)--只克隆本会话的消息，句柄查找失败时报错
    release(ids)--移除指定句柄
    allocate(count)--合计live和pending，上限1024个句柄、单序列65536项、总计1048576项；getrandom生成id，碰撞时报错
Session：target: OnceLock<(Entity,String)>、handles: Mutex<Handles>、world: Weak<RuntimeEventSender>、owner: Entity、task: String、handle: ToolTaskHandle、cancel: CancellationToken
    respond(request_id, arguments)--反序列化Request，dispatch结果作为HostFrame::Response返回
    dispatch(request)--先释放旧句柄；本地内存操作直接执行；Eval按后缀栈重建Expression，Run严格解析全部行为并顺序执行，失败附阶段和步骤，成功登记结果。
    route()--按Caller向World请求MessageRoute，首次固定目标Entity及Agent.instance，后续任一变化时报错。
    call(action)--按route向ExecutionGateway::call提交求值或效果步骤。
    host(op,id)--从live克隆可选消息，decode_host_action!复核输入；按route携带会话取消令牌调用ExecutionGateway::host。仅Take按一项预留pending句柄，回复时解除预留；消息存入live，仅返回Id，失败按host阶段交付。
    inspect(msg: MessageSequence, method: &str) -> Future<Result<Value,ToolError>>--len/empty只看指针，其他合法属性与to_table走spawn_blocking，has_*用try_any，to_table用export_json，其余用materialize；kind/content/tag只允许单条，用message_property!读取指定字段；缺值返回null，由worker转nil。
    close()--取消本次会话令牌
Client：bridge: SharedBridge、lua: WeakLua、allocations: AtomicUsize、released: Mutex<Vec<Id>>
    request(op)--FromTable、Add、Index、Slice、Eval、Run和Host请求合计每256次触发Lua GC，随RunnerFrame::Host消息批量释放旧句柄
Remote(Arc<Lease>)：共享消息凭证；id()首次使用时异步上传本地数据，成功后保存句柄
Lease：client: Arc<Client>、state: tokio::sync::Mutex<State>；Drop将已上传的句柄加入released
State：Local(Value) | Handle(Id)
Outcome(Result<Remote,Value>)：unwrap返回消息与nil或nil与错误
table_outcome：将to_table导出请求封装为可unwrap的结果，成功交付Lua表，失败交付错误。
Plan(Vec<Step>)：右移按序组合
Expr(Arc<Client>,Expression,Vec<Token>)：本地解析和组合，eval时才发送后缀序列
-- plugin/src/services.rs
MessageRoute = (ExecutionGateway,ExecutionSource,Entity,String)
creator_reference(world: &World, identity: &LuaExecutionIdentity, target: &str) -> Result<Value, LuaRuntimeError>
    行为：校验执行身份，定位同Workspace运行中Agent，按task_owner定位同Workspace创建者。核对creator_execution_id、取消令牌仍开放且cleanup_complete=false，返回任务所属地址、id、执行代际。
bound_target(world: &World, identity: &LuaExecutionIdentity) -> Result<Entity,LuaRuntimeError>
    行为：验证来源地址、Workspace、调用实例与会话。唯一绑定时核验实际Agent实例、父任务与存储身份，绑定为空时使用来源Agent，多重绑定时报错。
data_target(world: &World, identity: &LuaExecutionIdentity, address: Option<&str>) -> Result<(AgentStorage,bool),LuaRuntimeError>
    行为：bound_target确定自身，按可选地址查同Workspace处于Starting或Running的目标，返回目标存储与target!=own。Closing时返回错误。
start_data(world: &World, identity: LuaExecutionIdentity, query: DataQuery, reply: ServiceReply<Value>)
    行为：data_target后由AsyncRuntimeHandle.spawn监督spawn_blocking；执行前检查取消，调用query.execute等待存储结果并回复；提交失败记录警告，回复关闭向调用方报错。
message_route(world: &World, identity: LuaExecutionIdentity) -> Result<MessageRoute,LuaRuntimeError>
    行为：调用bound_target取得实际目标，构造ExecutionGateway及来源路由。
```

私有：
```text

ToolInvocation：plugin内部Clone值
    id: String
    agent: Entity--Path为initiator，Registered为目标Agent
    turn: Option<String>
    alias: String
    call_id: String
    arguments: Value
ToolExecutionContext：plugin内部owned材料
    request: ToolInvocation
    driver_bound: Arc<AtomicBool>--与Invocation共享，成功创建Agent后置真
    storage: Option<storage_core::AgentStorage>
    agent_name: String
    agent_address: String
    workspace: Value
    diagnostic_received: bool
    path_entry: bool
    cleanup_proven: Arc<AtomicBool>
    trusted_path: Arc<Mutex<PathBuf>>
    tool_entry: tool_resource_core::ToolEntry
    world: Weak<RuntimeEventSender>
    wrapper_path: Option<PathBuf>
    project_root: PathBuf--缺少真实工作根时为空路径，保留实际调用身份
    runner_path: PathBuf
    limits: ToolExecutionLimits
    configuration: Option<ToolConfiguration>
    handle: ToolTaskHandle
    tasks: ToolTasks
    input: ToolTaskInput
TaskFinish注入闭包：每次执行的独立清理能力
    cleanup: Arc<tokio::sync::Mutex<()>>--串行化显式finish重试
    cleanup_proven: Arc<AtomicBool>
    tasks: ToolTasks
    id: String
    world: Weak<RuntimeEventSender>
    行为：收到handle立即创建Reply通道并发送CleanupToolTask，由host_requests直接spawn清理Future；等待者Future只等原oneshot，等待取消后监督继续运行。
        持cleanup异步锁，已清理直接成功；待清理时等待handle.wait_execution_ended并要求cleanup_proven。runner清理证明缺失时返回CleanupFailed并保留任务。
        调用services::finish_task等待在途Agent创建并释放诊断/调用登记，再finish_children及retry_cleanups，全部成功才tasks.complete_cleanup。
        清理失败时set_error并回复；下一次finish仅重试剩余清理工作，按本次执行结果回复。
ToolContext：发送给工具worker的纯值
    agent_name: String
    agent_address: String
    workspace: Value
    owner_agent: Option<String>
    turn: Option<String>
    source_origin: String
    task_id: String
    call_id: String
    alias: String
    owner_task_id: Option<String>
    resource_dir: PathBuf
    project_root: PathBuf
    temp_dir: PathBuf
RunnerRequest
    VERSION: u32 = 2--启动包版本，后续双向帧版本为1
    protocol_version: u32
    program: String
    arguments: Value--调用方参数
    binding: Option<Value>--注册者绑定到工具的上下文参数
    context: ToolContext
    limits: ToolExecutionLimits
ToolLaunchGuard
    slot: Arc<Mutex<Option<ToolExecutionContext>>>
    handle: ToolTaskHandle
    armed: bool
    new(context: ToolExecutionContext) -> Self：克隆handle，把context放入slot，置armed=true。
    fail(&mut self, failure: ToolError)
        行为：先置armed=false；能取出context则通过原reply返回错误、置cleanup_proven=true并complete_cleanup；已被监督器取走则只return_result/set_error/cancel，保留实际监督。
    impl Drop：仅armed时调用self.fail(SubmitFailed)。
RunnerFrame::Send { request_id: String, target: TaskReference, value: Value, with_source: bool, expected: Option<String> }
HostFrame::Input { value: Value, source: Option<TaskSource> }
RunnerFrame::Host { request_id: String, method: String, arguments: Value }
    行为：工具bin复用公共Lua宿主服务协议，source仅由宿主按实际任务身份绑定。
LuaExecutionTask（tool_core公开组件）
    workspace: Entity
    handle: ToolTaskHandle
    tasks: ToolTasks
    input: Arc<tokio::sync::Mutex<ToolTaskInput>>
    resource_dir: PathBuf--自动任务的真实Lua入口路径
    行为：复用原任务scope/输入/输出/Return能力，创建的Agent通过同一任务scope登记清理责任；core支持通用任务身份，对象与网络同步由plugin绑定。
LuaServices安装（plugin/src/services.rs）
    install(app: &mut App)
        行为：应用内唯一服务表，ServiceOwner持有Arc<RuntimeEventSender>，LuaServices只捕获Weak；自动执行和tool bin转发使用同一invoke。
        已有LuaServices则直接返回；首次安装时在RuntimePlugin::PRE_UPDATE注册system(service_system).on::<ServiceEvent>()，插入ExecutionBindings、ServiceOwner及LuaServices。
    ServiceEvent(Mutex<Option<ServiceRequest>>)：plugin私有Event
    ServiceReply<T> = oneshot::Sender<Result<T, LuaRuntimeError>>
    TaskOutput = Return(Value) | Append(Value) | Replace(Value)
    DataQuery = Get(GetData{key,agent?}) | List(ListData{agent?}) | Set(SetData{entries: BTreeMap<String,Value>,visibility}) | Delete(String)
        target(&self) -> Option<&str>--仅Get和List可指向其他Agent
        execute(self, storage: &AgentStorage, public_only: bool) -> Result<Value,LuaRuntimeError>--Get返回{}或{value}，List返回键数组；仅自身可执行Set或Delete，Set至少包含一项，调用storage_core对应agent_data函数。
    ServiceRequest：私有枚举，每项另持reply: ServiceReply<T>，箭头右侧为T
        WorkspaceAgents{identity} -> Value--同Workspace的Agent地址与小写状态
        Creator{identity,target} -> Value--creator_reference
        OwnTask{checked} -> TaskSource--validate_execution后按creator_task获取实际身份
        AgentData{identity,query} -> Value--start_data
        RegistrationTask{checked} -> ToolTaskHandle--核对DriverLuaVm实例
        PublishOutput{identity, output: TaskOutput} -> Value--Return成功另调用acknowledge_execution
        ListTasks{identity} -> Value--序列化list_returned()
        TaskInput{identity} -> Arc<tokio::sync::Mutex<ToolTaskInput>>--独立VM的task_receive在系统外等待单条recv_from，返回{value,source}，与执行取消竞争
        ResolveTask{identity, target: TaskReference, finishing} -> ToolTaskHandle--指定Agent时用Address::validate校验后调用world.entity_by_address，省略时使用source；核对同Workspace，结束自身则取消任务与执行并返回错误
        LogTargets{identity} -> Vec<(AgentStorage, Value)>
        AgentInfo{identity, target} | AgentDataDir{identity, target} -> Value
        StopAgent{identity, target} -> ()
        WaitSlot{identity, target} -> Arc<Mutex<AgentWakeSlot>>
        FailedHandoff{pending} -> Option<TaskChildClose>
        BeginCreation{checked, complete} -> Invocation
        PrepareCreation{checked, node, alias, path, original} -> PreparedCreation--world.entity_by_address命中完整节点地址时返回创建错误
        StartAgent{checked, task, task_id, address, project_root, ui_path, storage, tx} -> ()--tx交给StartAgent
        BindAgent{entity, execution, expected_task, parent, task_id, driver_bound} -> Value
        TakeCreations{execution} -> Vec<watch::Receiver<bool>>
        RemoveBindings{execution} -> ()
        ExecutionOwner{checked} -> ToolTaskHandle
    request!(sender, Variant { fields })
        行为：构造oneshot，将reply与参数包装为ServiceRequest，用sender.send_event投递ServiceEvent；等待服务回复，通道关闭转为LuaRuntimeError。
    handle_stop_agent(world: &World, identity: LuaExecutionIdentity, target: String) -> Result<(), LuaRuntimeError>
        行为：校验来源，校验target地址并解析一次得到完整代际entity，确认该实体的Agent属于同一Workspace。
            先通过AsyncRuntimeHandle.spawn独立等待原停止回复，提交成功才发送agent_core::StopAgent{entity, reply}并返回Ok(())。停止失败或回复丢失写tracing::error，调用任务取消后继续等待。
    CreateArguments：Deserialize，deny_unknown_fields
        node_name: Option<String>
        alias: Option<String>
        project_root: PathBuf
        config_path: PathBuf
        ui_path: PathBuf
    Invocation：Clone
        driver_bound: Arc<AtomicBool>
        task_id: String
        path: Arc<Mutex<PathBuf>>--实际入口规范化后更新到同一可信来源
        arguments: Value
    register_invocation(world: &World, handle: &ToolTaskHandle, task_id: &str, _source: Entity, path: &Path, arguments: &Value) -> (Arc<Mutex<PathBuf>>, Arc<AtomicBool>)
        行为：按执行ID登记Invocation，返回共享的可信路径和初始为假的绑定标记。create_supervised完成创建交接后发布绑定标记。
    log_targets(world: &World, execution: &str) -> Option<Vec<(AgentStorage, Value)>>
        行为：读取既有diagnostics登记，核对Agent实例、数据库身份和打开状态，返回各有效目标存储及实际地址、当前turn。登记为空时返回None。
    ExecutionBindings：Resource
        invocations: Mutex<HashMap<String, Invocation>>
        diagnostics: Arc<Mutex<HashMap<String, BTreeMap<u64, MonitoredAgent>>>>
        creating: Mutex<HashMap<String, Vec<watch::Receiver<bool>>>>
    MonitoredAgent
        entity: Entity
        session: String--取值为Agent.instance，独立于AgentSession组件
        storage: AgentStorage
    CreationDone(watch::Sender<bool>)
        impl Drop：监督启动前请求被取消或失败时send_replace(true)；移交后仅在创建监督退出时通知，Lua取消等待后仍遵循此时序。
    PreparedCreation
        database: workspace_core::WorkspaceDatabase
        operation: Arc<workspace_core::WorkspaceOperation>
        record: workspace_core::WorkspaceAgent
        creator: ToolTaskHandle
        task_id: String
        parent: Entity
        root: PathBuf
    PendingAgentHandoff：Clone
        world: Weak<RuntimeEventSender>
        address: String
        parent: Entity
        task_id: String
        storage: AgentStorage
    Compensation
        pending_handoff: Option<PendingAgentHandoff>
        agent: Option<AgentHandle>
        storage: Option<AgentStorage>
        directory: PathBuf
        remove_directory: bool
        operation: Option<Arc<workspace_core::WorkspaceOperation>>
    create_agent(sender: Arc<RuntimeEventSender>, identity: LuaExecutionIdentity, arguments: Value) -> Future<Output = Result<Value, LuaRuntimeError>>
        行为：先构造CreationDone，再通过BeginCreation校验真实调用并登记creating的watch，随后把guard移入tokio::spawn独立监督create_supervised；调用者只await原oneshot。
    create_supervised(sender: Arc<RuntimeEventSender>, identity: LuaExecutionIdentity, args: CreateArguments, invocation: Invocation) -> Future<Output = Result<Value, LuaRuntimeError>>
        行为：取得节点操作凭证和候选记录，spawn_blocking准备文件、open_storage连接及commit_agent；再经World发送StartAgent等待原reply。
            System已在回复前bind_child；交接后核对Agent.parent/task_id及创建者仍存活，登记真实存储诊断并返回{address}。
            取消/错误沿compensate收口；失败把同一Compensation闭包retain_cleanup到创建任务，保留连接和operation供重试。
    compensate(state: Arc<Mutex<Compensation>>) -> Future<Output = Result<(), ToolError>>
        行为：StartAgent交接失联时，先在World按same_database找真实实体并核对父任务/地址，使用其保留的child_close等待；实体释放数据库后才执行存储关闭。
            关闭已取得的AgentHandle后，blocking worker关闭storage，仅删除本次独占且处于登记前的目录，最后释放operation；失败时保留原能力。
    finish_task(sender: Arc<RuntimeEventSender>, handle: ToolTaskHandle) -> Future<Output = Result<(), ToolError>>
        行为：通过TakeCreations取走该execution_id的creating列表逐个等待真实done，再通过RemoveBindings移除诊断和invocations。
    finish_execution(sender: Arc<RuntimeEventSender>, identity: LuaExecutionIdentity, diagnostic: Value) -> Future<Output = Result<Value, LuaRuntimeError>>
        行为：通过ExecutionOwner定位实际任务，先finish_task，再close_registrations、finish_children及retry_cleanups；本任务直接沿任务清理流程关闭，StopAgent仅用于独立停止请求。
    ToolContext::public_value(&self) -> Result<Value, serde_json::Error>
        行为：序列化ToolContext，移除source_origin、temp_dir和agent_name；只对实际Agent附agent_info，缺失工作根或Workspace时省略相应字段。
    invoke(sender, identity, method, arguments) -> Future<Output = Result<Value, LuaRuntimeError>>
        行为：execution_finished先交finish_execution，允许取消后清理；其他调用先检查取消状态，业务请求的handle_*通过validate_execution复核来源身份。输入、唤醒、目标任务结束在系统外等待。
        execution_log将自动执行的主动日志投递给实际绑定Agent存储，沿原提交探针发布；Agent绑定为空时由Lua宿主直接按原级别输出tracing，受既有日志级别及过滤配置控制。
        agent_data_dir要求Agent Address字符串，validate_execution后定位同Workspace真实Agent，仅返回其AgentStorage::data_dir字符串；目标缺失、跨Workspace或storage缺失时直接报错，现有目录保持原状。
        agent_stop提交原StopAgent并在调用栈外监督原reply；
        agent_create接收node_name/alias/project_root/config_path/ui_path，所属Workspace及Driver路径取自宿主持有的实际执行身份。调用上述创建注入方法完成登记，已有节点仅允许原Driver复用。持久目录按普通、临时、归档类别区分。
        agent_create先登记在途创建完成观察，再按上述受监督准备/连接/提交/创建顺序执行；取消后仍等待原reply并通过返回AgentHandle清理。
        wait从目标agent_core::Agent.wake取得通用槽位，替代旧AgentWaitSlot；所有宿主服务继续校验真实任务和取消状态。

```

# types pub

## 类型

公开：
```text
TaskSource：公开纯值，derive Debug + Clone + Serialize + Deserialize + PartialEq + Eq
    pub agent: String
    pub task_id: String
    pub execution_id: String

ToolTaskHandle：可克隆的任务共享句柄，公开类型
    turn(&self) -> Option<&str>--读取任务固定的回合关联；None表示独立于用户回合的自由调用
    new(limits: &ToolExecutionLimits, call_id: String, alias: String, reply: oneshot::Sender<Result<ToolExecuteResponse, ToolError>>, updates: TaskUpdateContext, turn: Option<String>, finish: TaskFinish) -> Result<(Self, ToolTaskInput), ToolError>
    send(&self, value: Value) -> Result<(), ToolError>--调用send_batch(vec![value])
    send_from(&self, value: Value, source: TaskSource) -> Result<(), ToolError>--调用enqueue，单条带Some(source)
    send_batch(&self, values: Vec<Value>) -> Result<(), ToolError>--调用enqueue，每条来源None
    enqueue(&self, values: impl ExactSizeIterator<Item = (Value, Option<TaskSource>)>) -> Result<(), ToolError>
        行为：锁外检查单批最多1024条，encoded_len(value: &impl serde::Serialize, limit: usize)用BoundedCounter按剩余预算累计紧凑JSON字节；逐条先计值，再计存在的TaskSource，合计最多64 MiB，超限InputFull。
            持shared锁检查清理完成返回TaskMissing，接收端关闭或取消返回InputClosed；开放时空批直接成功，邮箱保持原状。
            再持input_usage锁检查待收条数及字节与本批合计均在上述两限内；整批作为一个通道项try_send，成功才累计两项。满返回InputFull、关闭返回InputClosed，失败时整批留在队列外。
            return_result后邮箱保持开放，发送成功仅表示入队；额度仅按当前待收量计算，读取后归还。
    execution_id(&self) -> &str--每个实际任务唯一，Execution来源按执行实例标识，独立于可重用业务id
    inner: Arc<ToolTaskShared>
    updates: TaskUpdateContext--来源于同一ToolTasks；plugin的快照读取能力只捕获集合Weak
    write / replace / return_result / set_error
        行为：仅构造具体修改闭包交给update_task；取消、超时、worker故障、中止与正常执行统一走此入口。
    finish(&self) -> Future<Output = Result<(), ToolError>>
        行为：立即请求取消，由plugin注入的独立清理监督执行，调用者Future只等待。并发finish通过plugin清理异步锁串行复核实际完成结果，失败可再次显式finish，仅重试剩余清理，Lua和进程保持退出状态。
            等待创建监督、finish_children及所有资源收口后才CompleteCleanup；全部子 Agent 关闭后，父任务完成。该能力在register前安装，覆盖全部已登记任务。
    wait_closed(&self) -> Future<Output = ()>
        行为：用TaskScope.bind绑定一次性通知，已关闭直接返回；同时等待该通知、cancel.cancelled和observe_exit，任一完成即返回，丢弃绑定即解绑。仅观察关闭，独立于调用回复与清理回执。
    attach_task(&self, task: JoinHandle<()>) -> Result<(), ToolError>
        行为：持task锁仅允许Unattached转Running并通知changed；其他状态返回InvalidRequest。
    observe_exit(&self) -> Future<Output = ()>
        行为：先启用changed通知再查清理完成，已完成则返回。
            持task短锁，Ended直接返回。其他监督器处于Running时用共享Waker构造Context检查JoinHandle，结束时记录Ended及可选TaskPanicked，释放锁通知changed并返回。
            Unattached、自身或JoinHandle仍在运行时，在锁外等待changed后复查。
    wait_execution_ended(&self) -> Future<Output = Result<(), ToolError>>
        行为：is_supervisor命中自身时返回InvalidRequest；其他调用在observe_exit后用take_join_failure取走一次监督错误，结果为None时返回成功。
    wait_finished(&self) -> Future<Output = Result<(), ToolError>>
        行为：监督器自身调用返回InvalidRequest，其他调用先cancel。先登记changed再查清理完成或CleanupFailed，等待通知复查或observe_exit完成。后者取走监督错误并用set_error记录；已清理返回成功，仍待清理返回finish_error。
    is_cleanup_complete(&self) -> bool
        行为：
            completed仅供内部清理等待者实时查询；对外只提供活动任务数据，完成后释放缓存。
    list_entry(&self, task_id: &str) -> Option<TaskListEntry>
        行为：持任务shared短锁检查returned且cleanup_complete=false，仅复制id、alias到tool_name及error；has_unread_output为replaced或cursor小于output长度。缓存、cursor及replaced保持原状。
    snapshot(&self, task_id: &str) -> Option<ToolTaskSnapshot>
        行为：在任务shared短锁内原子读取call_id、alias、returned、output及error，cleanup_complete时返回None；状态和脚本读游标保持原值。
    impl Clone
        行为：
            共享同一任务状态、输入与取消能力，仅克隆句柄。

TaskSetShared
    entries: Mutex<BTreeMap<String, ToolTaskHandle>>
    accepting: AtomicBool--register与close_admission共享更新门裁决
    gate: Arc<Mutex<()>>
    revision: Arc<AtomicU64>
    retire: Mutex<Option<TaskRetireObserver>>
    impl Drop：实际集合释放时调用已登记的retire回调，回调至多持有集合弱引用。
TaskChangeObserver = Arc<dyn Fn(u64) + Send + Sync>
TaskRetireObserver = Box<dyn Fn() + Send + Sync>
TaskUpdateContext
    gate: Arc<Mutex<()>>
    revision: Arc<AtomicU64>
    changed: Arc<Mutex<Option<TaskChangeObserver>>>
    same_collection(&self, other: &Self) -> bool
        行为：仅比较集合更新门的共享身份，独立于Entity和地址。
    commit(&self) -> u64
    publish(&self, revision: u64)
        行为：修改生效后仅在已登记变更回调时调用该回调投递。
AgentTaskSnapshot
    address: String
    tasks: Vec<ToolTaskSnapshot>

ToolTaskShared：任务持有数据
    execution_id: String
    turn: Option<String>--构造时固定的显式回合关联
    registrations: TaskScope
    finish: TaskFinish--plugin注入的清理请求，回调至多持有本任务的弱引用
    children: Mutex<TaskChildren>--同时保存子Agent与可重试补偿
    child_cleanup: tokio::sync::Mutex<()>
    retry_cleanup: tokio::sync::Mutex<()>
    changed: Arc<Notify>
    cache_bytes: usize
    cancel: CancellationToken--存活任务取消能力；回合中止仅取消原子裁决时仍等待return的任务，已return后台任务继续运行
    task: Mutex<Supervisor>--初始Unattached，Running(JoinHandle<()>, Waker)，Ended(Option<ToolError>)；取消通过令牌触发，等待监督自行退出
    shared: Mutex<ToolTaskData>--私有；只允许update_task修改同步可见字段，returned与唯一reply同锁裁决
    input: mpsc::Sender<InputBatch>--容量1024批，InputBatch为至少含一项的Vec<(Value, Option<TaskSource>, usize)>::IntoIter，逐条携带值、可选来源和两者总编码字节数
    input_usage: Arc<Mutex<InputUsage>>--messages、bytes，初始均0

SupervisorWake(Arc<Notify>)：attach_task用changed构造共享Waker，Wake::wake调用notify_waiters唤醒所有观察者，仅持有通知对象。

ToolTaskInput：唯一接收端
    batches: mpsc::Receiver<InputBatch>
    current: InputBatch--初始空
    usage: Arc<Mutex<InputUsage>>--同发送端
    recv_from(&mut self) -> Future<Output = Option<(Value, Option<TaskSource>)>>
        行为：current耗尽才调用通道recv等待下一批，断开且读尽返回None，取得输入时返回Some(take_next())。
    recv(&mut self) -> Future<Output = Option<Value>>--等待recv_from后仅取值
    try_recv(&mut self) -> Result<Value, mpsc::error::TryRecvError>--current耗尽才调用通道try_recv取下一批，沿用通道错误；成功从take_next仅取值
    take_next(&mut self) -> (Value, Option<TaskSource>)
        行为：按序取一条并在usage锁内扣减一条及其值与来源的总字节，其余仍占额度；返回值和可选来源。

ToolTaskData：任务查询数据
    output: Vec<serde_json::Value>
    cursor: usize
    replaced: bool--上次查询后发生整体替换时为true，初始false
    call_id: String--正常及强制return使用相同调用关联
    alias: String--正常及强制return使用相同工具入口
    returned: bool--LLM结果已交付时为true；finish仅表示清理操作
    reply: Option<oneshot::Sender<Result<ToolExecuteResponse, ToolError>>>--仅ToolTaskData持有
    error: Option<ToolError>

ToolTaskSnapshot：活跃任务的只读快照，公开纯值类型
    task_id: String
    call_id: String
    alias: String
    returned: bool
    output: Vec<serde_json::Value>--当前保留的完整结构化输出窗口，覆盖cursor前后的内容
    error: Option<ToolError>

TaskListEntry：已return且仍活动的任务轻量纯值
    task_id: String
    tool_name: String--创建任务时实际工具别名
    has_unread_output: bool--仅表示存在待读输出，独立于idle和完成状态
    error: Option<ToolError>--JSON必有nullable
TaskReadResult：增量查询结果
    replaced: bool--true表示本次内容替换此前展示，false表示追加
    output: Vec<serde_json::Value>
    error: Option<ToolError>--仅活任务；finish后查询TaskMissing

ToolExecuteResponse：调用结果，公开类型
    call_id: String
    alias: String
    content: String
    images: Vec<ToolImage>
    failed: bool

ToolImage：工具图片，公开类型
    media_type: String
    data: String--标准base64

ToolExecutionLimits：宿主资源配置
    lua_vm_memory_bytes: usize--仅限制单工具Lua VM分配器，Rust和外部进程沿用各自的内存策略
    cache_bytes: usize--仅限制每任务输出缓冲滚动窗口，task_return结果独立交付
    validate(&self) -> Result<(), ToolError>
        行为：
            要求两项均大于零，由compose将tools.lua_vm_memory_limit和tools.task_output_buffer_window覆盖工具默认值后注入
            本配置仅管理Lua VM内存和输出窗口。输入输出、图片、深度、指令数和队列数量沿用各自规则；任务输入独立受邮箱条数与字节上限约束
            通过Lua::set_memory_limit限制同一个工具Lua状态，覆盖顶层加载、configure及execute
            helper、Rust缓冲和外部进程沿用运行环境的资源策略；输出窗口按cache_bytes独立滚动

ToolConfiguration：Lua配置函数返回的本次时间预算
    timeout_ms: u64
    行为：
        timeout_ms为唯一必填字段；正整数为ToolTask存活毫秒数，0表示持续存活至显式结束或自然退出。
        额外字段、负数及超出可表示范围的时间均报错，时间预算仅取显式配置值。
        ToolTask保存配置确认时确定的deadline；到期取消，等待真实清理后完成。
        宿主与shell沿用任务时间预算，清理等待实际完成；仅configure确认后安装执行能力并调用execute。
ToolTaskHandle::retain_cleanup(&self, close: TaskChildClose) -> Result<(), ToolError>
    行为：在同一清理门内仅于CompleteCleanup前登记可重试补偿；回调至多持有本任务弱引用。任务等待已登记创建监督结束后才完成，因此取消后仍可接收补偿。
ToolTaskHandle::retry_cleanups(&self) -> Future<Output = Result<(), ToolError>>
    行为：克隆id/回调后释放短锁，在锁外await全部补偿，成功项按id移除、失败项保留；全部结果实际返回后再聚合错误。
    CompleteCleanup仅在创建已settled、全部子Agent已关闭且cleanup_retries为空时移除任务；条件校验失败则保留任务并报错。

TaskChildCloseFuture = Pin<Box<dyn Future<Output = Result<(), ToolError>> + Send>>
TaskFinish = Arc<dyn Fn(ToolTaskHandle) -> TaskChildCloseFuture + Send + Sync>
    行为：core把本次实际句柄传给plugin回调；回调立即请求独立清理监督并返回结果等待，调用者Future只等待结果。
TaskChildClose = Arc<dyn Fn() -> TaskChildCloseFuture + Send + Sync>
TaskChildBinding：公开组件，定义于core/src/types.rs，凭证仅支持转移所有权
    parent: Weak<ToolTaskShared>--创建任务的弱引用
    entity: Entity--包含代际的子实体
    closed: bool--初始为false
    confirm_closed(mut self)
        行为：消费凭证，将closed设为true。
    impl Drop for TaskChildBinding
        drop(&mut self)
            行为：仅closed且parent升级成功时，在children短锁内按entity移除回调，锁外释放回调；异步关闭由任务清理流程执行。
ToolTaskHandle::bind_child(&self, entity: Entity, close: TaskChildClose) -> Result<TaskChildBinding, ToolError>
    行为：在任务短锁内核对仍接受子绑定，取消或关闭时返回Closed；完整Entity已登记时返回InvalidRequest，通过检查后登记关闭回调并返回绑定凭证。
ToolTaskHandle::child_close(&self, entity: Entity) -> Option<TaskChildClose>
    行为：按完整Entity克隆已有关闭回调，供创建交接失败时补偿使用。
ToolTaskHandle::retain_child_for_cleanup(&self, entity: Entity, close: TaskChildClose) -> Result<(), ToolError>
    行为：在同一children锁内登记创建失败的补偿关闭能力；CompleteCleanup前即使任务已取消或普通绑定已关闭，仍可登记。
        仅供已登记的在途创建监督使用。任务须等待创建交接结束后才移除。登记只保留补偿回调，Agent交付与子创建受理状态保持原状。
ToolTaskHandle::finish_children(&self) -> Future<Output = Result<(), ToolError>>
    行为：关闭子绑定受理，取本任务全部子关闭回调，请求关闭并等待所有结果；失败项保留供显式finish重试，已成功项移除。
    正在创建的Agent须先由finish_execution等待创建交接；本方法在锁外await实际关闭结果，同步scope撤销仅完成注销。
TaskChildren：core私有共享值
    accepting: bool
    completed: bool
    children: BTreeMap<Entity, TaskChildClose>
    retries: BTreeMap<u64, TaskChildClose>
    next_retry: u64

TaskScope(Arc<ScopeInner>)：Clone + Default + Debug
    bind(&self, revoke: impl FnOnce() + Send + 'static) -> Result<TaskBinding, ToolError>
        行为：在同一短锁内检查closed并登记动作，后续由关闭操作直接触发。
    close(&self)
        行为：锁内一次关闭并take登记集合，锁外调用撤销动作。
    availability(&self) -> Box<dyn Fn() -> bool + Send + Sync>
        行为：只捕获Weak作用域，查询时仅检查实际任务仍存在且作用域开放。
    is_closed(&self) -> bool
ScopeInner
    state: Mutex<ScopeState>
    impl Drop：实际任务共享对象释放的兜底路径调用剩余撤销动作。
ScopeState
    closed: bool
    registrations: BTreeMap<u64, Box<dyn FnOnce() + Send>>
TaskBinding
    scope: Weak<ScopeInner>
    id: u64
    impl Drop：通过Weak作用域移除本项，独立于任务和World的强引用。
ToolTaskHandle
    registration_scope(&self) -> TaskScope
    close_registrations(&self)
    same_task(&self, other: &Self) -> bool
    行为：cancel/complete_cleanup关闭作用域，Return后作用域保持开放；物理清理与撤销登记分开收口。


```

# error

## 类型

公开：
```text
ToolError：工具执行错误
    kind: ToolErrorKind
    message: String
    target_missing: bool--私有，new默认false；worker传输保留，false省略
    at_task_target(self) -> Self--仅kind为TaskMissing置真
    is_missing_target(&self) -> bool--同时检查kind和来源
    for_snapshot(self) -> Self--任务读取、列表及快照去除内部来源
    impl Clone + Display + std::error::Error

ToolErrorKind：错误类别，公开枚举，Clone
    InvalidRequest | AgentMissing | TaskMissing | DuplicateTask | AliasMissing | InvalidArguments | InvalidDefinition
    ReadFailed | Closed | SubmitFailed | WrapperUnavailable | RunnerStartFailed
    RunnerProtocolFailed | ExecutionFailed | OutputTooLarge | Timeout | Cancelled
    TaskPanicked | CleanupFailed | AlreadyReturned | MissingReturn | InputClosed | InputFull | LogFailed

```

# 持有关系

```text
Agent Entity
├── Agent（agent_core）
├── Tools（tool_resource_core）
├── ToolTasks（tool_core）
│   ├── TaskUpdateContext → 通用变更回调
│   └── TaskSetShared → BTreeMap<task_id, ToolTaskHandle>
│       ├── 输出缓存、cursor、return状态与唯一结果回复端
│       ├── Lua输入通道
│       └── TaskScope → 精确注册撤销动作（Weak World）
└── Wrappers与SelectedWrapper（wrapper_resource_core）

mecs全局异步设施
└── supervise_tool
    ├── ToolExecutionContext
    │   └── 与ToolTasks同一原子return及清理能力
    ├── 本次工具及包装器脚本入口
    └── runner监督能力
        ├── 可信supervisor
        ├── 受限worker及后代
        └── 管道和临时文件
```
