# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，无内容不建空模块。
类型、函数使用二级标题，列出字段、签名和直接行为。
System区分事件、提交的Future和oneshot回复，使用Rust名称，空项为None。
不写独立逻辑段；持有关系使用树形图。
方法使用下列层级；--仅承载简短说明，执行逻辑写入行为。
method(args) -> xxx
    行为：
        xxx
```

# 板块定义

```text
-- Margatroid Control Language：下列文件映射及未标记的伪代码均对应现行实现。
-- Lua接口描述使用宿主名称；Rust实现与公开类型以各自文件映射为准。
```

```text
# lib         core/src/lib.rs；plugin/src/lib.rs  公开导出、标识符、插件安装
# components  plugin/src/gateway.rs  目标载荷队列
# events      plugin/src/gateway.rs；plugin/src/control.rs  请求、解锁和回合完成
# system      plugin/src/system.rs；plugin/src/control.rs  定向调度和结束回合
# handler     plugin/src/gateway.rs；plugin/src/control.rs；plugin/src/data.rs；plugin/src/evaluate.rs；plugin/src/handler.rs  受理、控制、存储、求值与领域交接
# types       core/src/expression.rs；plugin/src/gateway.rs；plugin/src/evaluate.rs；plugin/src/handler.rs  私有节点、监督载荷、预算、工具回复
# types pub   core/src/types.rs；core/src/expression.rs；core/src/effect.rs；core/src/gateway.rs  来源、读取计划、效果与调用边界
# error       core/src/error.rs；core/src/gateway.rs；core/src/effect.rs  解析、执行和阶段错误
```

# lib

## 函数

```text
validate_identifier(value: &str) -> Result<(), MclError>
    行为：首字节为ASCII字母或下划线，后续允许ASCII字母、数字、下划线和连字符，否则invalid返回ParseFailed。
```

## 类型

```text
MclPlugin { schedule: String }
    new() -> Self -- default取RuntimePlugin::UPDATE
    with_schedule(self, schedule: impl Into<String>) -> Self -- 替换调度名
    build(self, app: &mut App)
        行为：要求RuntimeHandle、AsyncRuntimeHandle，拒绝重复安装、缺失调度和非UPDATE/POST_UPDATE。
        插入InstalledMcl标记并调用gateway::install；同调度安装mcl_command_system监听Incoming和QueueUnlocked，finish_system只监听Finish。
InstalledMcl -- Resource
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
Incoming(Mutex<Option<Call>>) -- MessageGateway投递，accept取一次
QueueUnlocked(Entity) -- 队首等待许可的唤醒闭包投递
Finish { target: Entity, turn: String, cancel: CancellationToken, reply: async_runtime_plugin::Reply<Outcome> }
    -- 在等待所关联ActiveInference结束后投递
```

# system

## 函数

```text
mcl_command_system(world: &mut World)
    行为：以BTreeSet收集QueueUnlocked目标，accept追加新受理目标，逐个dispatch。不扫描其他Agent。
finish_system(world: &mut World)
    行为：取Finish的实体、回合、取消令牌和回复。已取消则回复Cancelled；否则调用agent_finish_turn并回复实际结果。
```

# handler

## 函数

```text
gateway::install(app: &mut App)
    行为：插入MessageGateway，两种回调捕获World事件发送器，将各自action和reply封装为同一个Incoming。
handler::validate_identity(world: &World, target: Entity, source: &MclSource) -> Result<Option<CancellationToken>, MclError>
    行为：目标Agent为Starting或Running。外部身份非空、至多512字节、无控制字符且未取消。
        实体须存活且Address匹配；任务实例查ToolTasks的execution_id、取消与清理状态；VM核对owner与start_id。无实例返回None。
gateway::validate(world: &World, call: &Call) -> Result<CancellationToken, MessageFailure>
    行为：拒绝已取消或回复关闭的调用；validate_identity必须返回有效令牌；实体为目标Workspace或同Workspace的Agent。
gateway::accept(world: &mut World, targets: &mut BTreeSet<Entity>)
    行为：逐个取Incoming，validate后以id和独立身份向Agent.operations().admit申请许可，失败直接回复，成功推入目标Waiting并记录目标。
