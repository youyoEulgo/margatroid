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
# lib         core/src/lib.rs；plugin/src/lib.rs  解析入口；Plugin安装
# components  plugin/src/types.rs；plugin/src/gateway.rs  待分派命令与消息载荷
# events      core/src/events.rs；plugin/src/types.rs；plugin/src/gateway.rs  MclCommand、Incoming与内部队列通知
# system      plugin/src/system.rs；plugin/src/handler.rs  指令调度与效果请求路由
# handler     plugin/src/handler.rs；plugin/src/evaluate.rs；plugin/src/gateway.rs  消息受理、来源解析及领域调用
# types       plugin/src/types.rs；plugin/src/handler.rs；plugin/src/evaluate.rs；plugin/src/gateway.rs  执行上下文、异步载荷、效果请求及求值预算
# types pub   core/src/types.rs；core/src/expression.rs；core/src/effect.rs；core/src/gateway.rs  指令、表达式、行为管道与消息入口
# error       core/src/error.rs  MclError
```

# lib

## 函数

```text
-- Lua宿主的行为构造边界
构造行为(name, options?) -> Effect
    行为：校验行为名和选项，固定本次选项值；不捕获输入消息、运行任务或上次结果。
    行为由宿主执行；表达式内部不得出现行为节点。
```

```text
-- 公开，定义于mcl_core
parse_instruction(instruction: &MclInstruction) -> Result<MclOperation, MclError>
    行为：
        按IMPORT、CREATE、GET、INJECT、CONFIG、EFFECT分流；
        创建Block仅接受单个名称，不接受列声明。选择器校验Block标识符与范围，命令中的提示词引用显式区分别名。检查语法和问号参数数量，不访问World或文件。
```

## 类型

```text
-- 公开，定义于mcl_plugin
MclPlugin：MCL执行插件
    schedule: String
    impl Plugin for MclPlugin
        build(self, app: &mut App)
            行为：
                检查运行设施，schedule仅允许UPDATE或POST_UPDATE，拒绝PRE_UPDATE及无法证明顺序的自定义schedule，安装mcl_command_system，不提供Lua宿主函数。
                调用gateway::install插入MessageGateway；system(mcl_command_system).on::<MclCommand>().on::<Incoming>().on::<QueueUnlocked>()
                读取两类输入，仅检查新请求或解锁通知指向的队列。
                在相同schedule安装system(mcl_effect_system)，对下列每种私有效果事件分别.on::<事件类型>()。
```

# components

## 类型

```text
-- crate公开，定义于mcl_plugin
PendingCommands(VecDeque<PendingCommand>)：目标实体的命令载荷组件，默认空，impl Component
Waiting(VecDeque<Pending>)：目标实体的消息载荷组件，默认空，impl Component
PendingCommand
    request: MclCommand
    operation: Result<MclOperation, MclError>
    permit: agent_core::OperationPermit
```

# events

## 类型

```text
-- 公开
MclCommand：命令请求，公开事件
    id: String
    source: MclSource--实体来源或外部连接来源，按显式变体校验
    target: Entity
    instruction: MclInstruction
    cancel: CancellationToken
    reply: Arc<Mutex<Option<oneshot::Sender<Result<MclValue, MclError>>>>>
    impl Event for MclCommand

-- 私有，定义于mcl_plugin
QueueUnlocked(Entity)：因执行锁等待的目标实体
Incoming(Mutex<Option<MessageCall>>)：私有消息事件；只认领一次，不保留原回复端
效果事件共有字段：request: MclCommand、cancel: CancellationToken、reply: Reply<Result<返回类型,MclError>>
    CheckImportAlias(alias: String) -> ()
    SetModel(parameters: InferenceParameters) -> MclValue
    SelectSandbox(alias: Option<String>) -> MclValue
    StartTurn() -> MclValue
    SignalAgent(ready: bool) -> MclValue
    GetTurnInference(expected: Option<String>) -> Option<InferenceHandle>
    FinishTurn(expected: Option<String>, completed_request: Option<String>) -> MclValue
    SubmitInference(expected_turn: Option<String>, tag: Option<Value>, typed: Vec<InferenceMessage>) -> oneshot::Receiver<Result<InferenceResponse,InferenceError>>
    SubmitToolBatch(expected_turn: Option<String>, task_prefix: String, calls: Vec<(InferenceToolCall,Option<String>)>) -> Vec<PendingTool>
