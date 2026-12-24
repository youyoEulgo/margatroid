# 伪代码格式

```text
板块：一级标题，一行注明core与plugin文件，不创建空模块。
类型、函数：二级标题，区分公开、crate公开与私有。
类型列出字段；函数列出签名及直接行为。
System分别列出处理事件、接收异步结果、提交任务与产出事件，使用Rust类型和函数名；空项使用None。
属性不写Rust Attribute；持有关系使用树形图。
方法使用下列层级；--仅承载简短说明，执行逻辑写入行为。
method(args) -> xxx
    行为：
        xxx
```

# 板块定义

```text
# lib         core/src/lib.rs；core/src/sync.rs；plugin/src/lib.rs  World更新入口、AgentUpdateContext与插件安装
# components  core/src/components.rs  Agent组件；其他领域组件只引用其core定义
# events      core/src/events.rs  StartAgent、StopAgent及回复类型
# system      plugin/src/system.rs  同步创建实体、挂载组件和回复
# handler     plugin/src/handler.rs  启停处理、回滚和关闭清理
# types       plugin/src/types.rs；plugin/src/lib.rs  关闭操作的内部状态及AgentInstalled安装标记
# types pub   core/src/types.rs；core/src/sync.rs；core/src/queue.rs  操作队列、AgentHandle、公开状态与同步数据
# error       core/src/error.rs  AgentError
```

# lib

## 类型

```text
-- 公开，定义于agent_core
AgentUpdateContext：组件变化和实际来源生命周期探针，公开Resource
    publish: Arc<dyn Fn(&mut World, Entity, AgentUpdateKind) -> Vec<AgentObservationWait> + Send + Sync>
    public: Arc<dyn Fn(Entity, AgentPublicUpdate) + Send + Sync>
    scope: Arc<AtomicBool>
    scopes: Arc<Mutex<BTreeMap<Entity, Arc<AtomicBool>>>>
    new(publish: impl Fn(&mut World, Entity, AgentUpdateKind) -> Vec<AgentObservationWait> + Send + Sync + 'static, public: impl Fn(Entity, AgentPublicUpdate) + Send + Sync + 'static) -> Self
    scoped(&self, owner: Entity) -> Self
        行为：共享publish/public，为当前Entity取得独立存活scope；SourcesClosing和Removed时退休该scope。
    update_public(&self, owner: Entity, value: AgentPublicUpdate)
        行为：scope仍存活才执行public回调，工具、包装器、模型、Driver状态和通知通过此入口提交纯公共值，不借用World。
    notify(&self, world: &mut World, owner: Entity, kind: AgentUpdateKind) -> Vec<AgentObservationWait>
        行为：调用装配方注入的回调，core不引用客户端或其他core；普通Changed及Removed不产生异步清理等待。
    impl Resource + Clone

WorldAgentExt：Agent状态和回合的统一更新入口
    agent_set_driver_state(&mut self, entity: Entity, state: Option<Value>) -> Result<(), AgentError>
        行为：调用方须先验证真实创建任务执行身份。取public_context，Some值经validate_public_json；仅新旧Option不等时克隆到Agent.driver_state，再调用context.update_public(entity, DriverState(state))，不发Changed。None清除。
    agent_notify(&mut self, entity: Entity, value: Value) -> Result<(), AgentError>
        行为：取public_context并validate_public_json，每次成功均调用context.update_public(entity, Notification(value))，不保存、不发Changed。
    agent_ready(&mut self, entity: Entity) -> Result<(), AgentError>
        行为：调用Agent.mark_ready()，实际变化后释放组件借用并调用AgentUpdateContext::notify(Changed)。
    agent_start_turn(&mut self, entity: Entity) -> Result<String, AgentError>
        行为：仅Running受理；已有turn返回原值，否则生成进程内唯一turn并经统一入口提交Changed。
    agent_finish_turn(&mut self, entity: Entity, turn: &str) -> Result<(), AgentError>
        行为：仅Running且当前turn为空或匹配时成功，清空实际turn后通知Changed；不在core等待推理或任务。
    agent_abort_turn(&mut self, entity: Entity, turn: &str) -> Result<(), AgentError>
        行为：仅Running且turn匹配时清空并通知Changed，调用方plugin再取消该回合执行。
    agent_set_turn(&mut self, entity: Entity, turn: Option<String>) -> Result<(), AgentError>
        行为：统一校验并提交turn改变，实际变化后经同一探针发布，不绕过状态与turn约束。
    agent_set_session_extension(&mut self, entity: Entity, instance: &str, value: Option<String>) -> Result<(), AgentError>
        行为：核对Agent仍为指定运行实例且状态为Starting或Running；仅实际变化时先调用已安装的session_persistence(value.as_deref())，成功后替换内存session_extension，再经publish_changed调用同一更新上下文；提交失败直接返回错误，内存与发布均不变。None清除，重复相同值不提交、不发布。
    agent_state(&self, entity: Entity) -> Result<&AgentState, AgentError>
    agent_begin_close(&mut self, entity: Entity) -> Result<(), AgentError>
        行为：调用Agent.begin_close，状态实际改变后notify(Changed)，同步关闭ready/wake并清turn。
    impl WorldAgentExt for World

-- 私有，定义于agent_core
public_context(world: &World, entity: Entity) -> Result<AgentUpdateContext, AgentError>
    行为：通过agent_state确认Agent存在，否则AgentMissing；Closing或缺上下文返回StateRejected，否则克隆World中的AgentUpdateContext。
validate_public_json(value: &Value) -> Result<(), AgentError>
    行为：fits递归检查对象值及数组元素，每进入容器消耗一层，最多32层；再以serde_json::to_writer写入Budget(64 * 1024)，每次write按字节数checked_sub，超额报WriteZero，flush直接成功。超深或写入失败返回InvalidRequest。

-- 公开，定义于agent_plugin
AgentPlugin：Agent启动插件
    schedule: String
    sync: AgentUpdateContext
    new(sync: AgentUpdateContext) -> Self
        行为：默认UPDATE，保存必需探针。
    with_schedule(self, schedule: impl Into<String>) -> Self
    impl Plugin for AgentPlugin
        build(self, app: &mut App)
            行为：核对运行设施及schedule，插入私有AgentInstalled，在同一schedule依次注册：
                core_plugin::system(agent_close_system).on::<AgentCloseEvent>()
                core_plugin::system(stop_agent_system).on::<StopAgent>()
                core_plugin::system(start_agent_system).on::<StartAgent<AgentStorage>>()
```

