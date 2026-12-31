# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，只为有内容的板块建立模块。
类型、函数使用二级标题，列出字段、签名和直接行为。
System区分事件、提交的Future和oneshot回复，使用Rust名称，空项为None。
逻辑写入对应函数或方法的行为；持有关系使用树形图。
方法使用下列层级；--仅承载简短说明，执行逻辑写入行为。
method(args) -> xxx
    行为：
        xxx
```

# 板块定义

```text
-- Agent Execution：下列文件映射和伪代码默认对应现行实现。
-- Lua接口描述使用宿主名称；Rust实现与公开类型以各自文件映射为准。
```

```text
# lib         core/src/lib.rs；plugin/src/lib.rs  公开导出、标识符、插件安装
# components  plugin/src/gateway.rs  目标载荷队列
# events      plugin/src/gateway.rs；plugin/src/control.rs  请求、解锁和回合完成
# system      plugin/src/system.rs；plugin/src/control.rs  定向调度和结束回合
# handler     plugin/src/gateway.rs；plugin/src/control.rs；plugin/src/data.rs；plugin/src/evaluate.rs；plugin/src/handler.rs  受理、控制、存储、求值与领域交接
# types       core/src/expression.rs；plugin/src/gateway.rs；plugin/src/data.rs；plugin/src/evaluate.rs；plugin/src/handler.rs  私有节点、监督载荷、页来源、预算、领域分派与工具回复
# types pub   core/src/types.rs；core/src/expression.rs；core/src/invocation.rs；core/src/gateway.rs  来源、读取计划、效果与调用边界
# error       core/src/error.rs；core/src/gateway.rs；core/src/invocation.rs  解析、执行和阶段错误
```

# lib

## 函数

```text
validate_identifier(value: &str) -> Result<(), ExecutionError>
    行为：首字节为ASCII字母或下划线，后续允许ASCII字母、数字、下划线和连字符，否则invalid返回ParseFailed。
```

## 类型

```text
ExecutionPlugin { schedule: String }
    new() -> Self -- default取RuntimePlugin::UPDATE
    with_schedule(self, schedule: impl Into<String>) -> Self -- 替换调度名
    build(self, app: &mut App)
        行为：要求RuntimeHandle、AsyncRuntimeHandle，只允许安装一次，调度须已存在且为UPDATE或POST_UPDATE。
        插入InstalledExecution标记并调用gateway::install；同调度安装execution_system监听Incoming和QueueUnlocked，finish_system只监听Finish。
InstalledExecution -- Resource
```

# components

## 类型

```text
Waiting(VecDeque<Pending>) -- 目标实体的Component，首次受理创建
Pending { call: Call, permit: OperationPermit, _identity: Arc<()> }
```

# events

## 类型

```text
Incoming(Mutex<Option<Call>>) -- ExecutionGateway投递，accept取一次
QueueUnlocked(Entity) -- 队首许可的解锁回调投递，仅重试指定目标
Finish { target: Entity, turn: String, cancel: CancellationToken, reply: async_runtime_plugin::Reply<Outcome> }
    -- 在等待所关联ActiveInference结束后投递
```

# system

## 函数

```text
execution_system(world: &mut World)
    行为：以BTreeSet收集QueueUnlocked目标，accept追加新受理目标，仅对集合中的目标逐个dispatch。
finish_system(world: &mut World)
    行为：取Finish的实体、回合、取消令牌和回复。已取消则回复Cancelled；否则调用agent_finish_turn并回复实际结果。
```

# handler

## 函数

```text
gateway::install(app: &mut App)
    行为：插入ExecutionGateway，两种回调捕获World事件发送器，将各自action和reply封装为同一个Incoming。
handler::validate_identity(world: &World, target: Entity, source: &ExecutionSource) -> Result<Option<CancellationToken>, ExecutionError>
    行为：目标Agent为Starting或Running。外部身份至多512字节，trim后至少一个字符，控制字符或取消状态触发SourceInvalid。
        实体须存活且Address匹配；任务实例查ToolTasks的execution_id、取消与清理状态；VM核对owner与start_id。实例缺省时返回None。
gateway::validate(world: &World, call: &Call) -> Result<CancellationToken, MessageFailure>
    行为：调用已取消或回复端关闭时校验失败；validate_identity须返回有效令牌；实体为目标Workspace或同Workspace的Agent。