gateway::dispatch(world: &mut World, target: Entity)
    行为：只对队首try_start，Execute与FinishTurn用Concurrent，其余Serial；不能启动则登记QueueUnlocked唤醒并返回。
        取出已启动载荷，重验来源、许可令牌和AgentStorage；取当前实例、动作名及回合，预先向AsyncRuntimeHandle提交监督Future，入队失败不启动领域工作。
        Evaluate捕获ResourceRoots并调用evaluate_storage，Execute调用prepare_message_effect，Host调用control::prepare。经oneshot交给监督者并继续尝试队首。
        Future等待准备结果；调用者或来源取消时取消操作令牌并继续等原工作，捕获panic为CleanupFailed。
        spawn_blocking调用execute_storage追加mcl审计：来源、回合、id、操作名、实例、成功标志、消息数或错误类别。无法确认则CommitUnknown。调用settle。
gateway::settle(reply: Reply, permit: OperationPermit, outcome: Outcome)
    行为：交付对应类型回执，finish许可；CleanupFailed或CommitUnknown记为Agent清理失败。
control::name(action: &HostAction) -> &'static str -- 返回审计动作名，不带参数
control::prepare(world: &mut World, target: Entity, storage: AgentStorage, instance: String, cancel: CancellationToken, action: HostAction) -> Result<Work, MessageFailure>
    行为：Ready、Wake、StartTurn调用Agent入口。FinishTurn若有对应推理则等待wait_finished，提交Finish并等回复，否则直接agent_finish_turn。
        SetModel解析校验InferenceParameters和ModelRoutes，通过AgentInferenceConfig.set或ModelObserverFactory创建并发布当前配置。
        SetWrapper检查已导入路径，缺失组件时经SandboxObserverFactory绑定，调用sandbox_select。None取消选择。不访问配置文件。导入交给import。
        Send要求非空且全部为无sequence的User，转为追加pending并保留唤醒槽；其他数据操作原样交给spawn_blocking，执行前检查取消，data::execute成功后才唤醒。
control::import(world: &World, owner: Entity, address: String, alias: String, wrapper: bool, cancel: CancellationToken) -> Result<Work, MessageFailure>
    行为：验证别名、资源类型、根和现有登记冲突；阻塞线程resolve_file后检查取消，提交ImportTool或ImportSandbox并等真实oneshot。
data::execute(storage: &AgentStorage, instance: &str, turn: Option<String>, action: HostAction) -> Result<HostOutput, MessageFailure>
    行为：Create选择是否携带实例；Set、Append、Insert、Remove、Clear映射为ReplaceMessages，使用All、Index或Range。
        BlockRead调用read_block_versioned，解码标准消息，交付{messages, revision}；BlockEdit拒绝多条输入，调用edit_block_message按版本与零基下标替换单条或删除（空序列）。
        Move调用move_block_messages，Take调用take_block_message并返回零或一条消息。快照调用snapshot_block、read_block_snapshots或restore_block。
        HistoryAppend序列化标准消息并通过append_message_history取得带序号的结果；Record经validate_record限定tag或error后走同一入口。
        ConfigRead读取原文和版本并返回{content,revision}，ConfigUpdate将完整原文及期望版本交存储校验并替换，不激活配置。
        ConfigGet读表转JSON，ConfigSet转换为TOML，ConfigDelete按路径删除；无数据成功返回true，非数据动作返回UnsupportedAction。
evaluate_storage(expression: Expression, roots: ResourceRoots, limits: PromptReadLimits, cancel: CancellationToken, storage: AgentStorage, instance: String) -> Future<Result<Message, MclError>>
    行为：向evaluate提供带实例的ReadMessages(All)闭包，校验返回类型并解码为Message。
evaluate(expression: Expression, roots: ResourceRoots, limits: PromptReadLimits, cancel: CancellationToken, read_block: FnMut(&str) -> Result<Message, MclError>) -> Future<Result<Message, MclError>>
    行为：spawn_blocking按references逐个检查取消；Block调用闭包，Resource从roots.message解析后read_message_resource；合计65536条、64MiB序列化预算，最后检查取消再eval。