# components

## 类型

```text
-- 公开，定义于agent_core
Agent：Agent自身运行组件
    memory_revision: Arc<AtomicU64>--实例内从0开始
    memory_notifier(&self, owner: Entity, context: &AgentUpdateContext) -> Arc<dyn Fn()+Send+Sync>
        行为：捕获scoped(owner)和共享计数器。指针变更提交后递增，发布MemoryChanged，不重取正文。
    operations: AgentQueue--每个Agent独立创建，begin_close和Drop调用close
    operations(&self) -> &AgentQueue--借用当前实例队列
    workspace: Entity--所属Workspace实体
    parent: Entity--实际创建者，Workspace或Agent实体；完整Entity包含generation
    task_id: String--创建者parent的ToolTasks中实际启动任务id，不是模型call_id
    creator_execution_id: Option<String>--new时None，仅创建时从绑定任务取得
    driver_state: Option<Value>--new时None，仅当前运行实例持有
    instance: String--本次Agent运行的唯一身份，用于迟到结果校验
    project_root: PathBuf--Driver传入并经校验的完整实际工作目录
    state: AgentState--启动、运行、关闭
    turn: Option<String>--当前回合，仅约束显式携带turn的调用
    session_identity: String--稳定缓存身份，独立于instance，由plugin从存储恢复
    session_extension: Option<String>--会话级不透明数据，由plugin从存储恢复
    session_persistence: Option<AgentSessionPersistence>--plugin注入的同步提交能力，独立内存Agent为None
    ready: tokio::sync::watch::Sender<AgentReadyState>--初始化Pending，关闭时立即置Closed
    wake: Arc<Mutex<AgentWakeSlot>>--wake槽位，独立于Driver Lua VM
    new(workspace: Entity, parent: Entity, task_id: String, project_root: PathBuf) -> Self
        行为：同步独立创建唯一instance和内存session_identity、Starting、turn=None、session_extension=None、session_persistence=None及两个槽位；不读取文件或其他领域组件。
    instance(&self) -> &str
        行为：返回本次运行身份；不能由旧调用方覆盖。
    with_session_state(self, identity: String, extension: Option<String>, persistence: AgentSessionPersistence) -> Self
        行为：消耗尚未发布的Agent，安装已加载identity、extension及提交回调；不调用回调或通知。
    session_identity(&self) -> &str--读取稳定缓存身份，不随runtime instance改变
    session_extension(&self) -> Option<&str>--读取会话的不透明扩展
    task_owner(&self) -> (Entity, &str)
        行为：返回parent及task_id，只定位真实创建任务，不从地址字符串猜测任务归属。
    with_creator_execution_id(mut self, execution_id: String) -> Self--写入Some(execution_id)并返回自身
    creator_execution_id(&self) -> Option<&str>--借用已记录执行身份
    driver_state(&self) -> Option<Value>--克隆当前状态
    mark_ready(&mut self) -> Result<bool, AgentError>--crate私有
        行为：Starting转为Running并将ready槽位置为Ready；Running重复调用成功；Closing拒绝。公开修改经WorldAgentExt调用，在释放组件借用后通知探针。
    begin_close(&mut self) -> bool--crate私有
        行为：置Closing、清turn、ready置Closed并关闭wake；返回是否实际变化。
    set_turn(&mut self, turn: Option<String>) -> Result<bool, AgentError>--crate私有
        行为：校验当前状态，改变turn返回true，相同值返回false；经WorldAgentExt调用并发布实际变化。
    impl std::fmt::Debug for Agent--输出组件字段，省略提交回调
    impl Component for Agent

AgentSessionPersistence = Arc<dyn Fn(Option<&str>) -> Result<(), AgentError> + Send + Sync>
```