gateway::accept(world: &mut World, targets: &mut BTreeSet<Entity>)
    行为：逐个取Incoming，validate后以id和独立身份向Agent.operations().admit申请许可，失败直接回复，成功推入目标Waiting并记录目标。
gateway::dispatch(world: &mut World, target: Entity)
    行为：只对队首try_start，Execute与FinishTurn用Concurrent，其余Serial；队首等待时登记QueueUnlocked回调并返回。
        取出已启动载荷，重验来源、许可令牌和AgentStorage。预先向AsyncRuntimeHandle提交监督Future，提交成功后才启动领域工作。
        Evaluate捕获ResourceRoots并用默认读取限制调用evaluate_storage；Invoke 在串行位内准备，其他 Host 将来源交 control::prepare。
        Execute 和 Invoke 调用 handler::prepare_invocation，步骤成功后spawn_blocking调用data::save_invocation，确定的消息准入失败保留InvalidMessage，实际存储或线程失败返回CommitUnknown。
        经oneshot把准备结果、回复端及许可交给监督者并继续尝试队首；交接失败以CleanupFailed调用settle。
        Future等待准备结果；调用者或来源取消时取消操作令牌并继续等原工作，捕获panic为CleanupFailed。
        将工作结果原样交给settle，回复后释放操作许可。
gateway::settle(reply: Reply, permit: OperationPermit, outcome: Outcome)
    行为：交付对应类型回执，finish许可；CleanupFailed或CommitUnknown记为Agent清理失败。
control::prepare(world: &mut World, target: Entity, storage: AgentStorage, source: &ExecutionSource, cancel: CancellationToken, action: HostAction) -> Result<Work, MessageFailure>
    行为：取目标Agent。Ready、StartTurn调用Agent入口。FinishTurn若有对应推理则等待wait_finished，提交Finish并等回复，否则直接agent_finish_turn。
        creator闭包按task_owner取ToolTasks句柄，核对creator_execution_id，要求任务取消标志和清理完成标志均为假。
        SetSyncPayload、Notify要求creator有效且来源实体为agent.parent()、执行实例与句柄一致，校验失败时返回错误；分别调用agent_set_sync_payload、agent_notify。
        Send、DriverSend要求目标为Running，取得creator句柄后在阻塞线程构造批次。Send要求序列已物化、至少一条且全为User，逐条转JSON；DriverSend将单个Value装入批次。
        检查取消后调用句柄send_batch，保留投递错误类别；线程失败返回CommitUnknown。
        SetModel解析校验InferenceParameters和ModelRoutes，通过AgentInferenceConfig.set或ModelObserverFactory创建并发布当前配置。
        SetWrapper检查已导入路径，缺失组件时经WrapperObserverFactory绑定，调用wrapper_select。None取消选择。选择只更新组件。导入交给import。
        其余动作在有AgentUpdateContext时取得memory_notifier。spawn_blocking检查取消后调用data::execute并带回输出和changed；仅成功且changed时调用已有通知闭包。线程失败返回CommitUnknown。
control::import(world: &World, owner: Entity, address: String, alias: String, wrapper: bool, cancel: CancellationToken) -> Result<Work, MessageFailure>
    行为：验证别名、资源类型、根和现有登记冲突；阻塞线程resolve_file后检查取消，提交ImportTool或ImportWrapper并等真实oneshot。
data::deferred(storage: &AgentStorage, pages: MessageSequence<PageRef>) -> MessageSequence
    行为：克隆存储句柄，将页引用序列装入Arc<Batch>，按长度调用MessageSequence::deferred，正文延迟读取。
data::pointers(storage: &AgentStorage, pages: &PageStore, messages: MessageSequence) -> Result<MessageSequence<PageRef>, StorageError>
    行为：在调用方的with_pages内遍历entries。Stored来源须可下转为Batch、same_database成立且偏移有效，直接取PageRef，否则InvalidRequest。
        Inline按Arc::as_ptr去重并记录新项下标；有新项才批量pages.save。按原次序合并已有引用和新页引用，保留重复位置，全程沿用当前存储锁。
