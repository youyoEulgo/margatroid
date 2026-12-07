# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，无内容不建空模块。
类型、函数使用二级标题，列出字段、签名和直接行为。
System分别列出事件、闭包结果、提交闭包及oneshot回复，使用Rust名称，空项为None。
不写独立逻辑段；持有关系使用树形图。
方法使用下列层级；--仅承载简短说明，执行逻辑写入行为。
method(args) -> xxx
    行为：
        xxx
```

# 板块定义

```text
# lib       inference/core/src/lib.rs；inference/plugin/src/lib.rs  模型配置Resource；Plugin安装
# components inference/core/src/components.rs                    ActiveInference
# events    inference/core/src/events.rs                          InitInference、InferenceRequest
# system    inference/plugin/src/system.rs                        请求路由
# handler   inference/plugin/src/handler.rs                       受理、协议适配及流监督
# types     inference/plugin/src/types.rs                         路由适配器、接收器及累积器
# types pub inference/core/src/types.rs                           请求、消息、结果及模型配置
# error     inference/core/src/error.rs                           InferenceError
```

# lib

## 类型

```text
-- 公开，定义于inference_core
ModelRoutes：安全模型投影和model_set使用的最近校验快照，公开Resource
    entries: BTreeMap<String, ModelRoute>--私有
    get(&self, id: &str) -> Option<&ModelRoute>
        行为：
            借用模型路由，不输出凭据。
    new(entries: BTreeMap<String, ModelRoute>) -> Self
    entries(&self) -> &BTreeMap<String, ModelRoute>
    replace(&mut self, routes: BTreeMap<String, ModelRoute>, configs: &[AgentInferenceConfig])
        行为：内部路由替换的唯一入口，替换调用方已校验的路由集合后，对传入受影响配置调用publish_current提交安全模型投影；不增加网络reload接口，不把端点或密钥交给回调。
    impl Resource for ModelRoutes
ModelChanged = Arc<dyn Fn(Option<PublicModelInfo>) + Send + Sync>
ModelObserverFactory：core定义的通用观察构造能力
    bind: Arc<dyn Fn(Entity) -> ModelChanged + Send + Sync>
    for_owner(&self, owner: Entity) -> ModelChanged
        行为：只调用注入构造函数；不引用客户端，不持World。
    impl Resource + Clone
ModelConfigFuture<T> = Pin<Box<dyn Future<Output=Result<T,InferenceError>> + Send>>
ModelConfigFile：公开Resource，Clone；不缓存文件内容
    path: PathBuf
    read: Arc<dyn Fn() -> ModelConfigFuture<String> + Send + Sync>
    load: Arc<dyn Fn() -> ModelConfigFuture<ModelRoutes> + Send + Sync>
    replace: Arc<dyn Fn(String) -> ModelConfigFuture<()> + Send + Sync>
    new(path, read, load, replace) -> Self
    path(&self) -> &Path
    read(&self) -> Future<Output=Result<String,InferenceError>>
    load(&self) -> Future<Output=Result<ModelRoutes,InferenceError>>
    replace(&self, content:String) -> Future<Output=Result<(),InferenceError>>
        行为：仅调用插件提供的文件操作能力；校验、文件IO和厂商选项由插件承担，不依赖DTO或HTTP框架。
```

```text
-- 公开，定义于inference_plugin
InferencePlugin：单次推理执行插件
    schedule: String
    routes: ModelRoutes
    path: Option<PathBuf>--open始终设置绝对来源路径；None仅供插件内显式内存测试构造
    open(path: &Path) -> Result<Self, InferenceError>
        行为：
            有界读取models.toml，完整校验provider、api_type及路由选项；
            失败不构造插件。
    impl Plugin for InferencePlugin
        build(self, app: &mut App)
            行为：
                检查运行设施，拒绝重复安装；
                schedule仅允许UPDATE或POST_UPDATE，拒绝PRE_UPDATE及无法证明顺序的自定义schedule；
                安装ModelRoutes、model_config_file提供的ModelConfigFile及共享reqwest HTTP客户端，挂载init_inference_system和inference_system。不通过临时握手取得Tokio Handle，不在Resource保存执行器Handle；
                推理启动进入普通异步闭包；模型选择/安全路由公共信息的实际变动通过注入的Agent公共信息入口提交agent.sync，查询路由和构造HTTP本身不发布。