# events

## 类型

```text
-- 公开，定义于agent_core
StartAgent<P>：Driver注入方法发出的Agent实体创建事件
    workspace: Entity
    parent: Entity--真实工具发起者
    task_id: String--parent的ToolTasks内实际创建任务id
    address: String--根据真实父节点与选定节点名确定的完整节点路径
    project_root: PathBuf--Driver传入的完整实际工作目录
    ui_path: PathBuf--Driver指定的实际UI来源
    persistence: P--已连接的持久化组件；plugin使用storage_core::AgentStorage
    reply: Arc<Mutex<Option<oneshot::Sender<Result<AgentHandle, AgentError>>>>>
    impl<P: Send + Sync + 'static> Event for StartAgent<P>

StopAgent：关闭目标Agent所属启动任务的事件
    entity: Entity--目标Agent的完整代际实体
    reply: Arc<Mutex<Option<oneshot::Sender<Result<(), AgentError>>>>>
    impl Event for StopAgent
```

# system

## 函数

```text
-- crate公开
agent_close_system(world: &mut World)
    处理事件：AgentCloseEvent
    接收异步结果：None
    提交任务：Begin经handle_agent_close提交close_agent监督
    产出事件：None；监督按进度发送CloseSources和Remove
    行为：逐项调用handle_agent_close。

start_agent_system(world: &mut World)
    处理事件：StartAgent<storage_core::AgentStorage>
    接收异步结果：None
    提交任务：retain_and_rollback中的独立异步补偿--仅创建后绑定/发布失败或原reply丢失
    产出事件：None
    行为：接收StartAgent并从原reply短锁take唯一AgentReply；已被认领则跳过；校验Workspace仍Running、parent仍存活。parent为Workspace时必须等于event.workspace，为Agent时其workspace必须等于event.workspace；其他实体不能作为Agent创建父节点。
        核对parent的ToolTasks中task_id存在、未取消且仍允许绑定子Agent；在本System回复前绑定，事件不可伪造跨Workspace任务归属。
        校验address的父节点对应完整parent，并检查地址未占用；检查event.persistence是已打开的存储，不在本System打开数据库。
        调用storage_core::read_session_state(&event.persistence)，失败以StartFailed回复且不创建或发布实体。
        同步建立实体，调用register_address，失败则销毁新实体并回复StateRejected。使用Agent::new(workspace, parent, task_id, project_root).with_creator_execution_id(parent_task.execution_id().to_owned()).with_session_state加载identity、extension，安装持有存储克隆的回调；回调调用storage_core::write_session_extension，失败转StateRejected。挂载返回的Address及已恢复的Agent。
        同步挂载Tools::new()、ToolTasks::new()、inference_core::ActiveInference::default()以及event.persistence。
        在plugin构造AgentHandle；通过tool_core::ToolTaskHandle::bind_child登记关闭回调，将返回的TaskChildBinding挂载到新实体，再发布和回复；parent任务已关闭时立即安排关闭新实体，不返回可用Agent。
        组件全部就绪后依次notify(Installed)和notify(SourcesInstalled { ui_path: Some(event.ui_path) })，对象观察通过注入回调建立。
        首次安装的完整Entity没有旧来源，Installed和首次SourcesInstalled回调必须返回空等待；来源替换仅由既有实体的独立异步受理流程完成，不把等待塞进本System。
        bind_child拒绝或组件安装后失败时，调用retain_and_rollback保留补偿能力；受理后等待close实际完成再回复Err，提交拒绝则报告清理失败。
        创建监督在收到上述错误reply前始终持有节点操作凭证；不是先回复错误再后台清理。接收端丢失时也独立执行同一关闭监督，不丢弃新实例。
        成功通过原reply返回AgentHandle；Sender接收者已丢失也由创建监督关闭刚创建的实体。
        只经storage_core读取已打开存储中的会话状态，不打开数据库、不启动Driver Lua VM；core事件以泛型P承载存储，agent_core不依赖storage_core。

stop_agent_system(world: &mut World)
    处理事件：StopAgent
    接收异步结果：None
    提交任务：AsyncRuntimeHandle::spawn(Future<Output = ()>)
    产出事件：None
    行为：接收StopAgent，按完整代际entity直接读取Agent及自身Address；实体失效或任一组件缺失返回AgentMissing，不按地址重新定位。
        从Agent读取parent、task_id，核对parent的实际Address与自身Address的父路径一致；从parent.ToolTasks按task_id取得唯一ToolTaskHandle。父地址缺失、不匹配或任务查找失败返回StopFailed。
        handle_stop_agent用Reply::new包装原回复，克隆交给异步任务等待finish()；提交拒绝由保留端回复CleanupFailed。子Agent清理调用AgentHandle.close，不再发送StopAgent。
        任务及生命周期绑定的Agent全部实际关闭后回复Ok(())；失败回复AgentError。目标及任务均在World同步阶段按完整Entity核对，Future不借用World。

```