```

# system

## 函数

```text
-- crate公开
mcl_command_system(world: &mut World)
    处理事件：MclCommand、Incoming、QueueUnlocked
    提交Future：execute_command及gateway::dispatch的监督任务
    产出事件：类型化步骤按需投递InferenceRequest或ToolExecuteRequest::Registered
    oneshot回复：命令使用Result<MclValue, MclError>，消息使用Result<Message, MessageFailure>
    行为：
        先按输入顺序调用handle_command；将请求目标和QueueUnlocked.0合入BTreeSet，再调用gateway::accept加入消息目标；逐个调用handle_queue及gateway::dispatch。两种入口共用目标Agent的受理顺序。

mcl_effect_system(world: &mut World)
    处理事件：按上述效果事件顺序逐类读取当前帧全部请求。
    产出事件：SubmitInference发送InferenceRequest；SubmitToolBatch为各有效调用发送ToolExecuteRequest::Registered。
    行为：逐项apply先check_action，再执行对应操作；通过Reply::send直接返回结果。调用方用Reply::channel创建通道，effect_reply在World外等待，通道丢失报CleanupFailed。
```

# handler

## 函数

```text
-- plugin/src/gateway.rs
install(app: &mut App)--用RuntimeEventSender包装Incoming发送回调并插入MessageGateway
validate(world: &World, call: &MessageCall) -> Result<CancellationToken, MessageFailure>
    行为：拒绝取消或已关闭的回复端；调用validate_identity，要求来源令牌有效，实体来源必须是目标Workspace或同Workspace内的Agent。
accept(world: &mut World, targets: &mut BTreeSet<Entity>)
    行为：逐条取出Incoming，校验后以id及独立Arc身份申请AgentQueue凭证。失败直接回复，成功入Waiting并登记目标。
dispatch(world: &mut World, target: Entity)
    行为：按队首动作申请Serial求值或Concurrent执行，受阻时登记QueueUnlocked回调。获准后再次validate并检查队列取消、存储、运行时。
        先提交监督任务，拒收则回复Closed并结算凭证。受理后求值使用evaluate_storage，行为调用prepare_message_effect；oneshot转交工作、回复和凭证，交接丢失时报告CleanupFailed。
        监督任务在来源或调用取消时取消执行令牌并继续等待，panic转CleanupFailed；在阻塞线程追加mcl审计，包含来源、操作、回合、成功状态、消息数量及错误类别，不写完整输入。审计未确认则返回CommitUnknown。
settle(reply: oneshot::Sender<Outcome>, permit: OperationPermit, outcome: Outcome)
    行为：回复后完成凭证，仅CleanupFailed和CommitUnknown记为排空错误。
-- plugin/src/handler.rs
validate_identity(world: &World, target: Entity, source: &MclSource) -> Result<Option<CancellationToken>, MclError>
    行为：校验目标Agent受理状态、外部身份或实际来源实体的Address与任务或VM实例，返回来源取消令牌。
prepare_message_effect(world: &mut World, id: &str, target: Entity, cancel: CancellationToken, step: Arc<EffectStep>, input: Message) -> Result<Work, MessageFailure>
    行为：推理用project_message逐条投影并调用submit_inference，等待回复后构造单条Assistant，保留tag、usage、reasoning、extension、工具调用及stop_reason；inference_failure保留错误详情和重试建议。
        工具只接受单条Assistant，typed_calls先检查全批身份及参数，submit_tools投递有效调用。join_all等待全部message_tool_reply，按原序生成ToolCall消息；业务失败保留failed，清理错误优先于其他设施错误。
```

```text
-- plugin/src/evaluate.rs，plugin/src/lib.rs公开导出
evaluate_storage(expression: Expression, roots: ResourceRoots, limits: PromptReadLimits, cancel: CancellationToken, storage: AgentStorage, instance: String) -> Future<Output = Result<Message, MclError>>
    行为：调用evaluate，以目标实例、Block名称及All选择构建ReadMessages交给execute_storage，读取失败转StorageFailed，完整序列不能解码为标准Message时返回InvalidMessage。