data::save_invocation(storage: &AgentStorage, result: MessageSequence) -> Result<MessageSequence, MessageFailure>
    行为：单条Assistant的工具调用列表为空且满足以下任一条件时，只返回内存中的临时结果，有usage时单独调用record_usage：
            stop_reason缺省，正文缺省或trim后为空。
            stop_reason为completed，正文、推理和用量均缺省。
        其余带usage的单条Assistant调用save_with_usage合并提交，其他结果经with_pages调用save。InvalidRecord转InvalidMessage并在单条Assistant时保留request_id，其他存储失败经failed返回，成功返回deferred封装的结果。
data::execute(storage: &AgentStorage, action: HostAction, changed: &mut bool, cancel: &CancellationToken) -> Result<HostOutput, MessageFailure>
    行为：changed初值仅BlockEdit、Snapshot、Restore为真。局部write在一次with_pages内先读index_changes，读取成功才执行操作；操作成功后再次读取，计数改变或复读失败时设置changed为真，否则为假。
        Create、Set、Append、Insert、Remove、Clear、Move、Take经write执行。Create把名称数组一次交给create_blocks，只有提交成功且有变更才通知一次；Set、Append、Insert先用pointers取得引用，再调用set、append、insert。
        Remove调用remove，Clear用空引用序列set，Move调用move_all。Take在一次with_pages内用first取首条，有首项才edit删除，返回deferred封装的零或一条消息。
        BlockRead调用read_block_versioned(storage, block)，交付{messages, revision}；BlockEdit只接受已物化的零或一条消息，经rows转JSON，调用edit_block_message按版本与零基下标替换或删除。
        Snapshot传可选名称给snapshot_block；Snapshots返回read_block_snapshots的值；Restore按id调用restore_block。范围均为目标Agent的全部Block。
        ConfigRead返回有效配置生成的TOML及版本{content,revision}，ConfigUpdate将完整编辑文本和期望版本交存储校验，只保存字段差异，不自动切换运行中的模型或包装器。
        ConfigGet读表转JSON，ConfigSet转换为TOML，ConfigDelete按路径屏蔽字段（包括默认值），ConfigReset移除本地覆盖以恢复默认值；只确认成功时返回true，数据操作范围外的动作返回UnsupportedAction。
evaluate_storage(expression: Expression, roots: ResourceRoots, limits: PromptReadLimits, cancel: CancellationToken, storage: AgentStorage) -> Future<Result<MessageSequence, ExecutionError>>
    行为：一次spawn_blocking内先按expression.references()读取去重的Resource，resource解析路径并读文件，Budget::charge按JSON累计扣减64 MiB，此阶段在存储锁外执行。
        在一次with_pages内调用expression.eval_ranges。长度闭包取pages.block_len或资源长度；读取闭包仅对命中区间调用pages.read_range并data::deferred，资源按区间slice。求值前后和每次来源访问前check取消。存储错误返回StorageFailed，线程失败返回CleanupFailed。