# handler

## 函数

```text
-- crate公开
handle_agent_close(world: &mut World, event: AgentCloseEvent)
    行为：Begin调用prepare_close；准备失败直接finish_close发布错误；否则runtime.spawn独立监督，catch_unwind将panic转CleanupFailed，提交拒绝同样通过finish_close发布失败。
        CloseSources读取AgentUpdateContext并notify(SourcesClosing)，reply.send返回等待集合或错误。
        Remove缺少Agent时回复CleanupFailed；否则取出可选TaskChildBinding，调用agent_core::remove_agent，返回后对持有的绑定调用confirm_closed并回复Ok(())。
handle_stop_agent(world: &mut World, request: StopAgent)
    行为：认领回复，执行stop_agent_system所述查找与任务提交。
handle_start_agent(world: &mut World, request: StartAgent<AgentStorage>)
    行为：执行同步校验及read_session_state；读取失败在spawn前返回错误。创建Agent并通过with_session_state安装已加载会话和调用write_session_extension的提交回调，再挂载实体和绑定；从AgentInstalled取sync，并从World取得RuntimeEventSender，创建CloseControl和AgentHandle。
        notify安装发生panic或返回非空清理等待时，把等待存入CloseControl.observations并走retain_and_rollback，不在System内await。
```

```text
-- 私有
retain_and_rollback(runtime: &AsyncRuntimeHandle, parent: ToolTaskHandle, handle: AgentHandle, reply: Option<AgentReply>, failure: AgentError)
    行为：parent.retain_child_for_cleanup保留关闭能力，runtime.spawn独立任务等待handle.close后回复原错误或合并清理错误；提交拒绝用保留的Reply报告CleanupFailed，无回复端则tracing记录。
request_close(sender: RuntimeEventSender, entity: Entity, control: Arc<CloseControl>) -> AgentCloseFuture
    行为：立即订阅result，在status短锁中裁决Idle/Failed转Running、Closed直接成功；Running只共享本次结果。
        转Running时通过sender.send_event投递AgentCloseEvent::Begin { entity, control }。
        返回Future只等待watch，取消或丢弃等待不取消已排队关闭监督；Failed后显式close可重试。
finish_close(control: &CloseControl, result: Result<(), AgentError>)
    行为：同步更新status与watch为Closed或Failed。
prepare_close(world: &mut World, entity: Entity) -> Result<CloseContext, AgentError>
    行为：校验完整Entity，实体或Agent组件已不存在则返回CleanupFailed；agent_begin_close关闭受理，取得AgentQueue克隆、任务集合、实际推理和存储句柄。
        tasks.close_admission后同步取消全部任务，推理retire_source并cancel；返回CloseContext { drain, tasks, inference, storage }。
close_agent(sender: RuntimeEventSender, entity: Entity, control: Arc<CloseControl>, context: CloseContext) -> Future<Output = Result<(), AgentError>>
    行为：World外依次等drain、推理，再join_all所有自身任务finish，汇总清理错误。
        不关闭Agent.parent内的创建任务；只清理本实体拥有的任务，避免父任务finish与Agent关闭形成回路。
        执行收口成功后通过Reply::channel()发送AgentCloseEvent::CloseSources，将返回等待并入control.observations，take后join_all；监控及当前blocking读取全部真实退出才继续。
        spawn_blocking执行storage_core::close_storage并等待成功；所有克隆统一拒绝后续访问，不以drop一个Arc代替关闭。
        最后发送AgentCloseEvent::Remove并等待Reply确认；不移动或删除目录。

```