evaluate(expression: Expression, roots: ResourceRoots, limits: PromptReadLimits, cancel: CancellationToken, read_block: impl FnMut(&str) -> Result<Message, MclError> + Send + 'static) -> Future<Output = Result<Message, MclError>>
    行为：spawn_blocking中逐个处理expression.references()去重结果；每次读取前和求值前校验取消。
        Block调用已授权read_block；资源通过resolve_file定位roots.message下入口，调用read_message_resource；寻址及读取错误分别转SourceInvalid、InvalidMessage。
        去重输入累计不得超过65536条及64MiB JSON编码预算，超出返回InvalidRange。使用本次BTreeMap调用expression.eval，等待worker返回，join错误映射CleanupFailed。
```

```text
-- 宿主执行语义。Result在本块中指向Lua交付的执行结果。
Lua宿主的表达式求值请求--区别于mcl_core的同步Expression::eval
    行为：每次独立受理，核对实际来源、目标及生命周期；由宿主根据引用取得本次输入。
        Block按单一有序序列读取；消息资源仅由宿主按地址解析。相同引用在一次求值内使用同一份输入。
        在给定输入上按表达式顺序选择、切片、拼接，不修改来源；成功返回Ok(固定的Message)。
        读取、解析、取消或求值失败返回Err，不以空序列代替错误，不交付部分结果。
        再次eval重新取得输入；后续来源变化不改写先前已取得的Message。
Message::run(&self, effect: Effect) -> Future<Output = Result>
    行为：只接受一个显式Effect。以当前Message为首步输入，核对执行身份、取消与受理状态。
        inference将输入交给推理领域；toolcall由工具宿主从输入消息解析调用并交给工具领域。
        每步仅将本步成功产生的Message交给下一步，不隐式追加输入、写入Block或累积中间消息。
        任一步失败立即停止后续分派，保留失败阶段和步骤位置，不回滚已发生的副作用，不自动重试。
        成功返回最后一步的Ok(Message)。复用Effect不复用执行结果，每次run独立受理。
    约束：不凭Message或Effect持有权推断调用权限；执行不重新解析该消息原先的Block引用。
        由宿主保障同目标操作顺序、请求查重、取消、审计与关闭排空；长时推理和工具等待不得占用数据操作串行锁。
        组合不是事务；丢弃Lua等待者不等于后台任务已退出。
```

```text
-- crate公开
handle_command(world: &mut World, request: MclCommand)
    行为：
        核对实体来源的地址及实际Lua执行实例，或外部来源的身份与连接取消状态；校验目标Entity、入队门及重复id；目标统一仅Starting/Running可接受。
        调用目标Agent.operations().admit登记id及原reply身份，按需挂载PendingCommands，将请求、解析结果和凭证入队；
        拒绝通过reply返回错误。

handle_queue(world: &mut World, target: Entity)
    行为：
        无待分派载荷则返回。工具调用、推理、finish_turn采用Concurrent，其余采用Serial。
        对队首凭证调用try_start，未获准则由登记的回调发送QueueUnlocked(target)唤醒，本次返回。
        获准后弹出队首，取消、无效来源、解析失败直接回复并完成凭证，继续下一条。
        成功时由CommandCompletion持有凭证，取得目标instance、turn、Prompt快照并构造CommandContext。
        仅历史追加和Block快照、列表及恢复克隆目标AgentStorage；调用AsyncRuntimeHandle::spawn提交owned执行Future，提交后回到循环检查剩余命令及执行锁；
        spawn返回Err时未启动的Future已释放，CommandCompletion::drop完成错误回复及解锁，继续分派下一条；
        不处理MCL返回事件，不在队列保留已分派命令，不实现隔离或多指令事务。
```

```text
-- 私有
validate_source(world: &World, request: &MclCommand) -> Result<Option<CancellationToken>, MclError>
    返回：外部连接、任务或VM的取消令牌；无实例的实体来源返回None。
    行为：目标要求真实Agent及Starting/Running状态。Entity变体验证实体存活、Address与显式address一致，并校验instance对应ToolTasks或DriverLuaVm；External变体验证身份非空、最多512字节、字符合法且连接cancel保持活动。来源在入队及实际分派时各验证一次。

execute_command(context: CommandContext) -> Future<Output = ()>
    行为：
        执行execute_operation并等待真实收口，取消时通知执行能力后继续等待，不以丢弃Future结束操作；
        执行完成后独立追加一次MCL审计，记录来源、实例、指令、参数及真实执行结果；
        审计失败返回说明执行可能已提交的错误，不能伪称执行未发生；
        结果交context.completion.finish处理活动登记、解锁、回复、drain计数和按需唤醒；不发MCL完成事件；
        不跨await借用World，不重复解析或审计。

execute_import(context: CommandContext, kind: ImportKind, locator: String, alias: String)
    行为：
        IMPORT TOOL校验资源后向Agent的Tools登记alias、description、input_schema和path；
        其余IMPORT按资源类别登记，沙箱使用由对应effect处理。

read_expression(context: &CommandContext, expression: MessageExpression) -> Future<Output = Result<Vec<serde_json::Value>, MclError>>
    行为：
        调用prepare_sources取得有序消息来源，发送ReadMessageSources并等待回复；
        校验返回的消息数组，非Messages结果返回StorageFailed。

prepare_sources(context: &CommandContext, expression: MessageExpression) -> Future<Output = Result<Vec<storage_core::MessageSource>, MclError>>
    行为：
        Selector转换为存储选择器，携带目标Agent.instance；instance每次实体创建唯一，不再依赖AgentSession组件；
        PromptAlias按已导入路径在blocking worker读取，按资源角色构造Literal来源；
        保留来源书写顺序，不在此改写目标Block。

execute_operation(context: &CommandContext) -> Future<Output = Result<MclValue, MclError>>
    行为：
        执行前检查命令及执行取消标记，按MclOperation分派；
        Create转换CreateBlock，TEMP绑定目标Agent.instance；Get调用read_expression并返回Array.Message；
        Inject将手工数组、空数组或表达式转换为消息来源，交存储ReplaceMessages完成替换，等待结果返回Unit；
        Config转换ReadConfig、SetConfig或DeleteConfig，仅访问当前Agent设置，读取返回Config，修改确认后返回Unit；
        Import及Effect分别调用execute_import和execute_effect，不在本函数回复原请求或写命令审计。

execute_effect(context: &CommandContext, name: &str, arguments: Vec<EffectParameter>) -> Future<Output = Result<MclValue, MclError>>
    行为：
        按effect参数约束求值，通过对应领域core能力执行或发送带oneshot的具体领域请求；
        保留请求显式提供的可选回合关联。inference使用消息及推理参数，工具调用使用完整调用数组；省略turn保持None，不抓取目标当前turn自动绑定。
        工具定义与查找来自目标Agent的Tools。中止由队列外的控制流程受理，各System复检turn。
        按name分派领域调用并将参数求值为该领域输入，等待结果后返回MclValue或MclError；
        同步存储能力在blocking worker执行并等待真实join；不在此函数发送原请求reply或写入统一命令审计；
        ready转交Agent core的agent_ready；start_turn调用agent_start_turn并返回MclValue::Turn(String)，其值是实际当前turn；finish_turn同样调用Agent领域方法，不在MCL重复判断状态或turn策略。
        不提供agent_stop effect，关闭由Lua agent.stop注入或StopAgent领域请求处理。
        model_set校验InferenceParameters及真实ModelRoutes，首次安装从inference_core::ModelObserverFactory.for_owner取得通用回调，再使用AgentInferenceConfig统一入口安装/更新并发布安全模型投影，返回Unit；持久设置由CONFIG操作处理。
        history_append取得目标owned AgentStorage，复检命令及取消，在worker调用append_message_history并返回Array.Message。

finish_turn(context: &CommandContext) -> Future<Output = Result<MclValue, MclError>>
    行为：仅经通用check_action复检来源、MCL状态门及取消；只克隆与待结束turn明确关联的InferenceHandle并在World外等待wait_finished真实退出；自由推理句柄不属于该回合收尾范围。随后调用Agent core的agent_finish_turn，由Agent领域验证Running/turn关联并清turn；成功只移除已等待的同request_id、同turn且真实结束的句柄，不能移除并发出现的另一请求；MCL不重复实现回合受理规则。
        不因正常后台收口返回要求Lua重试的错误，不等待已Return后台工具；实际清理失败才返回CleanupFailed。
agent_storage(context: &CommandContext) -> Result<AgentStorage, MclError>
    行为：队列子令牌或请求已取消时返回Cancelled，来源令牌已取消时返回SourceInvalid；克隆分派时保存的句柄，缺失返回StorageFailed。

block_effect_argument(context: &CommandContext, parameter: &EffectParameter) -> Result<&serde_json::Value, MclError>
    行为：取得Manual指定的原始JSON参数，缺失或非Manual返回ArgumentMismatch，不作为消息数组解释。

execute_block_effect(context: &CommandContext, name: &str, parameters: Vec<EffectParameter>) -> Future<Output = Result<MclValue, MclError>>
    行为：
        按既有标识符规则校验Block名，恢复参数校验为SQLite范围内正整数；不接收物理路径
        与history_append共用agent_storage读取出队时取得的句柄，不跨await借用World
        owned句柄及目标Agent.instance命名空间交给blocking worker，提交前复检取消，执行对应存储能力并await真实join
        将存储结果转换为Unit或BlockSnapshots，错误沿storage_error转换，worker失败为CleanupFailed
        不在本函数写审计或发送原请求reply，不自动重试

explicit_turn(context: &CommandContext, parameter: Option<EffectParameter>) -> Result<Option<String>, MclError>
    行为：省略返回None；明确参数只接受Manual指定的非空字符串，读取对应原始JSON值，不从Agent状态或执行上下文补齐。parse_instruction先验证第二参数类型、长度与控制字符。

explicit_inference_turn(context: &CommandContext, name: &str, arguments: &[EffectParameter]) -> Result<Option<String>, MclError>
    行为：仅inference恰好三参数且第二Manual原值为null时返回None；其余调用explicit_turn，审计与实际执行共用相同显式关联规则。

validate_message_tag(message: &Value) -> Result<(), MclError>
    行为：消息tag及extension字段存在时分别要求JSON对象，内容按不透明值处理。
inference_messages(messages: Vec<Value>) -> Result<Vec<InferenceMessage>, MclError>
    行为：validate_messages后按顺序展开inject.messages，跳过纯tag和error，将四种基础内容消息交inference_message。
inference_message(message: Value) -> Result<InferenceMessage, MclError>
    行为：接受system/user/assistant/tool_call，拒绝移除的replay和images字段；assistant工具调用转换为通用InferenceToolCall，tool_call改为Tool并从tool_call_id取得call_id。按实际内容类型保留type/content/reasoning/tool_calls/data/failed/call_id及extension，剥离tag与历史元数据，扩展原样进入InferenceMessage。
validate_messages(messages: &[Value]) -> Result<(), MclError>
    行为：逐条校验可选对象tag和extension；纯tag要求对象tag字段并仅允许type/tag/sequence/extension；error要求message字符串；inject要求messages数组且每项直接通过inference_message，因而仅接受四种基础内容类型；其余直接校验基础消息。

execute_inference(context: &CommandContext, messages: Vec<Value>, turn: Option<String>, tag: Option<Value>) -> Future<Output = Result<MclValue, MclError>>
    行为：通过inference_messages脱壳，读取实际推理配置，经check_action后提交InferenceRequest；turn来自本次effect的显式参数，省略为None。
        inference第三Manual参数tag接受对象或null；对象原样放入InferenceRequest，null表示省略。带第三参数时第二Manual允许null；tool_call保持原参数数量。
        捕获tag快照，正常响应由inference_result生成assistant并附同tag；领域Err转换为带同tag的error消息及stop_reason=error。标签只属于本地消息与执行关联，DomainRequest继续只保存模型内容。
        领域错误保留code、message、request_id及可用details；MCL参数/来源/权限/配置缺失及回复丢失仍通过原MclError通道交付。
inference_result(response: InferenceResponse, request_id: &str, tag: Option<Value>) -> Result<MclValue, MclError>
    行为：将正文、思考、工具调用、usage及stop_reason投影为assistant消息，移除null可选字段，附执行对象tag及已提供的消息extension；session_extension由推理层向Agent提交后返回，MCL消息只包含消息级扩展，返回Inference结果。

execute_tools(context: &CommandContext, messages: Vec<Value>, turn: Option<String>) -> Future<Output = Result<MclValue, MclError>>
    行为：
        不判断Agent是否Running、有无turn或工具alias存在性；按通用MCL门通过后，合法调用全部发给ToolExecuteRequest；显式可选turn原样透传，省略为None，不继承当前Agent或调用工具的turn。
        Tool plugin统一验证Starting/Running、实际会话、权限、alias/Schema及任务受理；Some(turn)额外要求Running且当前turn匹配，None不要求目标有turn，MCL只收齐并转换领域结果。
        验证调用身份后，一次性发出多个ToolExecuteRequest，各自携带Agent、原turn、call_id及独立oneshot；
        工具System按请求名称查当前Tools，存在则调用，不存在则返回对应工具错误。所有请求先发出，再用join_all收齐并按输入顺序返回。
        中止前未被工具System受理且显式携带该turn的请求直接回中止结果；None自由调用不属于该回合。
        已经受理、明确绑定该turn且未return的任务由ToolTasks强制return并清理，使execute_tools立即获得各调用的中止结果，不再等工具自然return。中止获胜后迟到Return无法再次交付，正常return先获胜的结果保留且后台任务不被杀。
        同一Lua资源不同alias仍各自创建独立任务，MCL不按path或owner将它们串行化；
        A/B之间的请求路由及通信失败处理属于Lua工具内部协议；Tools记录删除不取消已进入ToolTasks的调用。
        可识别工具调用错误始终返回对应failed工具消息；
        整批收齐关联后交Driver，Driver显式结束回合。不得通过关闭整条MCL队列或杀Driver来中止。
```

# types

## 类型

```text
Budget(usize)：plugin/src/evaluate.rs私有剩余输入字节计数
    impl std::io::Write
        write(&mut self, buf: &[u8]) -> std::io::Result<usize>--按长度检查扣减，超限失败，不保存编码内容
        flush(&mut self) -> std::io::Result<()>--返回Ok(())
Pending：plugin/src/gateway.rs私有，call: MessageCall、permit: OperationPermit、_identity: Arc<()>
Outcome = Result<Message, MessageFailure>
Work = BoxFuture<'static, Outcome>
```

```text
-- 私有
CommandContext：执行材料--原MclCommand、MclOperation、owned存储与执行能力、路径和取消能力
    storage: Option<AgentStorage>--按操作在出队时取得
    source_cancel: Option<CancellationToken>--实际执行来源的取消令牌
    events: RuntimeEventSender--发送领域请求和私有效果事件
    completion: CommandCompletion--执行Future持有的收尾guard
CommandCompletion：执行收尾guard
    request: MclCommand
    permit: Option<OperationPermit>
    started: bool--初始false，execute_command首次执行时设为true
    settled: bool
    finish(&mut self,result:Result<MclValue,MclError>)
        行为：至多一次，先通过原reply回复，取出凭证finish；仅CleanupFailed或CommitUnknown转为Agent清理错误。
    Drop
        行为：没有确认结果则以CleanupFailed收尾，不留下锁或丢失原reply。
check_action(world,request,cancel)
    行为：复检取消及来源、目标受理门，AgentQueue::owns必须确认同id的活动请求匹配原reply分配身份；不要求命令仍位于队首。
```

# types pub

## 类型

```text
-- core/src/effect.rs，lib.rs公开导出
MessageAction：core/src/gateway.rs，Evaluate(Expression) | Execute(Arc<EffectStep>, Message)
MessageFailure：kind: String、message: String、retryable: bool、details: Option<Value>
    new(kind, message) -> Self--默认不可重试且无详情
MessageCall：id: String、source: MclSource、target: Entity、cancel: CancellationToken、action: MessageAction、reply: oneshot::Sender<Result<Message, MessageFailure>>
MessageGateway(Arc<dyn Fn(MessageCall) + Send + Sync>)：Clone + Resource
    new(send) -> Self--保存发送回调
    call(&self, source: MclSource, target: Entity, cancel: CancellationToken, action: MessageAction) -> Future<Output = Result<Message, MessageFailure>>
        行为：拒绝已取消请求，以进程号和原子递增序号构造id，发送带子令牌及oneshot的请求；等待者丢弃时取消子令牌，回复丢失映射CleanupFailed。
EffectStep：不可变单步描述
    Inference { turn: Option<String>, tag: Option<Map<String, Value>> }
    ToolCall { turn: Option<String> }
    name(&self) -> &'static str--返回inference或toolcall
EffectFailure<E>：单步执行失败，stage: &'static str，step: usize（从1开始），error: E
Effect(Arc<[Arc<EffectStep>]>)：不可变非空步骤序列
    new(name: &str, options: Map<String, Value>) -> Result<Self, &'static str>
        行为：可选turn必须是非空白、无控制字符、至多512字节的字符串；仅inference接受可选对象tag；拒绝未知名称和剩余选项。
    then(&self, next: &Self) -> Result<Self, &'static str>
        行为：按左右顺序克隆步骤引用并展平，超过256步拒绝。
    run<E,F,Fut>(&self, input: Message, execute: F) -> Future<Output = Result<Message, EffectFailure<E>>>
        约束：F: FnMut(Arc<EffectStep>, Message) -> Fut，Fut: Future<Output = Result<Message,E>>
        行为：逐个等待宿主回调，仅将成功输出交给下一步；首个失败附步骤名与序号返回，否则返回最终消息。

-- core/src/expression.rs；lib.rs公开导出Reference和Expression，不参与parse_instruction
Reference：Clone、Debug、PartialEq、Eq、PartialOrd、Ord
    Block(String) | Resource(String)--资源保留完整地址，不含前导标记
Node：私有，Debug
    Empty | Read(Reference) | Concat(Expression, Expression)
    Index(Expression, i64) | Slice(Expression, Option<i64>, Option<i64>)
Expression：Clone、Debug
    node: Arc<Node>
    depth: usize--操作深度，叶为0
    nodes: usize--展开节点数
    bytes: usize--展开引用字符串总字节数
    parse(text: &str) -> Result<Self, MclError>
        行为：原文最多16384字节，Parser(text).sum(0)后须耗尽输入；解析及构造错误均为ParseFailed。
    build(node: Node) -> Result<Self, MclError>
        行为：最大子深度加一，节点数为子树之和加一，引用字节数相加；共享子树按出现次数计算。
            深度超过64、节点超过1024或引用超过16384字节则拒绝，否则以Arc持有节点。
    concat(&self, other: &Self) -> Result<Self, MclError>
    index(&self, index: i64) -> Result<Self, MclError>
    slice(&self, start: Option<i64>, end: Option<i64>) -> Result<Self, MclError>
        行为：克隆子表达式，分别交build构造Concat、Index、Slice，不读取消息。
    references(&self) -> Vec<Reference>
        行为：collect递归将Read键借入BTreeSet，按序克隆唯一键。
    eval(&self, inputs: &BTreeMap<Reference, Message>) -> Result<Message, MclError>
        行为：以1048576项预算调用evaluate，各次求值独立，Message来自margatroid_message。
    evaluate(&self, inputs: &BTreeMap<Reference, Message>, remaining: &mut usize) -> Result<Message, MclError>
        行为：Empty构造空Message；Read查表，缺失报SourceInvalid，按长度扣费后克隆。
            子树从左到右递归，共用预算。Concat按长度和扣费后调用Message::concat；
            Index扣一项后调用Message::index，越界报InvalidRange；Slice按输入长度扣费后调用Message::slice。
    -- 模块函数
charge(remaining: &mut usize, items: usize) -> Result<(), MclError>
    行为：单次超过65536项或剩余不足报InvalidRange，否则扣减。
Parser<'a>(&'a str)：私有，持有未消费后缀
    take(char) -> bool / expect(char) -> Result<(), MclError>
        行为：跳过前导空白并尝试消费指定字符；expect在未匹配时失败。
    sum(nesting: usize) -> Result<Expression, MclError>
        行为：读取term，循环左结合调用concat。
    term(nesting: usize) -> Result<Expression, MclError>
        行为：括号递归sum，嵌套最多64层；否则构造Empty或Read。循环读取后缀，按有无冒号调用slice或index，要求闭合。
    bound() -> Result<Option<i64>, MclError>
        行为：冒号或右方括号前空白端点返回None，否则去两端空白解析i64；索引不得省略。
    reference() -> Result<Reference, MclError>
        行为：读取至空白、加号、圆括号或方括号。普通名称交validate_identifier；带标记者要求message类型和显式scope、name、tag，
            各段非空，拒绝点、双点、控制字符、正反斜杠和冒号。