evaluate(expression: Expression, roots: ResourceRoots, limits: PromptReadLimits, cancel: CancellationToken, read_block: FnMut(&str) -> Result<MessageSequence, ExecutionError> + Send + 'static) -> Future<Result<MessageSequence, ExecutionError>>
    行为：spawn_blocking调用expression.eval_with，求值前后及读取各来源前检查取消。Block调用闭包；Resource从roots.message解析路径后调用read_message_resource，分别映射SourceInvalid、InvalidMessage。
        仅已物化来源用serde_json::to_writer累计扣减64 MiB预算，超额返回InvalidRange；延迟序列原样传递。线程失败返回CleanupFailed。
handler::prepare_invocation(world: &World, id: String, target: Entity, cancel: CancellationToken, step: Arc<Invocation>, input: MessageInput, storage: AgentStorage, prepared: Option<oneshot::Sender<()>>) -> Work
    行为：捕获 Dispatch 和资源根。若输入是表达式，先调用 evaluate_storage，再在阻塞线程执行 dispatch_invocation。
        领域请求交接成功后通知监督者 allow_concurrent，释放串行位但保持许可有效；等待真实回复并调用 save_invocation。
block::transaction(storage, pages, operations, cancel)
    行为：只接受 1..256 个 BlockOperation。工作索引事务内按顺序执行，每步检查取消并解析当前视图中的 Block 表达式，消息参数累计最多 65536 条。成功只发布一次变更；快照独立提交。
handler::dispatch_invocation(dispatch: Dispatch, id: &str, target: Entity, cancel: CancellationToken, step: Arc<Invocation>, input: MessageSequence) -> Result<BoxFuture<Result<MessageSequence, MessageFailure>>, MessageFailure>
    行为：先检查取消。Inference分批逐项检查取消，经Arc::unwrap_or_clone后project_message，调用已安装的InputPreparation处理独占消息。
        再次检查取消后submit_inference，等待回复。成功生成单条Assistant，保留请求id、tag、正文、推理、工具调用、扩展、用量和停止原因。
        共享请求取消令牌，收到成功回复时已取消且调用列表为空则省略停止原因；领域失败经inference_failure转换后附宿主id，回复丢失返回CleanupFailed。
        ToolCall要求单条Assistant，调用typed_calls、submit_tools后join_all等待全部message_tool_reply，清理错误优先，按输入顺序构造MessageSequence。
handler::typed_calls(calls: &[ToolCall]) -> Result<Vec<(InferenceToolCall, Option<String>)>, MessageFailure>
    行为：调用id和工具名trim后均须至少一个字符，id须唯一。parse_arguments解析JSON，失败时用Null占位并保留该项错误说明。
handler::project_message(message: AgentMessage) -> Result<InferenceMessage, MessageFailure>
    行为：按角色移动正文和扩展，User与ToolCall的data转推理媒体；Assistant保留reasoning，typed_calls有参数解析错误即失败；ToolCall要求关联id在trim后至少有一个字符并传递failed。
handler::inference_failure(failure: InferenceError) -> MessageFailure
    行为：保留类别、说明和details。Timeout、RequestFailed、ResponseIncomplete可重试；ResponseStatus和ProviderError取details.retryable是否为true，其余将retryable设为false。
handler::submit_inference(dispatch: &Dispatch, id: String, agent: Entity, turn: Option<String>, tag: Option<Value>, messages: Vec<InferenceMessage>, cancel: CancellationToken) -> Result<oneshot::Receiver<Result<InferenceResponse, InferenceError>>, ExecutionError>
    行为：缺少dispatch.config返回EffectFailed；否则携配置快照、取消令牌及回复端发送InferenceRequest，回传接收端。
handler::submit_tools(dispatch: &Dispatch, agent: Entity, turn: Option<String>, task_prefix: String, calls: Vec<(InferenceToolCall, Option<String>)>) -> Vec<PendingTool>
    行为：跳过本地失败项，其余按前缀和序号生成任务id，发送ToolExecuteRequest::Registered，保留关联和接收端。
handler::message_tool_reply((call, receiver, fallback): PendingTool) -> Future<Result<AgentMessage, MessageFailure>>
    行为：回复中的调用id和别名各自在长度大于零时与请求核对，值有差异则返回EffectFailed。
        本地参数错误及AliasMissing、InvalidArguments、InvalidDefinition、ExecutionFailed、OutputTooLarge、Timeout、MissingReturn、AlreadyReturned形成failed结果。
        TaskMissing仅在failure.is_missing_target()为真时形成failed结果。领域错误使用原Display，按输入调用填入tool_call_id和tool_name，媒体映射为data。
        其余领域错误返回失败，丢失回执返回CleanupFailed。
```

# types

## 类型

```text
Parser<'a>(&'a str) -- sum、term、reference递归解析并消费输入，term按冒号区分单索引与双端点切片，take与expect匹配分隔符
Position = Absolute(u64) | Relative(i128) -- parse区分绝对位置和相对长度的有符号偏移，number校验整数值大于等于零；resolve返回绝对位置或当前序列长度加偏移，使用i128计算。From<i64>供编程接口转换有符号位置。
Node = Empty | Read(Reference) | Concat(Expression, Expression) | Index(Expression, Position) | Slice(Expression, Position, Position)
Budget(usize) -- Write按实际字节扣减剩余量，超额失败
Batch { storage: AgentStorage, pages: MessageSequence<PageRef> } -- PageSource<Arc<AgentMessage>>
    load(&self, indices: &[usize]) -> Result<Vec<Arc<AgentMessage>>, String>
        行为：按请求顺序检查偏移并取PageRef；with_pages调用PageStore.materialize，仅返回所选消息，错误转字符串。