# types

## 类型

```text
-- 私有，定义于agent_plugin
AgentCloseEvent：Clone + Event
    Begin { entity: Entity, control: Arc<CloseControl> }
    CloseSources { entity: Entity, reply: Reply<Result<Vec<AgentObservationWait>, AgentError>> }
    Remove { entity: Entity, reply: Reply<Result<(), AgentError>> }
AgentInstalled：plugin内部Resource
    sync: AgentUpdateContext
CloseControl
    status: Mutex<CloseStatus>
    result: watch::Sender<CloseStatus>
    observations: Mutex<Vec<AgentObservationWait>>--安装或关闭返回的监控收口等待，由独立监督消费
    new() -> Arc<Self>
CloseStatus：Clone
    Idle | Running | Failed(AgentError) | Closed

```

# types pub

## 类型

```text
-- core/src/queue.rs
OperationMode：Serial | Concurrent
AgentQueue(Arc<Inner>)：Default + Clone
    admit<T: Send + Sync + 'static>(&self, id: &str, identity: &Arc<T>) -> Result<OperationPermit, AgentError>
        行为：锁内拒绝关闭、空白或重复id；登记id、身份弱引用并排入FIFO，返回未结算凭证。
    owns<T: Send + Sync + 'static>(&self, id: &str, identity: &Arc<T>) -> bool
        行为：队列未关闭、id已启动且分配地址相同时为真。
    close(&self)--关闭受理，锁外取消队列令牌
    pending(&self) -> usize--待分派数
    active(&self) -> usize--全部登记数减待分派数
    is_serial(&self) -> bool--当前是否有串行持有者
    drain(&self) -> Future<Output = Result<(), AgentError>>
        行为：先登记Notify等待再检查entries，清空后返回首个清理失败或成功。
OperationPermit：不可克隆，queue: AgentQueue、id: String、settled: bool
    try_start(&mut self, mode: OperationMode, wake: impl FnOnce() + Send + Sync + 'static) -> bool
        行为：重复启动返回false。已有串行持有者或非队首时替换唤醒回调并返回false。队首获准则出队并登记模式，Concurrent立即在锁外唤醒后继。
    cancel_token(&self) -> CancellationToken--取得队列子令牌
    finish(self, failure: Option<AgentError>)--调用release
    release(&mut self, failure: Option<AgentError>)
        行为：标记已结算，移除登记及待分派id或释放串行权，记录首个错误。锁外通知排空及可运行的后继。
    impl Drop--未结算则以CleanupFailed释放
Inner：私有，state: Mutex<State>、cancel: CancellationToken、changed: Notify
State：私有，closed和serial初始false，pending: VecDeque<String>、entries: BTreeMap<String, Entry>、failure: Option<AgentError>
    next_wake(&mut self) -> Option<Wake>--无串行持有者时取走队首的唤醒回调
Entry：私有，identity: Weak<dyn Any + Send + Sync>、mode: Option<OperationMode>、wake: Option<Wake>
Wake = Box<dyn FnOnce() + Send + Sync>
```