```

# components

## 类型

```text
-- 公开
AgentInferenceConfig
    data: AgentInferenceData--只读Deref，不提供DerefMut
    updates: Arc<dyn Fn(Option<PublicModelInfo>) + Send + Sync>--通用值回调，不含客户端或其他core类型
    new(parameters: InferenceParameters, updates: impl Fn(Option<PublicModelInfo>) + Send + Sync + 'static) -> Self
    set(&mut self, parameters: InferenceParameters, routes: &ModelRoutes)
        行为：更新同一配置并publish_current，发送端公共视图去重未变化内容。
    publish_current(&self, routes: &ModelRoutes)
        行为：从实际模型键选择安全路由字段，缺失为None；通过必需通用回调提交安全公共值，网络绑定在plugin内完成。
AgentInferenceData
    parameters: InferenceParameters

ActiveInference：该Agent的当前推理句柄，公开组件
    current: Option<InferenceHandle>--初始化为None，不放入ToolTasks
    default() -> Self
        行为：同步创建current=None，不创建HTTP任务。
    impl Component for ActiveInference
```

# events

## 类型

```text
-- 公开
InitInference：推理句柄组件初始化请求，公开事件
    agent: Entity
    reply: Arc<Mutex<Option<oneshot::Sender<Result<(), InferenceError>>>>>
    impl Event for InitInference

InferenceRequest：推理请求，公开事件
    id: String
    agent: Entity
    turn: Option<String>
    tag: Option<serde_json::Value>--可选Driver自定义对象，由本次请求固定并用于消息投影
    messages: Vec<InferenceMessage>
    config: InferenceParameters
    cancel: CancellationToken
    reply: Arc<Mutex<Option<oneshot::Sender<Result<InferenceResponse, InferenceError>>>>>
    impl Event for InferenceRequest
```

# system

## 函数

```text
-- crate公开
init_inference_system(world: &mut World)
    处理事件：InitInference
    接收闭包结果：None
    提交闭包：None
    产出事件：None
    oneshot回复：Result<(), InferenceError>
    行为：
        InitInference -> handle_init_inference。

inference_system(world: &mut World)
    处理事件：InferenceRequest
    接收闭包结果：Result<InferenceLaunchOutput, InferenceLaunchError>
    提交闭包：launch_inference(InferenceContext) -> Future<Output = Result<InferenceLaunchOutput, InferenceLaunchError>>
    产出事件：None
    oneshot回复：Result<InferenceResponse, InferenceError>
    行为：
        所在schedule严格晚于中止System所在schedule；
        InferenceRequest -> handle_inference；
        闭包启动结果只收口启动交接，InferenceCleanupFinished核对Agent来源租约及真实完成后才唤醒Agent.wake。
```

# handler

## 函数

```text
-- crate公开
read_model_config(path: &Path) -> Result<String,InferenceError>
    行为：blocking调用方有界读取UTF-8，最多1MiB，不做模型语义校验。
parse_model_routes(source: &str) -> Result<ModelRoutes,InferenceError>
    行为：解析显式models列表，空列表构造空路由集合；逐项校验唯一id、model/api_key、HTTP前缀、provider/api_type适配组合及context_window，构造完整路由，错误文本经凭据隔离。
load_model_routes(path: &Path) -> Result<ModelRoutes,InferenceError>
    行为：read_model_config后parse_model_routes，不查询历史快照。
model_config_file(path: PathBuf) -> ModelConfigFile
    行为：构造read/load/replace异步能力，read和load每次spawn_blocking真实读来源文件。
        replace按同来源async Mutex串行化，锁随真实blocking worker持有；先预算和完整parse校验，再同目录NamedTempFile写入、继承原权限、sync_all、persist原路径并同步父目录；不生成备份，不在校验失败时改文件。
handle_init_inference(world: &mut World, request: InitInference)
    行为：
        认领reply，检查agent实体；
        不存在ActiveInference则挂载current=None的组件，已存在不覆盖；
        组件可查询后回复Ok(())，失败回复InferenceError。

validate_execution_tag(tag: Option<&serde_json::Value>) -> Result<(), InferenceError>
    行为：None与对象值合法，其他JSON值返回InvalidParameters；对象内部字段由Driver定义。

handle_inference(world: &mut World, request: InferenceRequest)
    行为：
        校验tag为None或JSON对象；非法返回InvalidParameters。tag作为独立元数据随StreamDelivery保存，DomainRequest与厂商请求仅持有实际推理内容。
        认领reply，检查完整Agent Entity、当前Agent.instance及本次生成来源租约、请求取消能力及所需运行组件；Closing拒绝普通请求。
        turn=None时为自由调用：Starting/Running可受理，不要求Agent已有turn，当前恰有turn也不隐式绑定。
        turn=Some(id)时要求非空、Agent为Running且当前有效turn与id一致；失效或不匹配沿原中止响应收口，不创建HTTP或监督任务。
        两种调用均执行ActiveInference检查，保留同Agent单个活跃推理限制，不用无turn绕过推理互斥。
        取得ModelConfigFile来源能力；真实文件插件不从启动快照选择执行路由。仅显式内存测试没有文件服务时沿用注入ModelRoutes。
        直接遍历当前Agent的Tools，以每条记录的alias、description及input_schema构造本次工具定义。
        将本次owned工具定义快照与请求交付监督闭包，文件型来源的HTTP请求在重新读文件后才构造。
        无文件服务的显式内存测试仍在受理时prepare_domain/build_request并交付已有http_request；后续工具调用始终按当前Tools查找并校验参数。
        从World唯一Clients克隆共享槽位；使用本次InferenceHandle持有的source_alive租约，固定完整Agent Entity/Agent.instance、显式可选turn及generation身份；每次发送重新筛选当前webui接收者，不固定起始发送器快照；
        同步登记尚未启动的共享InferenceHandle，防止异步提交窗口受理重叠请求；
        通过send_async_closure提交launch_inference。
        launch_inference在闭包内部创建监督任务并把JoinHandle交给同一共享句柄，不依赖全局执行器。ClientFrame::Text只携带已编码分片，不导入Axum消息、DTO插件或服务器框架发送器。
        提交失败回复错误。
```

```text
-- 私有
launch_inference(context: InferenceContext) -> Future<Output = Result<InferenceLaunchOutput, InferenceLaunchError>>
    行为：
        在普通异步闭包内启动supervise_inference，将真实JoinHandle写入已登记共享句柄；
        返回仅表示启动交接，不能解除ActiveInference并发限制。启动失败记录错误、完成原reply及启动失败通知，不保留一个永远未启动的句柄。

supervise_inference(context: InferenceContext) -> Future<Output = ()>
    行为：
        有ModelConfigFile时先await load，从最新校验结果按request.config.model查找路由，然后prepare_domain/build_request；不存在id或文件损坏明确失败，不使用旧ModelRoutes继续推理。
        文件worker真实返回后复检取消、关闭接受门及受理时起算deadline，失效不发HTTP；已构造请求后文件变化不改本次owned请求。
        无文件服务则取受理时已有http_request。
        建立有界mpsc::channel<ProviderFragment>并启动read_provider。成功响应提供session_extension时先await commit_session_extension，再调用finish_inference。
        完成响应时仅校验调用ID、名称和参数的结构，不校验名称是否已提供给模型。
        运行receive_stream，以其累积器作为唯一内容结果来源。
        正常结束校验协议终态；
        中止直接使用Agent上ActiveInference保存的当前取消句柄，控制本次分片接收闭包，先冻结接受门、关闭接收端并请求worker退出；
        不等工具或推理自然完成才取消。
        已确认的provider或流错误立即通过原reply交付一次；
        后台继续等待worker真实join，不提前释放ActiveInference。
        用户中止且清理成功返回冻结内容的Completed结果；
        清理预算耗尽及时返回CleanupFailed并发送完整error同步，原监督继续真实清理；若先前已交付终态则只记录CleanupFailed诊断并继续真实清理，不再次回复oneshot或发送第二条full。
        全部真实清理结束发送绑定Agent、实际来源有效租约和request_id的私有完成事件；
        通过原共享InferenceHandle的真实退出完成观察唤醒目标Agent.wake；完整Entity及Agent.instance仍匹配且非Closing时才唤醒。退出观察未完成则由异步等待者继续等待后提交一次World闭包，不逐帧复查，不自动finish_turn。
        不写历史、不执行工具、不重试推理。

read_provider(client:reqwest::Client,request:ProviderHttpRequest,cancel:CancellationToken,sender:mpsc::Sender<ProviderFragment>) -> Future<Output = Result<(), InferenceError>>
    行为：
        执行HTTP并有界解析SSE，按顺序发送ProviderFragment；
        不向前端发送，不维护另一份最终正文；
        发送失败或取消后退出并释放连接。

safe_stream_error(failure: InferenceError, secrets: &[String]) -> InferenceError
    行为：HTTP读取边界对decoder.push及decoder.finish返回的错误消息调用safe_error_field，先清理实际认证值和URL，再限制为4096字符；保留错误kind，details仅选择provider_code/provider_type/request_id字符串并按48/48/96字符预算分别脱敏，空详情恢复None。
safe_error_field(value: &str, secrets: &[String], limit: usize) -> String
    行为：按完整认证值替换后清理URL与控制字符，最后按字符预算截断。

read_provider_status_error(response: reqwest::Response, cancel: &CancellationToken, read_deadline: Duration, secrets: &[String]) -> Future<Output = InferenceError>
    行为：在既有期限和64KiB诊断读取预算内读取非成功响应，取消保留Cancelled；将实际状态、响应头、读取到的正文及截断/断流事实交给format_provider_status_error。
format_provider_status_error(status: StatusCode, headers: &HeaderMap, body: &[u8], diagnostic: Option<&str>, secrets: &[String]) -> InferenceError
    行为：保留有界脱敏HTTP状态、上游message/type/code/request_id；HTTP413或精确payload_too_large_error、payload_too_large、request_too_large、request_body_too_large机器code/type归一RequestBodyTooLarge。
        全部HTTP错误的details含http_status及可取得的request_id/provider_type/provider_code，各字符串在认证值与URL清理后采用96/48/48字符预算。正文仅用于有界诊断，实际请求大小和供应商上限按已知事实表达。其余HTTP失败保持ResponseStatus，Driver通过状态和机器字段决定重试。

receive_stream(gate:Arc<Mutex<StreamGate>>,cancel:CancellationToken,delivery:&mut StreamDelivery,receiver:mpsc::Receiver<ProviderFragment>) -> Future<Output=Result<(),InferenceError>>
    行为：
        每轮使用biased select!优先检查取消，再等待一个分片，不批量排空。
        取得分片后在接受门短锁内复检关闭状态；
        允许才先调用唯一accumulator.accept(fragment)提交分片；正文或思考实际变化时推进sequence。
        在同一接受门锁内从已提交的accumulator克隆content及reasoning完整累计文本，与sequence组成StreamTextSnapshot；尚未有内容的字段使用空字符串。
        释放接受门锁后才调用push_stream，前端出口不再接收原始delta；工具参数/usage/终态等不改变文本的片段继续正常累积，但不单独生成文本快照。
        同一生成的chunk按sequence保序投递，不跨generation合并；不为每次更新创建第二个累积器。
        网络发送不持锁、不阻塞接收循环。
        中止立即关闭接受门和receiver，丢弃未接受分片；
        不等待上游退出才冻结。
        正常和中止的Completed结果都从同一累积器生成，worker退出结果不得补写正文。

push_stream(delivery: &mut StreamDelivery, snapshot: StreamTextSnapshot)
    行为：
        按当前Clients槽位有界发送agent.message.chunk.sync，顶层content与reasoning均为必填字符串，表示同次接受门裁决之后的累计完整文本。
        不发送delta，不按reasoning布尔值选择某一侧单独追加；任一侧变化时两侧都随快照交付。
        address/turn/tag/generation保持本次执行身份，sequence为同一生成的文本快照序号，不是历史序号，也不是上游SSE数量。
        发送发生在累积器提交之后且接受门锁外，慢连接不阻塞累积器；队列Full/Closed按既有规则关闭受影响连接，不因单帧字节数关闭连接，不截断累计文本或回退为增量。
        生成结束仍经push_full发送原完整消息及终态，chunk不携带半成品tool_calls、usage、stop_reason或持久序号。

prepare_domain(request: &InferenceRequest, route: &ModelRoute, tools: Vec<InferenceToolDefinition>, session_extension: Option<String>) -> Result<DomainRequest,InferenceError>
    行为：复制请求内容与通用参数，使用route.model，携带会话字符串快照并调用normalize。
commit_session_extension(context: &InferenceContext, value: String) -> Future<Output = Result<(),InferenceError>>
    行为：升级Weak提交能力；World闭包验证cancel/source、Agent实际实例及非Closing、当前ActiveInference请求id和同一来源Arc后调用WorldAgentExt::agent_set_session_extension；等待实际提交回复。旧来源拒绝写回。
finish_inference(context: &mut InferenceContext, result: Result<InferenceResponse, InferenceError>)
    行为：关闭接受门，认领唯一reply时先调用push_full投影本次完整结果，再通过原oneshot发送result；不写历史或确认持久化。

push_full(delivery: &mut StreamDelivery, result: Result<&InferenceResponse, &InferenceError>)
    行为：
        生成agent.message.full.sync，携带address、turn、tag、generation及history_sequence=null，不输出消息sequence。
        成功转换为完整内部assistant，提供extension时附入消息，会话扩展只提交World：reasoning/content、tool_calls、usage、stop_reason及request_id；工具name映射tool_name、arguments JSON值编码成字符串，空可选字段省略。
        失败转换内部error消息并保留request_id、稳定code及可选details，full.error含code/message；不制造assistant正文或持久序号，不带replay/data。
        tag存在时将其克隆到完整assistant/error消息的tag字段；其余情况保持字段省略。只投影通用响应，不另建厂商内部消息或调用协议crate。

push_frame(delivery: &mut StreamDelivery, frame: serde_json::Value)
    行为：编码一次具体有序帧，调用Clients.send_scoped直接选择当次webui投递；Full/Closed取消对应慢连接，不丢弃单个chunk后继续冒充完整流，不等待网络或改变领域推理结果。

build_request(input: DomainRequest, route: ModelRoute) -> Result<ProviderHttpRequest, InferenceError>
    行为：
        按route明确的Vendor及ApiFormat构造支持的ApiAdapter；
        调用adapter.encode(input)经TryFrom完成领域消息到三种通用API格式的转换，再调用adapter.process_request进入对应厂商handler特化并生成HTTP请求；
        通用格式转换与厂商特化是两个独立职责，不能在通用层按某一家厂商的限制提前拒绝其他组合可处理的消息；
        不从URL或模型名猜测，不使用通用JSON请求壳修补或未知组合回退；
        输入DomainRequest持有通用内容和不透明扩展，具体厂商负责后续解释；当前HTTP序列化继续仅输出已有标准内容。
        具体厂商process完成最终HTTP body序列化后直接进入HTTP发送，不设置本地请求体大小检查或max_request_bytes配置。上游明确拒绝请求体超限时，由状态错误归一化返回RequestBodyTooLarge，Driver按code恢复。
        不在转换层改写上下文或压缩，Driver根据错误code决定恢复。原隐藏请求128MiB、单条文本4MiB、全文本16MiB大小拦截删除，语义及图片合法性校验保留。
```

# types

## 类型

```text
-- 私有
HttpRuntime：HTTP客户端、schedule及world: Arc<WorldClosureSender>，World持有的共享提交能力
InferenceContext：请求执行材料--session_extension: Option<String>、agent_instance: String、world: Weak<WorldClosureSender>、原请求及reply、可选http_request、model_config: Option<ModelConfigFile>、tools: Vec<InferenceToolDefinition>、deadline、HTTP客户端、取消能力和推流投影；原样保留Option<String>回合，不将None改成当前turn

StreamDelivery：前端出口，私有类型
    id: String--生成关联，wire中为generation，不是前端请求id
    agent: String--wire中为address
    instance: String
    turn: Option<String>
    tag: Option<serde_json::Value>--请求受理时克隆固定，chunk/full顶层始终出现，None输出null；完整assistant/error消息在Some时携带同一对象
    clients: Clients
    source_alive: Arc<AtomicBool>--本次InferenceHandle持有的来源租约，不来自Agent字段；Agent关闭或实际来源替换时显式退休；普通取消与回合中止保留租约，允许同generation终态full
InferenceLaunchOutput：已将监督任务交给共享句柄的启动事实
InferenceLaunchError：InferenceError及原回复、共享句柄关联，实现From<AsyncTaskError>

StreamTextSnapshot
    sequence: u64
    content: String
    reasoning: String
    行为：只在后端唯一累积器接受正文/思考后生成的一次owned投影，不是新的长期内容源；空累计字段为""。
StreamGate：本次流接受门
    closed: bool
    accumulator: ResponseAccumulator
    sequence: u64
    close(&mut self)
        行为：
            冻结本次累积内容，拒绝后续分片。

ProviderFragment：格式归一后的分片，私有枚举
    Content(String)
    Reasoning(String)
    ToolCallDelta { index: usize, id: Option<String>, name: Option<String>, arguments: String }
    Usage(InferenceUsage)
    Extension(Map<String,Value>)
    SessionExtension(String)
    Finished(InferenceStopReason)

ResponseAccumulator::accept(fragment) -> Result<Option<(bool,String)>>--实际接受的正文/思考变化，序号由StreamGate维护
ResponseAccumulator::response(&self) -> Result<InferenceResponse>--从唯一累积器取得响应与终态，不存在第二份AcceptedResponse
ResponseAccumulator：唯一响应累积器--正文、思考、工具调用、usage、停止原因及可选extension/session_extension；扩展按现有响应预算计量
stop_reason(format: ApiFormat, value: &str) -> Result<InferenceStopReason>
    行为：按明确API格式映射标准结束值。ChatCompletions识别stop/tool_calls/length/content_filter；Messages识别end_turn/stop_sequence/tool_use/max_tokens/model_context_window_exceeded/refusal；Responses未完成原因识别max_output_tokens/model_context_window_exceeded/content_filter。未知或跨格式值返回ResponseInvalid。

FormatDecoder：公共API格式的SSE解析状态--跨字节缓冲、协议索引、格式事件及完整结束校验
    responses_event(&mut self, kind: &str, value: &Value) -> Result<Vec<ProviderFragment>>
        行为：response.created建立开始状态；公共Responses事件形成正文、工具、usage及终态分片。未知事件返回ResponseInvalid，附最多128字节、以response.开头且仅含ASCII字母数字及._-的事件名；其余名称使用固定占位说明。
    push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>>
    finish(self) -> Result<Vec<ProviderFragment>>
        行为：以始终返回false的事件消费函数委托公共解析。
    push_with(&mut self, chunk: &[u8], consume_event: fn(&str, &Value) -> Result<bool>) -> Result<Vec<ProviderFragment>>
    finish_with(self, consume_event: fn(&str, &Value) -> Result<bool>) -> Result<Vec<ProviderFragment>>
    line_with(&mut self, line: &[u8], consume_event: fn(&str, &Value) -> Result<bool>) -> Result<Vec<ProviderFragment>>
    dispatch_with(&mut self, consume_event: fn(&str, &Value) -> Result<bool>) -> Result<Vec<ProviderFragment>>
        行为：由本次已选适配器提供事件消费函数；公共解析先完成字节预算、JSON、event/type一致性、终态和Responses开始状态校验，再调用消费函数；被消费的事件返回空分片，其余事件交回公共格式处理。finish_with继续要求完整终态。
ProviderDecoder：本次请求明确选择的响应解码路径，私有枚举
    Format(FormatDecoder)
    OpenAiResponses(FormatDecoder)
    push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>>
    finish(self) -> Result<Vec<ProviderFragment>>
        行为：Format委托公共格式解码；OpenAiResponses向公共解析绑定OpenAi<ResponsesRequest>::consume_event。保留同一FormatDecoder的缓冲、开始和终态状态。
    #[cfg(test)] format(&self) -> ApiFormat--测试读取选定路径的公共API格式

ApiFormat：格式，私有枚举
    ChatCompletions | Messages | Responses
Vendor：厂商，私有枚举
    OpenAi | Anthropic | DeepSeek | OpenRouter
ApiRequest：具体格式请求，私有枚举
    ChatCompletions(ChatCompletionsRequest)
    Messages(MessagesRequest)
    Responses(ResponsesRequest)
ApiMessage<T>：具体API消息及透明序列化的扩展包装
    message: T--serde flatten仅序列化标准消息
    extension: Option<Map<String,Value>>--serde skip
    new(message: T, extension: Option<Map<String,Value>>) -> Self
ChatCompletionsRequest / MessagesRequest / ResponsesRequest：插件自有具体格式结构体
    session_extension: Option<String>--三种请求均serde skip
    ChatCompletionsRequest.messages: Vec<ApiMessage<ChatMessage>>
    MessagesRequest.system: Vec<ApiMessage<Value>>
    MessagesRequest.messages: Vec<ApiMessage<MessagesMessage>>
    ResponsesRequest.input: Vec<ApiMessage<ResponsesInput>>
serialize_messages<S: Serializer>(messages: &[ApiMessage<MessagesMessage>], serializer: S) -> Result<S::Ok,S::Error>
    行为：仅序列化message，合并相邻同角色content，保留既有Messages原生布局；API材料中的扩展来源保持独立。
    impl TryFrom<DomainRequest> for ChatCompletionsRequest
    impl TryFrom<DomainRequest> for MessagesRequest
    impl TryFrom<DomainRequest> for ResponsesRequest
        type Error = InferenceError
        行为：
            完成第二层公共结构映射：消息、工具及公共参数转换为对应的具体API格式结构；不在此层合并厂商特化规则；
            reasoning-only assistant是合法领域输入：reasoning非空、content缺失或为空、tool_calls为空，不得仅据此在通用准入或通用Responses转换中报错；
            通用格式结构保留该assistant项及其只有reasoning、无正文和工具的区别，供下一层有类型的厂商handler决定请求投影；不提前丢弃，也不把reasoning写进正文或伪造专有reasoning item；
            第二层结构是插件内单次转换材料，既非HTTP最终JSON，也不回写领域消息、Block或历史。
ChatMessage：第二层Chat消息，私有枚举
    Assistant(ChatAssistant)
    Other(serde_json::Value)--公共格式的system/user/tool项
ChatAssistant：私有有类型值
    role: &'static str--assistant
    content: Option<String>
    reasoning_content: Option<String>--公共映射保留；具体厂商在第三层决定发送或省略
    tool_calls: Vec<serde_json::Value>
MessagesMessage：第二层Messages消息，私有枚举
    Assistant(MessagesAssistant)
    Other(serde_json::Value)
MessagesAssistant：私有有类型值
    role: &'static str--assistant
    content: Vec<serde_json::Value>--文本或tool_use块
    reasoning: Option<String>--只供第三层能力判断，不序列化为签名thinking块
ResponsesInput：第二层Responses输入，私有枚举
    Item(serde_json::Value)--已完成公共映射的消息或函数调用项
    ReasoningOnly { reasoning: String, content: Option<String> }--保留消息身份及缺失/空正文
ResponsesHttpRequest<'a>：第三层Responses HTTP序列化值
    request: &'a ResponsesRequest--flatten公共字段，公共input不直接序列化
    input: Vec<serde_json::Value>--由明确的厂商handler生成最终输入项
    行为：通用ResponsesRequest持有Vec<ApiMessage<ResponsesInput>>，具体厂商process从标准message构造HTTP输入，扩展保持原样直到此边界。
OpenAi<T> / Anthropic<T> / DeepSeek<T> / OpenRouter<T>：第三层具体厂商handler
    T：具体ChatCompletionsRequest、MessagesRequest或ResponsesRequest，不是ApiRequest枚举变体。
    process(&self, request: T) -> Result<ProviderHttpRequest, InferenceError>
        行为：
            仅OpenAi<ChatCompletionsRequest>、OpenAi<ResponsesRequest>、Anthropic<MessagesRequest>、DeepSeek<ChatCompletionsRequest>、DeepSeek<MessagesRequest>、DeepSeek<ResponsesRequest>、OpenRouter<ChatCompletionsRequest>实现process；
            以有类型字段处理厂商选项、鉴权和端点，附上同一组合选择的响应解码器；消息可表达性差异在此第三层处理。
            OpenAi<ResponsesRequest>选定ProviderDecoder::OpenAiResponses；其余具体handler按自身ApiFormat选定ProviderDecoder::Format。
            OpenAi<ResponsesRequest>对reasoning-only assistant保留其消息位置，输出role=assistant、content=""；缺失与空正文在此明确补成空字符串，不需要工具调用或专有reasoning item才能准入。
            不支持这种空assistant的Responses厂商在各自handler中从本次HTTP输入投影剔除该reasoning-only项，不统一影响OpenAi，也不删除原始领域消息。
            不支持独立历史reasoning的组合不发送该字段；正文或工具调用非空时必须保留并正常转换，不能因有reasoning就剔除整个assistant。
            Chat/Messages的能力映射同样属于各自组合：OpenAi<ChatCompletionsRequest>保留原来的reasoning-only拒绝，正常assistant省略reasoning_content；DeepSeek Chat按thinking选项决定独立reasoning_content，OpenRouter Chat保留该字段。
            Anthropic及DeepSeek Messages在各自handler拒绝无法形成文本或工具块的纯思考项，通过后再合并相邻assistant块；这些原有厂商策略不提前放进通用层。
            不依据URL或模型名猜测行为，不再以reasoning-only作为所有组合的统一失败条件。
    OpenAi<ResponsesRequest>::consume_event(kind: &str, value: &Value) -> Result<bool>
        行为：response.metadata要求metadata对象及非空response_id，校验成功返回true，由选定的专用解码路径消费；error和response.failed从顶层或嵌套error对象提取code/message形成ResponseInvalid，details保存可用provider_code/provider_type/request_id；顶层error事件的type仅为事件类型，provider_type取嵌套错误类型；请求关联优先错误对象再事件顶层；交HTTP边界脱敏；其余事件返回false。供应商审核元数据在此第三层释放，共享领域消息及累积器继续仅持有通用内容。
ApiAdapter：显式组合分派，私有枚举
    OpenAiChat(OpenAi<ChatCompletionsRequest>)
    OpenAiResponses(OpenAi<ResponsesRequest>)
    AnthropicMessages(Anthropic<MessagesRequest>)
    DeepSeekChat(DeepSeek<ChatCompletionsRequest>)
    DeepSeekMessages(DeepSeek<MessagesRequest>)
    DeepSeekResponses(DeepSeek<ResponsesRequest>)
    OpenRouterChat(OpenRouter<ChatCompletionsRequest>)
    encode(&self, request: DomainRequest) -> Result<ApiRequest, InferenceError>
        行为：仅按ApiFormat调用对应TryFrom<DomainRequest>，同格式不同厂商得到相同的公共转换结果；不再构造携带厂商能力的EncodeInput，不修改原始领域消息或持久历史。
    process_request(&self, request: ApiRequest) -> Result<ProviderHttpRequest, InferenceError>
        行为：配对ApiAdapter与具体ApiRequest，调用对应泛型handler.process；格式不匹配明确失败。
    约束：不以通用VendorAdapter在JSON对象上修补差异，不用ApiRequest枚举变体充当泛型T。
ProviderHttpRequest：HTTP请求--method、url、headers、body及本次厂商/API组合选择的响应解码器
    decoder: ProviderDecoder
    行为：
        响应沿请求所选组合逆向归一，具体厂商process交付配套解码路径。
        分片仍进入唯一累积器。
```

# types pub

## 类型

```text
PublicModelInfo
    id: String
    model: String
    provider: String
    api_type: String
    context_window_tokens: u64
    thinking: Option<String>
    reasoning_effort: Option<String>

-- 公开
InferenceHandle：本次推理句柄，公开类型
    request_id: String
    turn: Option<String>
    cancel: CancellationToken
    stop_stream: Arc<dyn Fn() + Send + Sync>--本次StreamGate关闭函数，由inference_plugin构造
    source_alive: Arc<AtomicBool>--本次生成租约，构造为true，正常完成不提前失效已入队full
    task: Arc<InferenceTaskState>--共享启动状态、Mutex<Option<JoinHandle<()>>>及完成通知
    attach_task(&self, task: JoinHandle<()>) -> Result<(), InferenceError>
        行为：
            只允许启动交接一次，未交接前is_finished始终为false；
            启动失败显式记录失败完成，不能误当真实运行任务退出。
    is_finished(&self) -> bool
        行为：
            区分未启动、运行中、启动失败和真实join完成，不以slot为None推断完成。
    source_lease(&self) -> Arc<AtomicBool>
        行为：返回同一生成的租约，plugin的stream及writer共享；普通cancel不失效租约，来源退休由retire_source单独执行。
    wait_finished(&self) -> Future<Output = Result<(), InferenceError>>
        行为：
            Agent退出流程等待真实监督任务结束或明确启动失败，不跨await持锁，不通过取走句柄使其他读者误判完成。
    retire_source(&self)
        行为：将source_alive置false，Agent关闭或实际来源替换时调用，使旧实例已入队帧失效；不代替实际取消和清理。
    cancel(&self)
        行为：
            同步调用stop_stream冻结接受门并触发cancel，不直接abort监督任务；保留source_alive，使正常回合中止仍可交付一次同generation终态full。
            回合中止仅对handle.turn==Some(被中止turn)调用；自由推理不受其他回合的start/finish/abort影响。Agent关闭及调用者取消仍取消并等待真实收口。

InferenceParameters：单次模型参数
    model: String--路由选择键
    temperature: Option<f32>
    max_output_tokens: Option<u32>
    top_p: Option<f32>
    stop: Vec<String>

ModelRoute：配置路由
    model: String--上游模型名
    provider: String
    api_type: String
    base_url: String
    api_key: String--不得写日志或对外投影
    context_window_tokens: u64
    thinking: Option<String>
    reasoning_effort: Option<String>

DomainRequest：拥有所有权的领域输入，明确内容与不透明扩展分离
    messages: Vec<InferenceMessage>
    tools: Vec<InferenceToolDefinition>
    config: InferenceParameters--编码前model替换为上游模型名
    session_extension: Option<String>--实际Agent会话字符串快照
    约束：不含provider、api_type、URL、密钥、HTTP材料、Entity、turn、执行句柄或channel；不并建第二份共享请求。

InferenceMessage：第一层推理领域消息，公开枚举；由AgentMessage经MCL映射，四个变体均带可选extension对象，通用转换保留原始扩展
    System { content: String, extension: Option<Map<String,Value>> }
    User { content: String, images: Vec<InferenceImage>, extension: Option<Map<String,Value>> }--JSON字段名为data，无images别名
    Assistant { reasoning: Option<String>, content: Option<String>, tool_calls: Vec<InferenceToolCall>, extension: Option<Map<String,Value>> }--允许reasoning-only；本类型仅接受system/user/assistant/tool四类领域推理消息
        行为：原始reasoning只保存一份；换厂商、换API格式时从同一原始消息重新转换，不以某个请求投影反向改写领域值或持久历史。
    Tool { call_id: String, content: String, images: Vec<InferenceImage>, failed: bool, extension: Option<Map<String,Value>> }--JSON字段名为data

InferenceToolDefinition：本次工具定义--name、description、input_schema
InferenceToolCall：模型调用--id、name、arguments
InferenceImage：图片--media_type、标准base64 data
InferenceUsage：用量--input_tokens、output_tokens、可选cache_hit_tokens

InferenceResponse：成功响应，通用语义与不透明消息/会话扩展分别持有
    reasoning: Option<String>--可读思考唯一副本，不随签名/回放再次保存
    content: Option<String>
    tool_calls: Vec<InferenceToolCall>
    usage: Option<InferenceUsage>
    stop_reason: InferenceStopReason
    extension: Option<Map<String,Value>>
    session_extension: Option<String>--None保持现值，Some字符串表示替换

InferenceStopReason：停止原因，公开枚举
    Completed | ToolCalls | Length | ContentFilter
    as_str(&self) -> &str--分别映射completed/tool_calls/length/content_filter
```

# error

## 类型

```text
-- 公开
InferenceError：执行错误
    kind: InferenceErrorKind
    message: String
    details: Option<serde_json::Value>--可选机器可读安全详情；全部HTTP失败包含http_status及可取得的request_id/provider_type/provider_code；OpenAI流式失败保留可取得的机器错误字段
    new(kind, message) -> Self--details初始化None
    impl Display + std::error::Error

InferenceErrorKind：错误类别，公开枚举
    InvalidRequest | AgentMissing | InferenceBusy | InvalidParameters | InvalidMessages | ToolMissing
    InvalidToolDefinition | ModelRouteMissing | InvalidModelRoute | UnsupportedFormat
    RequestFailed | RequestBodyTooLarge | ResponseStatus | ResponseInvalid | ResponseIncomplete | ResponseTooLarge
    Timeout | Cancelled | ReplyClosed | TaskPanicked | CleanupFailed
```

# 持有关系

```text
World
├── ModelRoutes: Resource
└── Agent Entity
    ├── Agent（agent_core）
    ├── ActiveInference（inference_core）
    │   └── Option<InferenceHandle>
    └── Tools（tool_resource_core）

supervise_inference
├── read_provider
│   └── mpsc::Sender<ProviderFragment>
├── receive_stream
│   ├── mpsc::Receiver<ProviderFragment>
│   └── StreamGate
│       └── ResponseAccumulator
├── 已接受分片的前端发送出口
└── 原请求oneshot回复端
```