handler::prepare_message_effect(world: &mut World, id: &str, target: Entity, cancel: CancellationToken, step: Arc<EffectStep>, input: Message) -> Result<BoxFuture<Result<Message, MessageFailure>>, MessageFailure>
    行为：Inference逐项project_message后submit_inference，等待回复；成功生成单条Assistant，保留请求id、tag、正文、推理、工具调用、扩展、用量和停止原因；失败经inference_failure附宿主id。
        ToolCall要求单条Assistant，typed_calls校验非空唯一调用id和工具名，参数解析失败保留原位置错误；submit_tools后join_all等待全部message_tool_reply，清理错误优先，按输入顺序构造Message。
handler::submit_inference(world: &World, id: String, agent: Entity, turn: Option<String>, tag: Option<Value>, messages: Vec<InferenceMessage>, cancel: CancellationToken) -> Result<oneshot::Receiver<Result<InferenceResponse, InferenceError>>, MclError>
    行为：读取AgentInferenceConfig.parameters快照并发送InferenceRequest，回传接收端。
handler::submit_tools(world: &World, agent: Entity, turn: Option<String>, task_prefix: String, calls: Vec<(InferenceToolCall, Option<String>)>) -> Vec<PendingTool>
    行为：跳过本地失败项，其余按前缀和序号生成任务id，发送ToolExecuteRequest::Registered，保留关联和接收端。
handler::message_tool_reply(pending: PendingTool) -> Future<Result<AgentMessage, MessageFailure>>
    行为：核验回复的调用id和别名；AliasMissing、InvalidArguments、InvalidDefinition、ExecutionFailed、OutputTooLarge、Timeout、MissingReturn、AlreadyReturned形成failed结果，媒体映射为data；其余领域错误返回失败，丢失回执返回CleanupFailed。
```

# types

## 类型

```text
Parser<'a>(&'a str) -- sum、term、reference、bound递归解析并消费输入，take与expect匹配分隔符
Node = Empty | Read(Reference) | Concat(Expression, Expression) | Index(Expression, i64) | Slice(Expression, Option<i64>, Option<i64>)
Budget(usize) -- Write按实际字节扣减剩余量，超额失败
Action = Message(MessageAction) | Host(HostAction)
Reply = Message(oneshot::Sender<Result<Message, MessageFailure>>) | Host(oneshot::Sender<Outcome>)
    is_closed(&self) -> bool -- 检查相应通道
    send(self, result: Outcome) -- 消息回复仅接受HostOutput::Message，宿主回复原样交付
Call { id: String, source: MclSource, target: Entity, cancel: CancellationToken, action: Action, reply: Reply }
Outcome = Result<HostOutput, MessageFailure>
Work = BoxFuture<'static, Outcome>
PendingTool = (InferenceToolCall, Option<oneshot::Receiver<Result<ToolExecuteResponse, ToolError>>>, Option<String>)
```

# types pub

## 类型

```text
MclSource = Entity { entity: Entity, address: String, instance: Option<String> } | External { identity: String, cancel: CancellationToken }
    audit_identity(&self) -> &str -- 实体地址或外部身份
    instance(&self) -> Option<&str> -- 实体执行实例，外部为None
Reference = Block(String) | Resource(String)
Expression { node: Arc<Node>, depth: usize, nodes: usize, bytes: usize }
    parse(text: &str) -> Result<Self, MclError> -- Parser消费完整输入；限制16KiB、深度64、节点1024
    concat(&self, other: &Self) -> Result<Self, MclError>
    index(&self, index: i64) -> Result<Self, MclError>
    slice(&self, start: Option<i64>, end: Option<i64>) -> Result<Self, MclError>
        行为：构造共享子树并经build检查总预算，不持有消息。
    references(&self) -> Vec<Reference> -- BTreeSet收集去重来源
    eval(&self, inputs: &BTreeMap<Reference, Message>) -> Result<Message, MclError>
        行为：递归读取、组合和选择；检查来源缺失、索引越界、中间长度65536和累计工作量16倍上限。
EffectStep = Inference { turn: Option<String>, tag: Option<Map<String, Value>> } | ToolCall { turn: Option<String> }
    name(&self) -> &'static str -- 返回阶段名