```text
-- 公开，定义于agent_core
AgentReply = oneshot::Sender<Result<AgentHandle, AgentError>>
AgentObservationWait = Pin<Box<dyn Future<Output = Result<(), AgentError>> + Send>>
AgentUpdateKind
    Installed--组件装配完成，初始化状态与集合观察
    Changed--状态、turn或已提交会话扩展实际改变
    SourcesInstalled { ui_path: Option<PathBuf> }--实际持久化组件及可选UI来源已就绪
    SourcesClosing--来源失效、取消监控并返回真实结束等待
    Removed--实体已销毁，移除视图和网络来源

AgentReadyState：Clone + Copy
    Pending | Ready | Closed

AgentPublicUpdate
    DriverState(Option<Value>) | Notification(Value) | MemoryChanged(u64) | Tools(Vec<PublicToolInfo>) | Wrappers(Vec<(String, PathBuf)>) | Wrapper(Option<String>) | Model(Option<PublicModelInfo>)
PublicToolInfo
    alias: String
    script_path: PathBuf
    description: String
    input_schema: serde_json::Value
    owner_task_id: Option<String>
    binding: Option<serde_json::Value>
PublicModelInfo
    id: String
    model: String
    provider: String
    api_type: String
    context_window_tokens: u64
    thinking: Option<String>
    reasoning_effort: Option<String>

AgentState
    Starting--组件已挂载，等待ready；无turn调用可受理
    Running--ready已完成；有turn调用必须与当前有效turn一致，无turn调用不要求伪造回合
    Closing--关闭已开始，拒绝新执行及ready，实际清理完成后销毁实体

AgentWakeSlot
    sender: Option<(u64, oneshot::Sender<()>)>--等待代号与唤醒端
    next_waiter: u64--递增等待代号，取消guard只能清理自己登记的代号
    pending_wake: bool--无人等待时保留一次唤醒
    waiter: Option<u64>--当前等待代号，发送唤醒后仍保留到本等待guard退出
    closed: bool--关闭后拒绝新等待和唤醒
    new() -> Self
        行为：同步创建空槽位，pending_wake及closed为false，waiter=None，next_waiter初始0，每次checked_add(1)产生等待代号。
    wake(&mut self) -> Result<(), AgentError>
        行为：已关闭则返回错误；存在等待者则唤醒，否则记录pending_wake；重复唤醒合并。
    wait(slot: Arc<Mutex<Self>>) -> Future<Output = Result<(), AgentError>>
        行为：已关闭或已有等待者时返回错误；pending_wake为true时消费并立即成功，否则创建oneshot并等待唤醒。
            等待guard只在waiter仍等于自己代号时清空waiter及对应sender；唤醒take sender不清除代号，避免取消旧等待时误删新等待。不持锁跨await。
    close(&mut self)
        行为：置closed，清空pending_wake并释放sender，使正在等待者结束并返回关闭错误。

AgentCloseFuture = Pin<Box<dyn Future<Output = Result<(), AgentError>> + Send>>

AgentHandle：Agent实体的关闭句柄
    entity: Entity--私有，完整Entity，包含generation
    ready: tokio::sync::watch::Receiver<AgentReadyState>--私有，对应Agent的ready槽位
    close: Arc<dyn Fn() -> AgentCloseFuture + Send + Sync>--私有，由agent_plugin注入的关闭能力
    new(entity: Entity, ready: tokio::sync::watch::Receiver<AgentReadyState>, close: impl Fn() -> AgentCloseFuture + Send + Sync + 'static) -> Self
        行为：保存实体身份、ready观察及调用方提供的关闭能力，不创建实体、不挂载组件。
    entity(&self) -> Entity
        行为：返回本句柄对应的实际Entity。
    wait_ready(&self) -> Future<Output = Result<(), AgentError>>
        行为：克隆ready接收端；Ready时成功，Pending等待，Closed或发送端关闭时返回错误；实体Closing但尚未销毁也能结束等待。
    close(&self) -> AgentCloseFuture
        行为：调用已注入能力立即请求受监督关闭，返回结果等待；重复请求共享当前执行，失败允许显式重试，core不读其他组件或发停止事件。
    impl Clone for AgentHandle
        行为：共享同一实际Agent的关闭能力，不创建或复制实体。
```