```

```text
-- Lua宿主语义类型
Message：MCL唯一值类型，固定的有序AgentMessage序列；不扩展其他值类型
    空序列、单条和多条消息分别为长度0、1、n的同一类型；宿主标量、执行错误、工具和包装器不属于值域。
    组合(Message, Message) -> Message--按顺序拼接已求值数据
    索引或切片(Message) -> Message--只操作当前内存值，不访问任何来源
    选择规则：索引从零开始，负数以末尾为基准，越界失败；切片左闭右开，开放端点取对应边界，截断后起点不小于终点则为空。
Effect：宿主提供的不可变行为描述，不是MCL值
    单步：inference或toolcall；没有eval行为、默认行为或空行为链。
    工具步骤：只接受单条Assistant；没有调用返回空序列，多个结果按调用顺序排列。工具业务失败产生失败消息，执行设施或清理失败返回错误。
    组合(Effect, Effect) -> Effect--先左后右，嵌套组合保持原顺序，不并发、不执行。
Result：宿主执行结果，不是MCL值
    Ok(Message) | Err(执行错误)
    unwrap(&self) -> (Option<Message>, Option<执行错误>)
        行为：成功返回消息和nil，失败返回nil和原错误；只解包，不执行下一步，不转换消息内容。
```

```text

-- 公开
MclSource：命令来源，公开枚举
    Entity { entity: Entity, address: String, instance: Option<String> }
    External { identity: String, cancel: CancellationToken }
    audit_identity(&self) -> &str
        行为：实体来源返回真实节点地址，外部来源返回审计身份标识；外部标识按字符串记录。
    instance(&self) -> Option<&str>
        行为：实体来源读取可选执行实例，外部来源返回None。