Effect(Arc<[Arc<EffectStep>]>)
    new(name: &str, options: Map<String, Value>) -> Result<Self, &'static str> -- 校验名称、非空回合、对象tag，拒绝多余选项
    then(&self, next: &Self) -> Result<Self, &'static str> -- 合并步骤，最多256步
    run(&self, input: Message, execute: FnMut(Arc<EffectStep>, Message) -> Future<Result<Message,E>>) -> Future<Result<Message, EffectFailure<E>>>
        行为：顺序传递每步返回值；首个错误携带阶段名与从1开始的序号返回。
MessageAction = Evaluate(Expression) | Execute(Arc<EffectStep>, Message)
HostAction = Send(Message) | Create{block,temporary} | Set{block,messages} | Append{block,messages} | Insert{block,index,messages} | Remove{block,start,end}
    | BlockRead{block:String} | BlockEdit{block:String,index:u64,revision:String,messages:Message}
    | Clear{block} | Move{from,to} | Take{block} | Snapshot{block} | Snapshots{block} | Restore{block,id} | HistoryAppend(Message) | Record(Value)
    | ConfigRead | ConfigUpdate{content:String,revision:String} | ConfigGet | ConfigSet{path,value} | ConfigDelete{path} | SetModel(Value) | ImportTool{address,alias} | ImportWrapper{address,alias}
    | SetWrapper(Option<String>) | StartTurn | FinishTurn(String) | Ready | Wake
HostOutput = Message(Message) | Value(Value)
MessageCall { id: String, source: MclSource, target: Entity, cancel: CancellationToken, action: MessageAction, reply: oneshot::Sender<Result<Message, MessageFailure>> }
HostCall { id: String, source: MclSource, target: Entity, cancel: CancellationToken, action: HostAction, reply: oneshot::Sender<Result<HostOutput, MessageFailure>> }
MessageGateway(Arc<Fn(MessageCall)>, Option<Arc<Fn(HostCall)>>) -- Resource
    new(send: Fn(MessageCall)) -> Self -- 安装消息发送器
    with_host(self, send: Fn(HostCall)) -> Self -- 设置宿主发送器
    call(&self, source: MclSource, target: Entity, cancel: CancellationToken, action: MessageAction) -> Future<Result<Message, MessageFailure>>
    host(&self, source: MclSource, target: Entity, cancel: CancellationToken, action: HostAction) -> Future<Result<HostOutput, MessageFailure>>
        行为：next_id以进程号及原子计数生成id并委托对应带id方法。
    call_with_id(&self, id: String, source: MclSource, target: Entity, cancel: CancellationToken, action: MessageAction) -> Future<Result<Message, MessageFailure>>
    host_with_id(&self, id: String, source: MclSource, target: Entity, cancel: CancellationToken, action: HostAction) -> Future<Result<HostOutput, MessageFailure>>
        行为：拒绝缺失的宿主回调及已取消请求；创建oneshot、子令牌及drop_guard，投递并等待回执，通道断开返回CleanupFailed。
```

# error

## 类型

```text
MclError { kind: MclErrorKind, message: String }
    new(kind: MclErrorKind, message: impl Into<String>) -> Self -- 保留类别与说明，Display输出二者
MclErrorKind = ParseFailed | SourceInvalid | TargetMissing | Closed | InvalidMessage | InvalidRange | StorageFailed | CleanupFailed | EffectFailed | Cancelled
MessageFailure { request_id: Option<String>, kind: String, message: String, retryable: bool, details: Option<Value> }
    new(kind: impl Into<String>, message: impl Into<String>) -> Self -- 默认无请求号、详情且不可重试
EffectFailure<E> { stage: &'static str, step: usize, error: E }
```

# 持有关系

```text
World
├── InstalledMcl、MessageGateway → 事件发送器 → Incoming → Call → Action、Reply
├── Agent实体
│   ├── Agent → AgentQueue
│   ├── Waiting → Pending → Call、OperationPermit、身份Arc
│   └── AgentStorage及各领域组件
└── AsyncRuntimeHandle → 监督Future → OperationPermit、Reply、Work、审计用AgentStorage
    ├── 求值 → Expression → Arc<Node>；单次输入表 → Message
    ├── 效果 → 推理回复或PendingTool序列
    └── 宿主 → 存储worker、导入回复或推理等待与Finish回复
Effect → Arc步骤序列 → Arc<EffectStep>
```