Dispatch { prepare: Option<InputPreparation>, events: RuntimeEventSender, config: Option<InferenceParameters> }
    capture(world: &World, target: Entity) -> Self
        行为：取可选InputPreparation、World事件发送器及目标AgentInferenceConfig的可选parameters快照，返回前释放World借用。
Action = Message(MessageAction) | Host(HostAction)
Reply = Message(oneshot::Sender<Result<MessageSequence, MessageFailure>>) | Host(oneshot::Sender<Outcome>)
    is_closed(&self) -> bool -- 检查相应通道
    send(self, result: Outcome) -- 消息回复仅接受HostOutput::Message，宿主回复原样交付
Call { id: String, source: ExecutionSource, target: Entity, cancel: CancellationToken, action: Action, reply: Reply }
Outcome = Result<HostOutput, MessageFailure>
Work = BoxFuture<'static, Outcome>
PendingTool = (InferenceToolCall, Option<oneshot::Receiver<Result<ToolExecuteResponse, ToolError>>>, Option<String>)
```

# types pub

## 类型

```text
ExecutionSource = Entity { entity: Entity, address: String, instance: Option<String> } | External { identity: String, cancel: CancellationToken }
    instance(&self) -> Option<&str> -- 实体执行实例，外部为None
Reference = Block(String) | Resource(String)
Expression { node: Arc<Node>, depth: usize, nodes: usize, bytes: usize }
    parse(text: &str) -> Result<Self, ExecutionError> -- Parser消费完整输入；限制16KiB、深度64、节点1024
    concat(&self, other: &Self) -> Result<Self, ExecutionError>
    index(&self, index: i64) -> Result<Self, ExecutionError>
    slice(&self, start: Option<i64>, end: Option<i64>) -> Result<Self, ExecutionError>
        行为：只构造读取计划，共享子树并经build检查总预算。
    references(&self) -> Vec<Reference> -- BTreeSet收集去重来源
    eval_with<T: Clone>(&self, read: FnMut(&Reference) -> Result<MessageSequence<T>, ExecutionError>) -> Result<MessageSequence<T>, ExecutionError>
        行为：按references去重，校验全部来源合计上限65536条，再交eval；T只需实现Clone。
    eval<T: Clone>(&self, inputs: &BTreeMap<Reference, MessageSequence<T>>) -> Result<MessageSequence<T>, ExecutionError>
        行为：只操作序列结构。缺来源返回SourceInvalid，索引越界或超预算返回InvalidRange。
            Read按来源长度、Concat按两侧总长、Index按1、Slice按切片前长度计费；单次最多65536，累计最多其16倍。
    eval_ranges<T: Clone>(&self, length: FnMut(&Reference) -> Result<usize, ExecutionError>, read: FnMut(&Reference, usize, Range<usize>) -> Result<MessageSequence<T>, ExecutionError>) -> Result<MessageSequence<T>, ExecutionError>
        行为：同一快照下按references取得全部来源长度，合计上限65536。与eval共用layout，按原逻辑长度和工作量校验，包括被上层切掉的分支。
            按来源和起点排序区间副本，同一来源的重叠或相邻区间合并，每段读取一次，返回长度与请求有差异时报StorageFailed。按原区间查找覆盖窗口，select截取局部序列，保留重复项与次序。
Layout<'a> { len: usize, spans: Vec<(&'a Reference, Range<usize>)> }
    行为：Expression::layout递归生成有序半开来源区间；Read取得长度，Concat连接两侧，Index解析位置并校验下标在[0,len)内，Slice用当前子序列长度分别解析两个端点并裁到[0,len]，终点小于起点时取空。clip逐段求交并平移到来源下标，丢弃空段。resolve平衡拼接各段，空结果返回空序列。
Invocation = Inference { turn: Option<String>, tag: Option<Map<String, Value>> } | ToolCall { turn: Option<String> }
    name(&self) -> &'static str -- 返回阶段名
    parse(name: &str, options: Map<String, Value>) -> Result<Self, &'static str> -- 仅 inference、toolcall；可选 turn 至多 512 字节且非空白，不能含控制字符；仅 inference 接受对象 tag。