MclInstruction：输入指令
    text: String
    arguments: Vec<serde_json::Value>--按问号位置传入，配置参数不强制数组

MclOperation：语法树，公开枚举
    Import { kind: ImportKind, locator: String, alias: String }
    Create { name: String, temporary: bool }
    Get(MessageExpression)
    Inject { source: MessageParameter, target: Selector }
    Config(ConfigOperation)
    Effect { name: String, arguments: Vec<EffectParameter> }

ImportKind：文件资源种类，公开枚举
    Message | Tool | Sandbox

ConfigOperation：设置操作，公开枚举
    Get
    Set { path: String, value: toml::Value }
    Delete { path: String }

Selector：Block消息序列选择器
    block: String
    range: Selection

Selection：选择范围，公开枚举
    All
    Index(i64)
    Range(i64, i64)

MessageExpression：有序消息来源
    sources: Vec<MessageSource>

MessageSource：消息来源，公开枚举
    PromptAlias(String)
    Selector(Selector)

MessageParameter：消息参数，公开枚举
    Expression(MessageExpression)
    Manual(usize)
    Empty

EffectParameter：效果参数，公开枚举
    ToolCalls(MessageExpression)--只允许tool_call的字段投影，原Storage选择单消息后取得tool_calls
    Expression(MessageExpression)
    Manual(usize)