# error

## 类型

```text
-- 公开，定义于agent_core
AgentError：Agent创建或关闭错误
    kind: AgentErrorKind
    message: String--地址校验、实体创建或实际清理的失败说明
AgentErrorKind
    InvalidRequest | AgentMissing | StateRejected | StartFailed | StopFailed | CleanupFailed | ReplyClosed
    impl Clone + Debug
    impl Display + std::error::Error
```

# 持有关系

```text
World
└── Agent Entity
    ├── Address（address）
    ├── Agent（agent_core）
    │   ├── workspace、parent: Entity
    │   ├── task_id、instance、session_identity: String
    │   ├── creator_execution_id: Option<String>
    │   ├── memory_revision: Arc<AtomicU64>
    │   ├── driver_state: Option<Value>
    │   ├── session_extension: Option<String>
    │   ├── session_persistence: Option<AgentSessionPersistence> → AgentStorage克隆（plugin注入）
    │   ├── project_root: PathBuf
    │   ├── state: AgentState
    │   ├── turn: Option<String>
    │   ├── ready槽位
    │   ├── wake槽位
    │   └── AgentQueue → Arc<Inner>（agent_core）
    ├── Tools（tool_resource_core）
    ├── ToolTasks（tool_core）
    ├── TaskChildBinding（tool_core）→ 创建任务的弱引用
    ├── ActiveInference（inference_core）
    └── AgentStorage（storage_core）

StartAgent<P>
├── workspace: Entity
├── parent: Entity
├── task_id: String
├── address: String
├── project_root、ui_path: PathBuf
├── persistence: P
└── reply: Arc<Mutex<Option<oneshot::Sender<Result<AgentHandle, AgentError>>>>>

StopAgent
├── entity: Entity
└── reply: Arc<Mutex<Option<oneshot::Sender<Result<(), AgentError>>>>>

调用方
└── AgentHandle（agent_core）
    ├── entity: Entity
    ├── ready观察接收端
    └── 关闭能力（agent_plugin注入）
        └── CloseControl
            └── 完整Entity、RuntimeEventSender及独立关闭监督状态

AgentUpdateContext
└── 注入回调 → plugin内的版本化公共视图及实际监控归属
```