MessageInput = Messages(MessageSequence) | Expression(Expression)
MessageAction = Evaluate(Expression) | Execute(Arc<Invocation>, MessageSequence)
HostAction = Invoke{step:Invocation,input:MessageInput} | Materialize(MessageSequence) | BlockTransaction(Vec<BlockOperation>)
    | Send(MessageSequence) | DriverSend(Value) | SetSyncPayload(Option<Value>) | Notify(Value)
    | Create{blocks:Vec<String>} | Set{block,messages} | Append{block,messages} | Insert{block,index:i64,messages} | Remove{block,start:i64,end:i64}
    | BlockRead{block:String} | BlockEdit{block:String,index:u64,revision:String,messages:MessageSequence}
    | Clear{block} | Move{from,to} | Take{block} | Snapshot{name:Option<String>} | Snapshots | Restore{id:u64}
    | ConfigRead | ConfigUpdate{content:String,revision:String} | ConfigGet | ConfigSet{path,value} | ConfigDelete{path} | ConfigReset{path} | SetModel(Value) | ImportTool{address,alias} | ImportWrapper{address,alias}
    | SetWrapper(Option<String>) | StartTurn | FinishTurn(String) | Ready
HostOutput = Message(MessageSequence) | Value(Value)
MessageCall { id: String, source: ExecutionSource, target: Entity, cancel: CancellationToken, action: MessageAction, reply: oneshot::Sender<Result<MessageSequence, MessageFailure>> }
HostCall { id: String, source: ExecutionSource, target: Entity, cancel: CancellationToken, action: HostAction, reply: oneshot::Sender<Result<HostOutput, MessageFailure>> }
ExecutionGateway(Arc<Fn(MessageCall)>, Option<Arc<Fn(HostCall)>>) -- Resource
    new(send: Fn(MessageCall)) -> Self -- 安装消息发送器
    with_host(self, send: Fn(HostCall)) -> Self -- 设置宿主发送器
    call(&self, source: ExecutionSource, target: Entity, cancel: CancellationToken, action: MessageAction) -> Future<Result<MessageSequence, MessageFailure>>
    host(&self, source: ExecutionSource, target: Entity, cancel: CancellationToken, action: HostAction) -> Future<Result<HostOutput, MessageFailure>>
        行为：next_id以进程号及原子计数生成id并委托对应带id方法。
    call_with_id(&self, id: String, source: ExecutionSource, target: Entity, cancel: CancellationToken, action: MessageAction) -> Future<Result<MessageSequence, MessageFailure>>
    host_with_id(&self, id: String, source: ExecutionSource, target: Entity, cancel: CancellationToken, action: HostAction) -> Future<Result<HostOutput, MessageFailure>>
        行为：宿主回调缺失或请求已取消时返回错误；创建oneshot、子令牌及drop_guard，投递并等待回执，通道断开返回CleanupFailed。
```

# error

## 类型

```text
ExecutionError { kind: ExecutionErrorKind, message: String }
    new(kind: ExecutionErrorKind, message: impl Into<String>) -> Self -- 保留类别与说明，Display输出二者
ExecutionErrorKind = ParseFailed | SourceInvalid | TargetMissing | Closed | InvalidMessage | InvalidRange | StorageFailed | CleanupFailed | EffectFailed | Cancelled
MessageFailure { request_id: Option<String>, kind: String, message: String, retryable: bool, details: Option<Value> }
    new(kind: impl Into<String>, message: impl Into<String>) -> Self -- request_id和details初值为None，retryable初值为false
```

# 持有关系

```text
World
├── InstalledExecution、ExecutionGateway → 事件发送器 → Incoming → Call → Action、Reply
├── Agent实体
│   ├── Agent → AgentQueue
│   ├── Waiting → Pending → Call、OperationPermit、身份Arc
│   └── AgentStorage及各领域组件
└── AsyncRuntimeHandle → 监督Future → OperationPermit、Reply、Work
    ├── 求值 → Expression → Arc<Node>；Block预读表、单次输入表 → MessageSequence
    ├── 效果 → Dispatch → 事件发送器、可选配置快照；推理回复或PendingTool序列
    └── 宿主 → 创建任务句柄、存储worker、导入回复或推理等待与Finish回复
MessageSequence → 已物化消息或内联项与存储项的组合
└── 存储项 → 来源Arc<Batch>、偏移；Batch → AgentStorage、MessageSequence<PageRef>
```