MclValue：命令返回值，公开枚举
    Unit
    Turn(String)--start_turn返回的实际当前回合，Lua投影为{Turn=turn}，wire为data.kind=turn/value字符串
    Error(serde_json::Value)--type=error、message及request_id；唯一回复出口将非工具错误转换为此值
    Array { Message: Vec<serde_json::Value> }
    Config(toml::Table)
    BlockSnapshots(serde_json::Value)--指定Block的timeline与已提交快照映射，不含其他Block
    Inference { message: serde_json::Value, stop_reason: String }
    Import { kind: ImportKind, alias: String }
```

# error

## 类型

```text
-- 公开
MclError：命令错误
    kind: MclErrorKind
    message: String
    impl Display + std::error::Error

MclErrorKind：错误类别，公开枚举
    ParseFailed | ArgumentMismatch | SourceInvalid | TargetMissing | Closed
    AliasConflict | AliasMissing | ImportDenied | InvalidMessage | InvalidRange
    ConfigPathInvalid | ConfigTypeMismatch | StorageFailed | CommitUnknown
    CleanupFailed | EffectFailed | Cancelled | ReplyClosed
```

# 持有关系

```text
Expression → Arc<Node>
├── Empty / Read → 无输入 / Reference
├── Concat → 左、右Expression
└── Index / Slice → 子Expression与选择参数
eval → 借用宿主本次BTreeMap<Reference, Message>，不保留输入表
```

```text
-- 消息计算的持有关系
Lua执行实例
├── Expression → 不可变引用及组合结构
├── Effect → 有序步骤及各步固定选项
├── Result → 成功的Message或失败信息
└── Message → Rust侧不可变消息序列，不借用World或Lua Table

宿主受理的一次计算
├── 真实来源、目标实例、取消与完成责任
├── eval → 本次读取环境 → 消息快照
└── run → 已求值输入 → 顺序调用领域能力 → 最终结果
```

```text
Agent Entity
├── Agent（agent_core）
│   └── AgentQueue（agent_core）
├── PendingCommands（mcl_plugin，按需挂载）
├── Waiting（mcl_plugin，按需挂载）→ Pending → OperationPermit
├── 数据库及设置路径（所属领域）
└── 各资源alias到路径的集合（所属领域core）

共享LuaServices的mcl_execute服务
├── 真实source与实际Lua执行实例关联
└── MclCommand.reply接收端

mecs全局异步设施
└── execute_command
    ├── owned执行能力
    └── 存储及领域请求的oneshot接收端
```
