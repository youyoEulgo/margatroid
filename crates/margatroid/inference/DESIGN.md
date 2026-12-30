# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，仅列出有内容的模块。
类型、函数使用二级标题，列出字段、签名和直接行为。
System分别列出事件、异步结果、提交任务及oneshot回复，使用Rust名称，空项为None。
逻辑写在对应行为中；持有关系使用树形图。
方法使用下列层级；--仅承载简短说明，执行逻辑写入行为。
method(args) -> xxx
    行为：
        xxx
```

# 板块定义

```text
# lib         core/src/lib.rs；plugin/src/lib.rs  模型配置Resource；Plugin安装
# components  core/src/components.rs  ActiveInference
# events      core/src/events.rs  InferenceRequest
# system      plugin/src/system.rs  请求路由
# handler     plugin/src/handler.rs；plugin/src/types.rs  受理、build_request请求构造及流监督
# types       plugin/src/types.rs；plugin/src/handler.rs；plugin/src/google.rs；plugin/src/bedrock.rs；plugin/src/responses_providers.rs；plugin/src/mistral.rs；plugin/src/pi.rs  适配器、协议请求、流接收与累积类型
# types pub   core/src/types.rs；core/src/components.rs  请求、消息、结果、模型配置和公开模型信息
# error       core/src/error.rs  InferenceError
```

# lib

## 类型

```text
-- 公开，定义于inference_core
ModelRoutes：安全模型投影和model_set使用的最近校验快照，公开Resource
    entries: BTreeMap<String, ModelRoute>--私有
    get(&self, id: &str) -> Option<&ModelRoute>
        行为：
            借用模型路由，凭据仅供内部路由使用。
    new(entries: BTreeMap<String, ModelRoute>) -> Self
    entries(&self) -> &BTreeMap<String, ModelRoute>
    replace(&mut self, routes: BTreeMap<String, ModelRoute>, configs: &[AgentInferenceConfig])
        行为：内部路由替换的唯一入口，替换调用方已校验的路由集合后，对传入受影响配置调用publish_current提交安全模型投影；reload仅走内部入口，端点和密钥留在执行侧。
    impl Resource for ModelRoutes
ModelChanged = Arc<dyn Fn(Option<PublicModelInfo>) + Send + Sync>
InputPreparation(pub fn(&mut InferenceMessage))：core定义的可复制Resource；由插件注入，只处理调用者持有的推理输入，事件结构保持原样。
ModelObserverFactory：core定义的通用观察构造能力
    bind: Arc<dyn Fn(Entity) -> ModelChanged + Send + Sync>
    for_owner(&self, owner: Entity) -> ModelChanged
        行为：只调用注入构造函数；客户端绑定和World访问留在外部。
    impl Resource + Clone
ModelConfigFuture<T> = Pin<Box<dyn Future<Output=Result<T,InferenceError>> + Send>>
ModelConfigFile：公开Resource，Clone；按需读取文件内容
    path: PathBuf
    read: Arc<dyn Fn() -> ModelConfigFuture<String> + Send + Sync>
    load: Arc<dyn Fn() -> ModelConfigFuture<ModelRoutes> + Send + Sync>
    replace: Arc<dyn Fn(String) -> ModelConfigFuture<()> + Send + Sync>
    new(path, read, load, replace) -> Self
    path(&self) -> &Path
    read(&self) -> Future<Output=Result<String,InferenceError>>
    load(&self) -> Future<Output=Result<ModelRoutes,InferenceError>>
    replace(&self, content:String) -> Future<Output=Result<(),InferenceError>>
        行为：仅调用插件提供的文件操作能力；插件负责校验、文件IO和厂商选项，DTO和HTTP框架留在core之外。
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
            校验成功后才构造插件。
    impl Plugin for InferencePlugin
        build(self, app: &mut App)
            行为：
                检查运行设施，重复安装时报错；
                schedule仅允许UPDATE或POST_UPDATE，PRE_UPDATE及执行顺序待定的自定义schedule触发安装错误；
                安装ModelRoutes、InputPreparation(types::compact_input)、model_config_file提供的ModelConfigFile及共享reqwest HTTP客户端，挂载inference_system。任务直接交给运行时，Tokio Handle由执行器管理；
                system(inference_system).on::<InferenceSessionCommit>().on::<InferenceCleanupFinished>().on::<InferenceRequest>()
                推理直接由AsyncRuntimeHandle::spawn提交Output=()的任务；模型选择/安全路由公共信息的实际变动通过注入的Agent公共信息入口提交agent.sync，路由查询和HTTP构造仅读取配置。
```

# components

## 类型

```text
-- 公开
AgentInferenceConfig
    data: AgentInferenceData--只读访问仅实现Deref，配置方法承担通常由DerefMut提供的修改职责
    updates: Arc<dyn Fn(Option<PublicModelInfo>) + Send + Sync>--仅以通用值回调，客户端及其他core类型留在插件侧
    new(parameters: InferenceParameters, updates: impl Fn(Option<PublicModelInfo>) + Send + Sync + 'static) -> Self
    set(&mut self, parameters: InferenceParameters, routes: &ModelRoutes)
        行为：更新同一配置并publish_current，发送端公共视图仅发布变化的内容。
    publish_current(&self, routes: &ModelRoutes)
        行为：从实际模型键选择安全路由字段，缺失为None；通过必需通用回调提交安全公共值，网络绑定在plugin内完成。
AgentInferenceData
    parameters: InferenceParameters

ActiveInference：该Agent的当前推理句柄，公开组件
    current: Option<InferenceHandle>--初始化为None，独立于ToolTasks管理
    default() -> Self
        行为：同步创建current=None，HTTP任务在受理推理后启动。
    impl Component for ActiveInference
```

# events

## 类型

```text
-- 公开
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
inference_system(world: &mut World)
    处理事件：InferenceSessionCommit、InferenceCleanupFinished、InferenceRequest
    接收异步结果：InferenceCleanupFinished
    提交任务：handle_inference直接spawn启动和等待监督任务的future
    产出事件：启动提交失败时发送InferenceCleanupFinished
    oneshot回复：Result<InferenceResponse, InferenceError>
    行为：
        所在schedule严格晚于中止System所在schedule；
        InferenceSessionCommit -> handle_session_commit；
        InferenceCleanupFinished -> wake_current，核对来源存活、Entity、处于Starting或Running的Agent实例、请求id、来源Arc和句柄完成状态后才唤醒Agent，finish_turn由调用方控制；
        InferenceRequest -> handle_inference。
```

# handler

## 函数

```text
-- crate公开
read_model_config(path: &Path) -> Result<String,InferenceError>
    行为：blocking调用方有界读取UTF-8，最多1MiB，模型语义由解析步骤校验。
parse_model_routes(source: &str) -> Result<ModelRoutes,InferenceError>
    行为：解析显式models列表，空列表构造空路由集合；逐项校验唯一id、model、HTTP前缀、provider/api_type适配组合及context_window；把api_key及provider_config交具体厂商工厂校验鉴权和有类型选项，构造完整路由，错误文本经凭据隔离。
load_model_routes(path: &Path) -> Result<ModelRoutes,InferenceError>
    行为：read_model_config后parse_model_routes，路由取自本次读取。
model_config_file(path: PathBuf) -> ModelConfigFile
    行为：构造read/load/replace异步能力，read和load每次spawn_blocking真实读来源文件。
        replace按同来源async Mutex串行化，锁随真实blocking worker持有；先预算和完整parse校验，再同目录NamedTempFile写入、继承原权限、sync_all、persist原路径；Windows同步发布后的可写文件句柄，其余平台同步父目录；只持久化目标文件，校验失败时原文件保持原样。
validate_execution_tag(tag: Option<&serde_json::Value>) -> Result<(), InferenceError>
    行为：None与对象值合法，其他JSON值返回InvalidParameters；对象内部字段由Driver定义。

handle_inference(world: &mut World, request: InferenceRequest)
    行为：
        校验tag为None或JSON对象；其他类型返回InvalidParameters。tag作为独立元数据随StreamDelivery保存，DomainRequest与厂商请求仅持有实际推理内容。
        认领reply，检查完整Agent Entity、当前Agent.instance及本次生成来源租约、请求取消能力及所需运行组件；Closing时普通请求失败。
        turn=None时为自由调用：Starting/Running可受理，Agent的turn可有可空，请求保持turn=None。
        turn=Some(id)时要求id长度大于零、Agent为Running且当前有效turn与id一致；回合失效或id有差异时沿原中止响应收口，仅校验通过的请求进入后续流程。
        两种调用均执行ActiveInference检查，自由调用与绑定回合的调用共享同Agent单个活跃推理额度。
        通过请求id及当前活跃推理校验后，分别取得Agent.session_identity()与可选session_extension的owned快照交给DomainRequest；会话状态保持原值。实际选择的路由来源写入InferenceContext.session_source，在HTTP启动前固定。
        取得ModelConfigFile来源能力；文件模式按本次读取选择执行路由。仅显式纯内存测试沿用注入的ModelRoutes。
        直接遍历当前Agent的Tools，以每条记录的alias、description及input_schema构造本次工具定义。
        将本次owned工具定义快照与请求交付监督任务，文件型来源的HTTP请求在重新读文件后才构造。
        显式纯内存测试仍在受理时prepare_domain/build_request并交付已有http_request；后续工具调用始终按当前Tools查找并校验参数。
        从World唯一Clients克隆共享槽位；使用本次InferenceHandle持有的source_alive租约，固定完整Agent Entity/Agent.instance、显式可选turn及generation身份；每次发送按当时的注册信息筛选webui接收者；
        启动前同步登记共享InferenceHandle，异步提交期间同一Agent保持互斥；
        取得RuntimeEventSender，直接由AsyncRuntimeHandle::spawn提交持有launch guard的future；依次await launch_inference和notify_cleanup。
        spawn提交失败时future释放guard，完成原reply与待启动句柄；记录错误并发送InferenceCleanupFinished。
        ClientFrame::Text只携带已编码分片，Axum消息、DTO插件和服务器框架发送器留在传输侧。
```

```text
-- 私有
launch_inference(mut launch: InferenceLaunchGuard) -> Future<Output = ()>
    行为：
        std::panic::catch_unwind包裹attach_supervisor(&launch)；成功解除guard，交接错误直接调用launch.fail，panic映射为TaskPanicked后调用launch.fail。

attach_supervisor(launch: &InferenceLaunchGuard) -> Result<(), InferenceError>
    行为：
        tokio::spawn监督任务，任务等待oneshot启动门放行后才认领context并调用supervise_inference。attach_task失败直接返回错误，启动门关闭使任务退出；成功写入真实JoinHandle后放行。

supervise_inference(context: InferenceContext) -> Future<Output = ()>
    行为：
        有ModelConfigFile时先await load，从最新校验结果按request.config.model查找路由，然后prepare_domain/build_request；id缺失或文件损坏时直接失败，ModelRoutes仅供纯内存测试选择执行路由。
        文件worker真实返回后复检取消、关闭接受门及受理时起算deadline，仅在检查通过后发送HTTP；文件后续变化时本次owned请求保持原值。
        纯内存测试取受理时已有http_request。
        建立有界mpsc::channel<ProviderFragment>并启动read_provider_with_diagnostics；ProviderDiagnosticSink取本次StreamDelivery捕获的可选AgentStorage和Agent/request/turn/instance上下文。成功响应提供session_extension时先await commit_session_extension，再调用finish_inference。
        完成响应时仅校验调用ID、名称和参数的结构，工具名称查找留到实际调用时。
        运行receive_stream，以其累积器作为唯一内容结果来源。
        正常结束校验协议终态；
        中止直接使用Agent上ActiveInference保存的当前取消句柄，控制本次分片接收，先冻结接受门、关闭接收端并请求worker退出；
        工具或推理运行期间收到中止即执行取消。
        已确认的provider或流错误立即通过原reply交付一次；
        后台继续等待worker真实join，期间保留ActiveInference。
        用户中止且清理成功返回冻结内容的Completed结果；
        清理预算耗尽时仅通过待回复的oneshot返回CleanupFailed；已交付终态时仅记录CleanupFailed诊断。原监督继续清理，oneshot和成功full各至多交付一次。
        历史写入与重试交给Driver，工具执行交给工具领域。

notify_cleanup(handle: InferenceHandle, events: RuntimeEventSender, cleanup: InferenceCleanupFinished) -> Future<Output = ()>
    行为：在同一受理任务内await handle.wait_finished()，失败记录错误，完成后发送一次cleanup；等待与通知共用本次任务，由完成信号驱动。

ProviderDiagnosticSink：私有，定义于plugin/src/handler.rs
    storage: Option<AgentStorage>--默认None
    context: Value--本次Agent/request_id/turn/instance对象，默认值为null
read_provider_with_diagnostics(client:reqwest::Client,request:ProviderHttpRequest,cancel:CancellationToken,sender:mpsc::Sender<ProviderFragment>,deadlines:(Duration,Duration),diagnostic_sink:ProviderDiagnosticSink) -> Future<Output = Result<(), InferenceError>>
    行为：
        执行HTTP，将网络字节块交所选ProviderDecoder有界解析SSE或AWS EventStream，按顺序发送ProviderFragment；正文仅由接收端累积。
        HTTP成功后持有decoder.diagnostics返回的独立共享句柄；每次push后先await report_provider_diagnostics，再交付已知分片或传播解码错误；finish消费decoder后仍使用该句柄，成功、错误、取消、断流均最后提取诊断与合并计数。
        正常报告后保留推理结果；若同时有推理和报告失败，返回CleanupFailed并附原错误。报告CleanupFailed优先于取消结果；取消后仍等待已开始的日志worker，监督沿既有真实join收口。
report_provider_diagnostics(diagnostics:&SharedDecoderDiagnostics,finished:bool,secrets:&[String],sink:&ProviderDiagnosticSink) -> Future<Output=Result<(),InferenceError>>
    行为：drain后释放诊断锁；逐条safe_error_field脱敏并限4096字符。已绑定storage时spawn_blocking调用append_agent_log，使用Warn/Host、stage=inference.decode及本次上下文，await真实join与提交探针；storage为None时使用tracing::warn。写入或join失败时对该条已脱敏报告使用tracing::error显式输出，继续尝试其余条目，最终返回CleanupFailed；持久日志仅使用既有Agent存储。
#[cfg(test)] read_provider / read_provider_with_timeouts
    行为：使用storage为None的ProviderDiagnosticSink委托read_provider_with_diagnostics；read_provider使用180秒请求与60秒流空闲期限。

provider_error_secrets(headers: &HeaderMap) -> Vec<String>
    行为：收集实际authorization/x-api-key/api-key/x-goog-api-key/x-amz-security-token及Bearer值、SigV4 Credential中的access key ID，按长度降序去重，供HTTP与decoder错误清理。
safe_stream_error(failure: InferenceError, secrets: &[String]) -> InferenceError
    行为：HTTP读取边界对decoder.push及decoder.finish返回的错误消息调用safe_error_field，先清理实际认证值和URL，再限制为4096字符；保留错误kind，details选择provider_code/provider_type/request_id字符串并按48/48/96字符预算分别脱敏，仅ProviderError另保留适配器生成的布尔retryable，空详情恢复None。
safe_error_field(value: &str, secrets: &[String], limit: usize) -> String
    行为：按完整认证值替换后清理URL与控制字符，最后按字符预算截断。

read_provider_status_error(response: reqwest::Response, cancel: &CancellationToken, read_deadline: Duration, secrets: &[String]) -> Future<Output = InferenceError>
    行为：在既有期限和64KiB诊断读取预算内读取2xx范围外的响应，取消保留Cancelled；将实际状态、响应头、读取到的正文及截断/断流事实交给format_provider_status_error。
format_provider_status_error(status: StatusCode, headers: &HeaderMap, body: &[u8], diagnostic: Option<&str>, secrets: &[String]) -> InferenceError
    行为：保留有界脱敏HTTP状态、上游message/type/code/request_id；HTTP413或精确payload_too_large_error、payload_too_large、request_too_large、request_body_too_large机器code/type归一RequestBodyTooLarge。
        全部HTTP错误的details含http_status及可取得的request_id/provider_type/provider_code，各字符串在认证值与URL清理后采用96/48/48字符预算。正文仅用于有界诊断，实际请求大小和供应商上限按已知事实表达。其余HTTP失败保持ResponseStatus，仅408/425/429/500/502/503/504设置retryable=true，其他状态为false。

receive_stream(gate:Arc<Mutex<StreamGate>>,cancel:CancellationToken,delivery:&mut StreamDelivery,receiver:mpsc::Receiver<ProviderFragment>) -> Future<Output=Result<(),InferenceError>>
    行为：
        每轮使用biased select!优先检查取消，每轮只接收一个分片。
        取得分片后在接受门短锁内复检关闭状态；
        允许才先调用唯一accumulator.accept(fragment)提交分片；正文或思考实际变化时推进sequence。
        在同一接受门锁内从已提交的accumulator克隆content及reasoning完整累计文本，与sequence组成StreamTextSnapshot；累计长度为零的字段使用空字符串。
        释放接受门锁后才调用push_stream，前端仅接收累计文本快照；工具参数/usage/终态等片段正常累积，仅文本变化触发快照。
        同一生成的chunk按sequence保序投递，各generation独立投递，每次更新复用同一累积器。
        网络发送在锁外异步进行，接收循环继续运行。
        中止立即关闭接受门和receiver，丢弃门外分片；
        冻结在请求上游退出前完成。
        正常和中止的Completed结果都从同一累积器生成，正文以接受门关闭时的内容为准。

stream_stopper(gate: &Arc<Mutex<StreamGate>>) -> Arc<dyn Fn()+Send+Sync>--弱引用gate，取消时升级成功则关门，累积器随监督者释放。
frozen_response(gate: &Arc<Mutex<StreamGate>>) -> InferenceResponse--锁内关门并take累积器，锁外移动已接受的正文和思考，返回调用、扩展和用量均为空的Completed。
push_stream(delivery: &mut StreamDelivery, snapshot: StreamTextSnapshot)
    行为：
        局部Chunk借用快照和delivery字段，按当前Clients槽位有界发送agent.message.chunk.sync，顶层content与reasoning均为必填字符串，表示同次接受门裁决之后的累计完整文本。
        任一侧的delta触发双侧完整快照，reasoning布尔值的两种取值采用同一交付规则。
        address/turn/tag/generation保持本次执行身份，sequence为同一生成的文本快照序号，独立于历史序号和上游SSE计数。
        发送发生在累积器提交之后且接受门锁外，累积器可继续接收；仅队列Full/Closed时按既有规则关闭受影响连接。任意大小的单帧均携带完整累计文本。
        生成成功经push_full发送完整消息及终态，chunk仅投影执行身份、快照序号及累计文本，tool_calls、usage、stop_reason按终态处理，持久序号属于历史。

prepare_domain(request: &mut InferenceRequest, route: &ModelRoute, tools: Vec<InferenceToolDefinition>, session_identity: String, session_extension: Option<String>) -> Result<DomainRequest,InferenceError>
    行为：take移出请求消息，原请求的消息集合置空；复制通用参数，使用route.model，携带独立稳定身份与原样传递的会话状态快照并调用normalize。
commit_session_extension(context: &InferenceContext, value: String) -> Future<Output = Result<(),InferenceError>>
    行为：用context.session_source包装响应value为SessionEnvelope字符串，来源缺失返回InvalidRequest；升级Weak提交能力，通过Reply::channel发送InferenceSessionCommit并等待实际提交回复。

handle_session_commit(world: &mut World, commit: InferenceSessionCommit)
    行为：验证cancel/source、Agent实际实例及Starting或Running状态、当前ActiveInference请求id、同一来源Arc及句柄取消标记为false后调用WorldAgentExt::agent_set_session_extension；Agent插件回调负责数据库先于内存更新。旧来源写回失败，通过reply.send返回结果。
finish_inference(context: &mut InferenceContext, result: Result<InferenceResponse, InferenceError>)
    行为：关闭接受门，认领唯一reply时只对Ok调用push_full，再通过原oneshot发送result；Err仅通过原oneshot交给调用方处理。

push_full(delivery: &mut StreamDelivery, response: &InferenceResponse)
    行为：
        生成agent.message.full.sync，携带address、turn、tag、generation及message，history_sequence、error和消息sequence留在该投影之外。
        成功转换为完整内部assistant，提供extension时附入消息，会话扩展只提交World：reasoning/content、tool_calls、usage、stop_reason及request_id；工具name映射tool_name、arguments JSON值编码成字符串，空可选字段省略。
        局部Full借用Assistant和delivery对应字段，Call只为arguments编码分配字符串。tag存在时同一借用也作为完整assistant消息的tag字段；其余情况保持字段省略。只投影通用响应，厂商内部消息和协议crate均在投影范围之外。

push_frame(delivery: &StreamDelivery, frame: &impl Serialize)
    行为：编码一次具体有序帧，调用Clients.send_scoped直接选择当次webui投递；Full/Closed取消对应慢连接，该连接的流随即终止；网络异步发送，领域推理结果保持原值。

build_request(input: DomainRequest, route: &ModelRoute) -> Result<ProviderHttpRequest, InferenceError>
    行为：
        先用SessionSource::from_route(route).unwrap校验并解包input.session_extension；envelope校验失败时返回InvalidRequest，来源有差异时仅将本次输入置None，Agent保存值保持原样。
        按route明确的Vendor及ApiFormat构造支持的ApiAdapter；
        调用adapter.encode(input)经TryFrom完成领域消息到六种具体API格式的转换，再调用adapter.process_request进入对应厂商handler特化并生成HTTP请求；
        通用格式转换与厂商特化是两个独立职责，通用层保留各组合可处理的消息，具体厂商限制仅在特化层校验；
        仅按显式provider/API选择具体请求类型，URL和模型名仅作请求参数，矩阵外组合返回路由错误；
        输入DomainRequest持有通用内容和原样传递的扩展，具体厂商解释匹配的原生布局及缓存身份，生成最终HTTP字段与配套解码器。
        具体厂商process完成最终HTTP body序列化后直接进入HTTP发送，请求体大小上限由上游控制，本地配置仅含既定路由字段。上游明确报告请求体超限时，由状态错误归一化返回RequestBodyTooLarge，Driver按code恢复。
        转换层保持上下文原样，Driver根据错误code决定压缩与恢复。请求端校验消息语义和图片格式，请求体大小由上游服务判定。
```

# types

## 类型

```text
-- 私有
DecoderDiagnostics：请求内兼容诊断缓冲，Default；独立于领域消息和响应
    pending: Vec<String>
    reported: HashSet<String>
    repeated: u64
    report(&mut self,key:String,message:String)
        行为：首次且已报告种类少于32时保存key并排入pending；重复或超过上限时仅饱和累计repeated。
    drain(&mut self,finished:bool) -> Vec<String>
        行为：取走pending；finished且repeated>0时追加合并次数报告并归零计数。
SharedDecoderDiagnostics = Arc<Mutex<DecoderDiagnostics>>
protocol_diagnostic_name(name:&str) -> &str
    行为：保留长度1至128字节、仅ASCII字母数字及._-的名称，其余返回固定占位符。
report_provider_diagnostic(diagnostics:&SharedDecoderDiagnostics,key:String,message:String)
    行为：锁定同一缓冲并调用report，IO在锁外执行。

HttpRuntime：HTTP客户端及world: Arc<RuntimeEventSender>，World持有的共享提交能力
InferenceContext：请求执行材料--session_identity: String、session_extension: Option<String>、session_source: Option<SessionSource>（实际HTTP路由启动前捕获）、agent_instance: String、world: Weak<RuntimeEventSender>、原请求及reply、可选http_request、model_config: Option<ModelConfigFile>、tools: Vec<InferenceToolDefinition>、deadline、HTTP客户端、取消能力和推流投影；原样保留Option<String>回合，None保持为None

SessionSource：私有会话状态来源，Serialize/Deserialize，deny_unknown_fields
    provider/api/model/scope: String
    from_route(route: &ModelRoute) -> Self
        行为：provider/api/model来自显式路由；scope为(base_url,api_key,provider_config,thinking,reasoning_effort)的JSON元组编码SHA256小写十六进制，凭据仅参与摘要计算。
    wrap(&self, value: String) -> String--序列化version=1的SessionEnvelope
    unwrap(&self, stored: Option<&str>) -> Result<Option<String>>
        行为：None返回None；严格反序列化SessionEnvelope，version须为1、来源字段长度均大于零、scope须64位小写十六进制，否则InvalidRequest；source相等才返回Some(value)，包括空字符串，否则None。
SessionEnvelope：私有持久格式，Serialize/Deserialize，deny_unknown_fields
    version: u32 / source: SessionSource / value: String

StreamDelivery：前端出口，私有类型
    id: String--生成关联，wire中为generation，独立于前端请求id
    agent: String--wire中为address
    turn: Option<String>
    tag: Option<serde_json::Value>--请求受理时克隆固定，chunk/full顶层始终出现，None输出null；完整assistant消息在Some时携带同一对象
    clients: Clients
    diagnostic_storage: Option<AgentStorage>--受理时从同一Agent捕获的既有存储，供HTTP worker报告，仅在服务端使用
    source_alive: Arc<AtomicBool>--本次InferenceHandle持有的来源租约，独立于Agent字段；Agent关闭或实际来源替换时显式退休；普通取消与回合中止保留租约，允许同generation终态full
InferenceLaunchGuard：slot: Arc<Mutex<Option<InferenceContext>>>、handle: InferenceHandle、armed: bool；fail解除guard，调用handle.fail_launch标记待启动句柄失败，若能认领context则调用finish_inference完成原reply；Drop在armed时以TaskPanicked调用fail
InferenceCleanupFinished：agent: Entity、request_id: String、source: Arc<AtomicBool>、instance: String；私有Event，Clone
InferenceSessionCommit：agent: Entity、instance: String、request_id: String、source: Arc<AtomicBool>、cancel: CancellationToken、value: String、reply: Reply<Result<(), InferenceError>>；私有Event，Clone

StreamTextSnapshot
    sequence: u64
    content: String
    reasoning: String
    行为：只在后端唯一累积器接受正文/思考后生成的一次owned投影，长期内容由唯一累积器管理；空累计字段为""。
StreamGate：本次流接受门
    closed: bool
    accumulator: ResponseAccumulator
    sequence: u64
    close(&mut self)
        行为：
            冻结本次累积内容，关闭分片入口。

ProviderFragment：格式归一后的分片，私有枚举
    Content(String)
    Reasoning(String)
    ToolCallDelta { index: usize, id: Option<String>, name: Option<String>, arguments: String }
    Usage(InferenceUsage)
    Extension(Map<String,Value>)
    SessionExtension(String)
    Finished(InferenceStopReason)

ResponseAccumulator::accept(fragment) -> Result<Option<(bool,String)>>--实际接受的正文/思考变化，序号由StreamGate维护
ResponseAccumulator::response(self) -> Result<InferenceResponse>--真实worker结束后从已关闭的接受门take出唯一累积器，锁外消费正文、思考、扩展、调用和终态，直接生成InferenceResponse，省去AcceptedResponse中间副本
ResponseAccumulator：唯一响应累积器--正文、思考、工具调用、usage、停止原因及可选extension/session_extension；扩展按现有响应预算计量
stop_reason(format: ApiFormat, value: &str) -> Result<InferenceStopReason>
    行为：按明确API格式映射标准结束值。ChatCompletions识别stop/tool_calls/length/content_filter；Messages识别end_turn/stop_sequence/tool_use/max_tokens/model_context_window_exceeded/refusal；Responses的incomplete原因识别max_output_tokens/model_context_window_exceeded/content_filter。枚举外或跨格式的值返回ResponseInvalid。

responses_event_name(kind: &str) -> &str
    行为：仅保留最多128字节、以response.开头且仅含ASCII字母数字及._-的事件名；其余返回固定占位说明。

FormatDecoder：公共Chat/Messages/Responses格式的SSE解析状态--跨字节缓冲、协议索引、格式事件及完整结束校验
    diagnostics: SharedDecoderDiagnostics
    recent_response_events: VecDeque<String>--仅驻内存，最近8个经responses_event_name处理的Responses事件名，连续相同名称合并
    codex_events: bool--仅NativeDecoder的provider=openai-codex启用；response.done按response.status归一completed/incomplete，failed/cancelled与其他状态失败
    responses_event(&mut self, kind: &str, value: &Value) -> Result<Vec<ProviderFragment>>
        行为：response.created建立开始状态；queued/in_progress仅表示进度；已知输出项形成正文、思考、工具、usage及真实终态分片。协议映射外的事件调用report_response_behavior后返回空分片；映射外的输出项仅按索引记录有界类型，完成项、内容part及终态快照中的此类项和part均报告。文本哈希与终态闭合检查仅覆盖已知项。已知项索引、类型、工具参数、正文哈希及终态status仍校验。
    report_response_behavior(&self,kind:&str,value:&Value,subject:&str)
        行为：report_provider_diagnostic写入有界当前事件名、subject、最近事件、已解析输出种类与仍开启的项数；对固定字段sequence_number/output_index/content_index/item_id/delta/audio/transcript/text/response/item/part仅报告缺失、JSON类型与长度，字段值留在解码器内。
    report_messages_behavior(&self,kind:&str,subject:&str)
        行为：报告有界事件及映射外的块/增量类型，继续已知内容。
    messages_event(&mut self,kind:&str,value:&Value) -> Result<Vec<ProviderFragment>>
        行为：映射外的事件报告并返回空分片；映射外的块仅按索引记录有界类型，此类块上的增量及映射外的增量均报告；已知类型冲突、索引错误及已知块仍开启时校验失败；message_delta/message_stop只以已知块检查闭合，仍要求真实stop_reason和message_stop。

    push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>>
    finish(self) -> Result<Vec<ProviderFragment>>
        行为：以始终返回false的事件消费函数委托公共解析。
    push_with(&mut self, chunk: &[u8], consume_event: impl FnMut(&str, &mut Value) -> Result<bool>) -> Result<Vec<ProviderFragment>>
    finish_with(self, consume_event: impl FnMut(&str, &mut Value) -> Result<bool>) -> Result<Vec<ProviderFragment>>
    line_with(&mut self, line: &[u8], consume_event: &mut dyn FnMut(&str, &mut Value) -> Result<bool>) -> Result<Vec<ProviderFragment>>
    dispatch_with(&mut self, consume_event: &mut dyn FnMut(&str, &mut Value) -> Result<bool>) -> Result<Vec<ProviderFragment>>
        行为：所选适配器提供事件消费函数；沿用字节预算、JSON和event/type一致性校验；Responses记录有界原始事件名。终态后仅对映射外的Responses/Messages事件记录报告并保持终态，收到已知数据则失败；Codex按既有配置归一response.done；error/response.failed先交厂商处理。Responses创建前的映射外事件及queued/in_progress报告后继续等待开始事件，已知内容仍要求response.created；其余事件经厂商观察后交公共格式解码。finish_with仍要求真实终态。
supported_messages_block(kind:&str) -> bool--text/thinking/redacted_thinking/tool_use
known_messages_event(kind:&str) -> bool--公共Messages已知事件与error的分类
supported_response_item(kind:&str) -> bool--message/reasoning/function_call
known_responses_event(kind:&str) -> bool--公共Responses生命周期、内容、metadata、Codex done及失败事件的分类

ProviderDecoder：本次请求明确选择的响应解码路径，私有枚举
    OpenAiChat(NativeDecoder)
    DeepSeekChat(NativeDecoder)
    OpenAiResponses(NativeDecoder)
    AnthropicMessages(NativeDecoder)
    OpenRouterChat(NativeDecoder)
    OpenRouterResponses(NativeDecoder)
    OpenRouterMessages(NativeDecoder)
    DeepSeekResponses(NativeDecoder)
    DeepSeekMessages(NativeDecoder)
    AzureResponses(NativeDecoder)
    CodexResponses(NativeDecoder)
    Google(GoogleDecoder)
    Vertex(GoogleDecoder)
    Bedrock(BedrockDecoder)
    Mistral(MistralDecoder)
    Pi(PiDecoder)
    push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>>
    finish(self) -> Result<Vec<ProviderFragment>>
        行为：原有九条路径及Azure/Codex委托NativeDecoder，在同一FormatDecoder观察原生事件并保留公共缓冲、开始及终态校验；Google/Vertex、Bedrock、Mistral、Pi分别委托对应具体decoder的push/finish。
    diagnostics(&self) -> SharedDecoderDiagnostics--取得本次解码器的诊断缓冲，生命周期独立于消耗型finish
    #[cfg(test)] format(&self) -> ApiFormat--测试读取选定路径的公共API格式

ReplaySource：具体厂商原生扩展的来源
    provider: String
    api: ApiFormat
    model: String
    scope: String--Transport::scope生成端点、API key及路由thinking/effort配置的长度前缀SHA-256摘要
    prefix: String--工具定义及原始领域消息前缀的长度前缀SHA-256摘要，消息序列化时移除extension
    envelope(&self, guard: Value, items: Vec<Value>) -> Map<String,Value>
        行为：逐键构造对象，写入version=1、provider、api、model、scope、prefix，移动guard和items。
    matches(&self, extension: &Map<String,Value>, guard: &Value) -> bool
        行为：逐项比较version、provider、api、model、scope、prefix及guard。
NativeDecoder
    decoder: FormatDecoder
    capture: NativeCapture
    new(api: ApiFormat, provider: &str, model: &str, scope: String, prefix: String) -> Self
    push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>>
    finish(self) -> Result<Vec<ProviderFragment>>
        行为：公共解析调用capture.observe观察事件，再将通用分片交capture.accept。
compact_input(message: &mut InferenceMessage) -- 仅处理Assistant中带来源字段且guard匹配的v1扩展。Responses、Messages、Converse分别按items处理正文与思考，Responses也逐个处理content_parts、reasoning_parts与summary_parts；Pi单独处理blocks中text/thinking的命名区间。仅优化推理副本，仍由适配器校验来源。
compact_segments(array: Option<&mut Value>, text: &str, named: bool) -- 按命名offset/length对象或二元数组预检每项结构、加法、文本切片和UTF-8边界，预检失败时保持原值。双指针原地合并相邻区间，truncate并释放多余容量。
append_segment(ranges: &mut Value, start: usize, length: usize) -- 仅操作解码器创建的区间数组；尾项终点等于start则累加长度，否则追加[start,length]。Responses分别处理item与每个part，Messages按块独立处理。
check_metadata(value: &impl Serialize) -> Result<()> -- 局部Budget(usize)实现Write，to_writer按转义后字节数累计，超过4MiB即返回ResponseTooLarge，其余序列化错误为ResponseInvalid，编码过程仅累计字节数。
NativeCapture
    source: ReplaySource
    diagnostics: SharedDecoderDiagnostics--与FormatDecoder持有同一缓冲
    items: BTreeMap<usize,Value>
    content_bytes: usize
    reasoning_bytes: usize
    content_hash: Sha256
    reasoning_hash: Sha256
    chat_reasoning: String--单次流解码材料
    calls: BTreeMap<usize,(String,String,String)>
    observe(&mut self, kind: &str, value: &mut Value) -> Result<bool>
        行为：OpenAI Responses先调用consume_event；Responses仅捕获支持的item及part，映射外的项交公共解码报告；校验原生字段并记录item身份、status、phase、call_id、name、encrypted_content及文本区间；按content_index/summary_index维护content_parts/summary_parts/reasoning_parts，每个part保留type及segments，索引须小于256，同索引类型变化返回ResponseInvalid。Messages仅捕获支持的块及增量，校验字段后记录块type、signature、data、id、name及区间，signature delta追加。Chat调用observe_chat；原生布局按4MiB预算校验，其余事件返回false交公共格式解码。
    observe_chat(&mut self, value: &mut Value) -> Result<()>
        行为：按reasoning_content/reasoning/reasoning_text顺序读取delta或完整message的首个长度大于零的字符串字段，保存原字段选择；reasoning_text转换为公共reasoning_content后交格式解码。移出reasoning_opaque及reasoning_details，校验opaque字符串、详情类型及id/format/signature/index。text/summary按类型及index合并相邻片段，签名单独到达的text可为空；encrypted保留data；映射外的详情在字段解析前报告，仅解析已知内容。
    finish_chat_details(&mut self) -> Result<Vec<ProviderFragment>>
        行为：详情明文在单次chat_reasoning中查找，缺失则追加并产出Reasoning；将临时_text替换为segments字节区间，校验4MiB思考预算。
    accept(&mut self, fragments: Vec<ProviderFragment>) -> Result<Vec<ProviderFragment>>
        行为：正文及思考更新哈希；工具调用累积id/name/arguments并校验4MiB参数预算；Chat在Finished前调用finish_chat_details；生成guard与扩展，guard含正文/思考SHA-256及工具id/name/规范JSON参数SHA-256，取走items按键序移动进envelope，扩展经check_metadata校验后产出Extension，再交原Finished。
replay_text(item: &Value, key: &str, text: &str) -> Option<String>
    行为：逐个读取[offset,length]字节区间，检查整数、溢出及UTF-8边界，拼合原生文本。
validate_native_fields(source:&Value,diagnostics:&SharedDecoderDiagnostics) -> Result<()>
    行为：要求对象，id/status/phase/call_id/name/encrypted_content/signature/data省略或取null时通过，其余值要求字符串；映射外的phase/status字符串触发报告，错误JSON类型返回ResponseInvalid。
copy_supported_native_fields(source:&Value,target:&mut Value,fields:&[&str])
    行为：调用copy_native_fields后，phase/status仅保留commentary/final_answer及in_progress/completed/incomplete，其他已知字段保持原值。
copy_native_fields(source: &Value, target: &mut Value, fields: &[&str])
    行为：按指定键复制已有值的原生字段，null按缺省处理。
replay_parts(item: &Value, key: &str, text: &str) -> Option<Vec<Value>>
    行为：解析parts对象键为usize并按数字升序排列，从segments还原文本；refusal生成refusal字段，output_text生成text与annotations=[]，其余保留type/text。
message_prefixes(messages: &[InferenceMessage], tools: &[InferenceToolDefinition]) -> (Vec<String>, String)
    行为：先以工具定义JSON的长度及字节更新SHA-256，再逐条记录当前前缀摘要。按四种领域消息的序列化字段直接构造JSON Value，省略顶层extension，保留type、媒体键data、空值、默认字段及工具参数内部的extension；以消息JSON长度及字节继续更新，返回每条消息之前的摘要及完整输入摘要。
take_extension(message: &mut InferenceMessage) -> Option<Arc<Map<String,Value>>>
    行为：从本次转换持有的四种领域消息中以Option::take移出扩展。
bind_sources<T>(messages: &mut [ApiMessage<T>], index: usize, guard: Value, reasoning: Option<String>, prefix: &str)
    行为：对本次新增的每项设置source_index；仅首项持有source_guard、source_prefix和source_reasoning。
message_guard(message: &InferenceMessage) -> Value
    行为：正文及思考分别计算SHA-256，缺失值采用空字符串；assistant调用保留id/name并对JSON参数计算SHA-256，形成content/reasoning/calls对象。
selected_chat_reasoning(delta: &Map<String, Value>) -> Result<Option<(&'static str, &str)>>
    行为：按reasoning_content、reasoning、reasoning_text顺序选择首个长度大于零的字符串；各字段允许省略及null，其余提供值要求字符串；原生捕获与通用解码共用选择规则。

ApiFormat：格式，私有枚举
    ChatCompletions | Messages | Responses | GenerateContent | Converse | PiMessages
    as_str(&self) -> &str--chat_completions/messages/responses/generate_content/converse/pi_messages
normalize(request: &mut DomainRequest) -> Result<()>
    行为：校验通用参数、消息、工具定义、工具关联及媒体；正文、思考和调用均空的assistant在extension为含字段的对象时保留，None或空对象返回错误；opaque载荷原样交给厂商边界。目标具体handler须恢复并验证真实原生内容，空消息携带错误来源或其他用途的扩展时校验失败。
Vendor：厂商，私有枚举
    OpenAi | Anthropic | DeepSeek | OpenRouter | Azure | Codex | Google | Vertex | Bedrock | Mistral | Pi
    supports(&self, format: ApiFormat) -> bool--原九种及Azure/Responses、Codex/Responses、Google/GenerateContent、Vertex/GenerateContent、Bedrock/Converse、Mistral/ChatCompletions、Pi/PiMessages
ApiRequest：具体格式请求，私有枚举
    ChatCompletions(ChatCompletionsRequest)
    Messages(MessagesRequest)
    Responses(ResponsesRequest)
    GenerateContent(GoogleGenerateContentRequest)
    Converse(ConverseRequest)
    PiMessages(PiMessagesRequest)
ApiMessage<T>：具体API消息及透明序列化的扩展包装
    message: T--serde flatten仅序列化标准消息
    extension: Option<Arc<Map<String,Value>>>--serde skip
    source_index: usize--serde skip，原始领域消息索引
    source_guard: Option<Value>--serde skip，原始内容校验
    source_prefix: String--serde skip，原始领域前缀摘要
    source_reasoning: Option<String>--serde skip，单次转换材料
    new(message: T, extension: Option<Arc<Map<String,Value>>>) -> Self
ChatCompletionsRequest / MessagesRequest / ResponsesRequest：插件自有具体格式结构体
    replay_prefix: String--三种请求均serde skip，工具定义及完整输入上下文摘要
    session_identity: String--三种请求均serde skip，缓存身份唯一来源
    session_extension: Option<String>--三种请求均serde skip，仅来源匹配后value，value仅供插件内部使用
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
            完成第二层公共结构映射：消息、工具及公共参数转换为对应的具体API格式结构；厂商特化规则留给第三层；
            Chat、Messages和Responses调用take_extension转移扩展。Responses同一assistant拆出正文和多条调用时各项共享同一个只读扩展；response_input按连续source_index分组，从组首读取扩展和校验材料。
            reasoning-only assistant是合法领域输入：reasoning长度大于零、content缺失或为空、tool_calls为空，通用准入和通用Responses转换均接受该形态；
            通用格式结构保留该assistant项，reasoning独立于正文和工具字段；下一层有类型的厂商handler决定投影，专有reasoning item仅按真实原生布局恢复；
            第二层结构仅供插件单次转换；第三层生成HTTP最终JSON，领域消息、Block和历史保持原值。
ChatMessage：第二层Chat消息，私有枚举
    Assistant(ChatAssistant)
    Other(serde_json::Value)--公共格式的system/user/tool项
ChatAssistant：私有有类型值
    role: &'static str--assistant
    content: Option<String>
    reasoning_content: Option<String>--公共映射保留；具体厂商在第三层决定发送或省略
    reasoning: Option<String>--原生Chat还原所选字段
    reasoning_text: Option<String>--原生Chat还原所选第三种字段
    reasoning_opaque: Option<String>--具体Chat边界的原生字段
    reasoning_details: Vec<Value>--具体Chat边界的原生详情
    tool_calls: Vec<serde_json::Value>
MessagesMessage：第二层Messages消息，私有枚举
    Assistant(MessagesAssistant)
    Other(serde_json::Value)
MessagesAssistant：私有有类型值
    role: &'static str--assistant
    content: Vec<serde_json::Value>--文本或tool_use块
    reasoning: Option<String>--只供第三层能力判断，签名thinking块仅从原生扩展恢复
ResponsesInput：第二层Responses输入，私有枚举
    Item(serde_json::Value)--已完成公共映射的消息或函数调用项
    ReasoningOnly { reasoning: String, content: Option<String> }--保留消息身份及缺失/空正文
ResponsesHttpRequest<'a>：第三层Responses HTTP序列化值
    request: &'a ResponsesRequest--flatten公共字段，公共input由原生输入投影替代
    input: Vec<serde_json::Value>--由明确的厂商handler生成最终输入项
    行为：通用ResponsesRequest持有Vec<ApiMessage<ResponsesInput>>，具体厂商process从标准message构造HTTP输入，扩展保持原样直到此边界。
OpenAi<T> / Anthropic<T> / DeepSeek<T> / OpenRouter<T>：第三层具体厂商handler
    T：仅取具体结构体ChatCompletionsRequest、MessagesRequest或ResponsesRequest；ApiRequest枚举变体仅供分派。
    process(&self, request: T) -> Result<ProviderHttpRequest, InferenceError>
        行为：
            OpenAi<ChatCompletionsRequest>、OpenAi<ResponsesRequest>、Anthropic<MessagesRequest>、DeepSeek<ChatCompletionsRequest>、DeepSeek<MessagesRequest>、DeepSeek<ResponsesRequest>、OpenRouter<ChatCompletionsRequest>、OpenRouter<ResponsesRequest>、OpenRouter<MessagesRequest>实现process；
            以有类型字段处理厂商选项、鉴权和端点，附上同一组合选择的响应解码器；消息可表达性差异在此第三层处理。
            九种handler各自选定同厂商同格式的NativeDecoder枚举变体，ReplaySource绑定明确provider/API/model/scope/prefix。
            三种Responses handler调用response_input，来源匹配时还原原生项；纯思考且缺少可用原生布局时返回InvalidParameters。
            仅在组合支持独立历史reasoning时发送该字段；含正文或工具调用的assistant始终保留并转换相应内容。
            三种Chat先调用restore_chat_message；OpenAi<ChatCompletionsRequest>对reasoning-only返回InvalidParameters，正常assistant在还原详情为空且opaque、reasoning及reasoning_text均缺省时省略reasoning_content；DeepSeek Chat保留已还原reasoning/reasoning_text，其余按thinking选项决定独立reasoning_content；OpenRouter Chat保留字段并附x-session-id。
            三种Messages调用restore_anthropic_message还原来源匹配的原生块，纯思考需有效thinking签名，通过后合并相邻assistant块。
            reasoning-only按显式厂商与API组合判定，URL和模型名仅作请求参数。
            OpenAI Chat/Responses仅对session_identity计算cache_key，写入prompt_cache_key并调用bind_openai_cache设置session_id/x-client-request-id；Chat写reasoning_effort，Responses写reasoning.effort/summary=auto及include=[reasoning.encrypted_content]。
            OpenAI路由thinking=enabled时采用显式effort或默认medium，disabled采用none；effort支持none/minimal/low/medium/high/xhigh。
            Anthropic Messages在末个system块、末个工具定义、最后user消息末块写入cache_control.type=ephemeral。
            Anthropic Messages按AnthropicOptions发送thinking及output_config；Enabled预算固定1024、display=summarized，本次max_tokens<=1024返回InvalidParameters；Disabled仅发送type=disabled；Adaptive发送type=adaptive、display=summarized，effort仅在显式adaptive下接受low/medium/high/max。
            OpenRouter Responses使用同格式response_input，选定OpenRouterResponses原生解码器，以bearer发送/responses，写prompt_cache_key和x-session-id；OpenRouter Messages调用restore_anthropic_message、合并相邻assistant，设置与Anthropic相同缓存块，以x-api-key及anthropic-version发送/messages并附x-session-id，选定OpenRouterMessages原生解码器。两者ReplaySource.provider均为openrouter。
    OpenAi<ResponsesRequest>::consume_event(kind: &str, value: &Value) -> Result<bool>
        行为：response.metadata要求metadata对象及长度大于零的response_id，校验成功返回true；error和response.failed从顶层或嵌套error对象提取code/message形成ProviderError，details保存可用provider_code/provider_type/request_id。顶层error事件的type仅为事件类型，provider_type取嵌套错误类型；请求关联优先错误对象再事件顶层。优先按provider_code，缺失才按provider_type匹配server_is_overloaded、slow_down、rate_limit_exceeded、server_error、temporarily_unavailable、upstream_error、stream_read_error，命中生成retryable=true，否则false。交HTTP边界脱敏，其余事件返回false。
response_input(request: &ResponsesRequest, source: &ReplaySource) -> Result<Vec<Value>>
    行为：按source_index分组，来源及guard匹配时按items区间还原message/reasoning/function_call；message优先还原content_parts，reasoning分别还原summary_parts及reasoning_parts，保留part原始类型和数字索引顺序；原生布局有效且含有原生项则使用还原项，其余按公共消息投影。公共assistant正文项补type=message、status=completed、msg_margatroid_<index>及annotations=[]；纯思考还原失败时返回InvalidParameters。
restore_anthropic_message(message: &mut ApiMessage<MessagesMessage>, source: &ReplaySource) -> Result<()>
    行为：仅处理assistant；来源有差异时则保留公共正文及工具，纯思考返回InvalidParameters；匹配时按items顺序还原text/thinking/redacted_thinking/tool_use，校验区间、实际signature及工具关联，失败返回InvalidParameters。
restore_chat_message(message: &mut ApiMessage<ChatMessage>, source: &ReplaySource) -> Result<()>
    行为：仅处理assistant；来源和guard匹配时查找type=chat的item，按segments从单份reasoning还原text/summary详情，保留encrypted data及id/format/index/signature，再还原opaque和原reasoning字段选择；来源有差异时保持公共值，详情或区间校验失败时返回InvalidParameters。
cache_key(session: Option<&str>) -> Option<String>
    行为：对完整字符串计算SHA-256小写64位十六进制摘要，None保持None。
bind_openai_cache(request: &mut ProviderHttpRequest, key: Option<&str>) -> Result<()>
    行为：Some摘要写入session_id及x-client-request-id请求头。
OpenAiChatOptions：具体Chat厂商字段，私有Serialize结构
    prompt_cache_key: Option<String>
    reasoning_effort: Option<String>
ResponsesOptions：具体Responses厂商字段，私有Serialize结构
    prompt_cache_key: Option<String>
    reasoning: Option<ResponseReasoningOptions>
ResponseReasoningOptions
    effort: String
    summary: &'static str
AnthropicOptions
    thinking: Option<AnthropicThinking>
    output_config: Option<AnthropicOutputConfig>
AnthropicThinking：以type标记序列化
    Enabled { budget_tokens: u32, display: &'static str }
    Disabled
    Adaptive { display: &'static str }
AnthropicOutputConfig
    effort: String
OpenRouterOptions
    reasoning: Option<RouterReasoning>
RouterReasoning
    enabled: Option<bool>--仅显式thinking生成
    effort: Option<String>--none/minimal/low/medium/high/xhigh，可独立配置
    约束：OpenAI与OpenRouter的disabled搭配none以外的显式effort返回InvalidModelRoute；adaptive仅Anthropic Messages接受；DeepSeek Chat enabled要求high/max；其余组合提供thinking/effort返回InvalidModelRoute。
VendorRequest<'a,T,O>：私有Serialize组合
    request: &'a T--flatten具体格式字段
    options: &'a O--flatten具体厂商字段
Transport
    base_url: Url
    api_key: String
    reasoning_scope: String--路由thinking/effort的Debug字符串组合
    scope(&self) -> String
        行为：对base_url、api_key、reasoning_scope依次加入字节长度前缀及字节，返回SHA-256小写十六进制摘要。
    prepare<T: Serialize>(&self, request: &T, suffix: &str, messages_auth: bool, decoder: ProviderDecoder) -> Result<ProviderHttpRequest>
        行为：拼接端点及suffix；Messages鉴权设置x-api-key与anthropic-version=2023-06-01，其余设置bearer；附JSON及SSE头并序列化有类型请求，交付所选decoder。
ApiAdapter：显式组合分派，私有枚举
    OpenAiChat(OpenAi<ChatCompletionsRequest>)
    OpenAiResponses(OpenAi<ResponsesRequest>)
    AnthropicMessages(Anthropic<MessagesRequest>)
    DeepSeekChat(DeepSeek<ChatCompletionsRequest>)
    DeepSeekMessages(DeepSeek<MessagesRequest>)
    DeepSeekResponses(DeepSeek<ResponsesRequest>)
    OpenRouterChat(OpenRouter<ChatCompletionsRequest>)
    OpenRouterResponses(OpenRouter<ResponsesRequest>)
    OpenRouterMessages(OpenRouter<MessagesRequest>)
    Azure(Azure<ResponsesRequest>)
    Codex(Codex<ResponsesRequest>)
    Google(Google<GoogleGenerateContentRequest>)
    Vertex(Vertex<GoogleGenerateContentRequest>)
    Bedrock(Bedrock<ConverseRequest>)
    Mistral(Mistral<ChatCompletionsRequest>)
    Pi(Pi<PiMessagesRequest>)
    encode(&self, request: DomainRequest) -> Result<ApiRequest, InferenceError>
        行为：仅按ApiFormat调用对应TryFrom<DomainRequest>，同一格式下各厂商共用公共转换结果；直接转换DomainRequest，省去携带厂商能力的EncodeInput，原始领域消息和持久历史保持原值。
    process_request(&self, request: ApiRequest) -> Result<ProviderHttpRequest, InferenceError>
        行为：配对ApiAdapter与具体ApiRequest，调用原有九种handler.process或新增七种handler.process_request；格式冲突时返回错误。
    约束：厂商差异仅由具体handler在有类型的字段上处理，省去通用VendorAdapter的JSON修补步骤；ApiRequest枚举变体仅供分派，泛型T取具体请求结构体。
ProviderRouteInput<'a>：具体厂商工厂输入
    base_url: &'a Url
    api_key: &'a str
    provider_config: Option<&'a Value>
    thinking: Option<&'a str>
    reasoning_effort: Option<&'a str>
build_adapter(vendor: Vendor, format: ApiFormat, route: ProviderRouteInput) -> Result<ApiAdapter>
    行为：先校验组合和api_key，矩阵外组合或含控制字符的api_key返回错误。新增七组合调用各具体new(route)并将配置错误归一InvalidModelRoute；原有九组合要求省略provider_config并提供长度大于零的api_key，再校验原有thinking/effort并构造具体handler及Transport。所有转换只创建本次owned材料。

-- 同一src目录的私有modules，lib.rs声明mod，沿用plugin到core的依赖方向
-- plugin/src/google.rs
GoogleCapabilities：Default全部false，deny_unknown_fields
    images/function_call_ids/multimodal_function_response/require_thought_signatures/thinking_budget/thinking_level/strict_tools: bool
GoogleThinking
    include_thoughts: bool--默认false
    budget_tokens: Option<i32>--至少-1
    level: Option<GoogleThinkingLevel>--Minimal/Low/Medium/High/Xhigh，wire大写
GoogleConfig：Default及deny_unknown_fields
    capabilities: GoogleCapabilities
    thinking: Option<GoogleThinking>
    tool_choice: Option<GoogleToolChoice>--Auto/None/Any/Validated，wire大写
    cached_content: Option<String>
VertexConfig：Default及deny_unknown_fields
    google: GoogleConfig
    auth: VertexAuth--ApiKey默认；AccessToken
    project/location/publisher: Option<String>--publisher默认google
    endpoint_scope: VertexEndpointScope--Project默认；Collection
GoogleGenerateContentRequest：camelCase序列化的具体请求
    contents: Vec<GoogleContent>--role及Vec<GooglePart>
    system_instruction: Option<GoogleSystemInstruction>--仅parts
    tools: Vec<GoogleTool>--function_declarations(name,description,parameters_json_schema)
    generation_config: GoogleGenerationConfig--temperature/max_output_tokens/top_p/stop_sequences及可选thinking_config
    tool_config: Option<GoogleToolConfig>--function_calling_config.mode
    cached_content: Option<String>
    model: String / sources: Vec<GoogleSource> / prefix: String / session_identity: String / session_extension: Option<String>--serde skip
    TryFrom<DomainRequest> -> Result<Self>
        行为：normalize后计算移除extension的工具及消息前缀；leading system进systemInstruction；user文本与inlineData、assistant的thought/text/functionCall、tool的functionResponse按调用名关联保留。记录assistant来源索引、guard、prefix与opaque extension供具体边界；中途system、工具关联缺失明确失败。工具Schema按schema位置递归转换const为enum。
GooglePart：text/thought/thought_signature/function_call/function_response/inline_data可选字段
GoogleFunctionCall：name:String,args:Value,id:Option<String>,native_wire_id:Option<String>--最后一项serde skip
GoogleFunctionResponse：name:String,response:GoogleFunctionOutput(Output{output}|Error{error}),id:Option<String>,parts:Vec<GoogleImagePart>
GoogleNativePart：Text{reasoning,start,len,signature} | Call{index,wire_id,signature} | Signature{signature}
GoogleNativeEnvelope：version/provider/api/model/scope/prefix/guard/parts；只存单份领域正文/思考的区间及原生元数据；scope绑定endpoint/auth/typedoptions/resourceprefix，作用域独立于session_extension
GoogleTransport
    base: Url / credential: String / bearer: bool / config: GoogleConfig
    provider: &'static str / api: &'static str / resource_prefix: String / scope: String
    prepare(&self, request: GoogleGenerateContentRequest, vertex: bool) -> Result<ProviderHttpRequest>
        行为：按显式能力校验图片、函数ID和签名；核对source与guard恢复原生parts，签名要求仅取自显式能力；恢复后native parts仍为空时返回错误，同源真实signature-only part保留。工具图片按multimodal_function_response进入functionResponse.parts或带函数名与原call_id标记的后续user内容。写入typed thinking/tool config/cached content，构造streamGenerateContent?alt=sse及x-goog-api-key或Bearer，选择Google或Vertex decoder。
Google<GoogleGenerateContentRequest> / Vertex<GoogleGenerateContentRequest>
    transport: GoogleTransport / request: PhantomData<GoogleGenerateContentRequest>
    new(route: ProviderRouteInput) -> Result<Self>
        行为：解析对应denyunknown配置并validate_config，提供route thinking/effort时报错，budget/level互斥且要求capability，VALIDATED要求strict_tools。Google使用显式base及models前缀；Vertex按明确project/collection组成resource_prefix，project要求project/location，collection要求省略两者；认证按显式模式使用有效credential，凭据获取和刷新由应用负责。
    process_request(&self, request: GoogleGenerateContentRequest) -> Result<ProviderHttpRequest>
        行为：分别委托transport.prepare(request,false/true)。
GoogleDecoder
    diagnostics: SharedDecoderDiagnostics
    buffer/data: Vec<u8> / bytes: usize / reason: Option<InferenceStopReason>
    provider/api/model/scope/prefix: String / content/reasoning: Sha256 / content_len/reasoning_len: usize
    parts: Vec<GoogleNativePart> / calls: Vec<InferenceToolCall> / ids: HashSet<String> / response_id: Option<String>
    push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>>
    finish(self) -> Result<Vec<ProviderFragment>>
        行为：有界SSE按candidate parts解码正文、thought、functionCall、签名、usage和finishReason；维护文本区间及原生call ID元数据；连续同类型跨事件片段按最后一个含内容的签名聚合，同事件独立签名块、signed到unsigned边界、跨事件出现两个值相异且均有内容的签名时保持分段；返回唯一累积器分片与opaque extension；映射外的响应/part字段报告数量，仅已知part形成扩展。增量函数参数仅触发报告，仅参数完整的调用进入工具执行流程。已知字段类型错误、枚举外结束值、签名校验失败、缺终态或截断明确失败。

-- plugin/src/bedrock.rs
ConverseRequest
    model: String / replay_prefix: String / session_identity: String--serde skip
    messages: Vec<ConverseMessage>--role、content及serde skip replay:Option<ReplayInput>
    system: Vec<ConverseContent>
    inference_config: InferenceConfig--max_tokens/temperature/top_p/stop_sequences
    tool_config: Option<ToolConfig>--tools[].toolSpec(name,description,inputSchema.json)
    TryFrom<DomainRequest> -> Result<Self>
        行为：normalize；只将leading system转独立system，user图片转原生ImageBlock，assistant工具转ToolUse，tool转user角色ToolResult及success/error状态，相邻工具结果合并；保留调用ID并验证1..64字母数字下划线连字符。空白正文、空user/tool、中途system失败。assistant reasoning只留于本次ReplayInput等待来源校验。
ConverseContent：Text(String) | Image(ImageBlock) | ToolUse(ToolUse) | ToolResult(ToolResult) | ReasoningContent(ReasoningContent) | CachePoint(CachePoint)
ReasoningContent：ReasoningText{text,signature:Option<String>} | RedactedContent(String)
ReplayInput：extension/guard/prefix/text/reasoning，本次转换owned材料
append_range(ranges:&mut Vec<[usize;2]>, start:usize, length:usize) -- Bedrock每个块内将连续的同类文本字节区间合并，否则追加新项。
ReplayBlock：kind/content_segments/reasoning_segments/signature/redacted/id，仅原生区间与元数据
BedrockConfig：region:String,auth:BedrockAuth,cache:Option<CachePolicy>，deny_unknown_fields
CachePolicy：system/tools/last_user:bool默认false,ttl:CacheTtl(Default默认|OneHour)，deny_unknown_fields
    apply(&self,request:&mut ConverseRequest) -> Result<()>
        行为：显式选中system/tools/last_user时，分别在末系统块、末工具定义、最后user内容追加typed CachePoint；选中目标缺失时失败。default省略ttl，1h发送ttl=1h。
CachePoint：kind:CachePointType(Default)--wire type=default；ttl:Option<CacheTtl>
ToolEntry：ToolSpec(ToolSpec) | CachePoint(CachePoint)，原生union
BedrockAuth：Bearer{token} | SigV4{access_key_id,secret_access_key,session_token:Option<String>}，type标记snake_case
Bedrock<ConverseRequest>
    base_url: Url / config: BedrockConfig / scope: String / request: PhantomData<ConverseRequest>
    new(route: ProviderRouteInput) -> Result<Self>
        行为：要求显式region/auth及空route.api_key，提供route thinking/effort或URL含userinfo/query/fragment时失败；校验credential长度大于零并按端点、region、规范序列化的cache配置及auth身份计算scope。
    process_request(&self, request: ConverseRequest) -> Result<ProviderHttpRequest>
        行为：来源、prefix、guard匹配后restore_blocks，区间完整覆盖正文/思考且工具关联齐备；缺同源reasoning明确失败。可选cache.apply后序列化typed请求并调用/model/{encoded-model}/converse-stream，Accept为application/vnd.amazon.eventstream；按auth用Bearer或sign_request签名，临时凭据附x-amz-security-token，选择BedrockDecoder。
sign_request(url,headers,body,region,access_key,secret,token,date) -> Result<()>
    行为：为POST规范化路径、排序查询及headers，计算body SHA256及日期/region/bedrock/aws4_request HMAC链，写host/x-amz-date/x-amz-content-sha256及AWS4-HMAC-SHA256 Authorization。
BedrockDecoder
    diagnostics: SharedDecoderDiagnostics / unsupported_blocks: HashSet<usize>
    report(&self,subject:&str)--向同一诊断缓冲提交有界行为说明
    source: ReplaySource / buffer: Vec<u8> / bytes: usize / started: bool / reason: Option<InferenceStopReason> / metadata: bool
    blocks: BTreeMap<usize,StreamBlock> / content/reasoning: String / usage: Option<InferenceUsage>
    push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>>
    finish(self) -> Result<Vec<ProviderFragment>>
        行为：任意chunk组装AWS帧，有界校验大端total/header长度及prelude CRC/message CRC；解析typed headers和JSON payload，按messageStart/contentBlockStart/Delta/Stop/messageStop/metadata顺序生成通用分片和源绑定扩展。映射外的帧message-type、content-type及事件报告后跳过；映射外的内容块start/delta按索引记录unsupported_blocks，stop移除，后续已知delta恢复为已知块；仅已知块参与原生扩展及终态判定。额外tool start/reasoning字段报告后只解析已知字段；delta有多种已知variant仍失败。异常、坏CRC、帧头解析失败、截断、缺stop/metadata、已知字段错误或枚举外结束值触发失败；签名/redacted与单份明文reasoning分开保存。

-- plugin/src/responses_providers.rs
AzureConfig：deployment:String,api_version:String,auth_mode:AzureAuth(ApiKey|BearerToken),endpoint_mode:AzureEndpoint(V1默认),developer_role:bool默认false；denyunknown
CodexConfig：account_id:String,transport:CodexTransport(Sse默认),supports_max_output_tokens:bool默认true,service_tier:Option<ServiceTier>,developer_role:bool默认true；denyunknown
ServiceTier：Auto|Default|Flex|Scale|Priority|Fast|Ultrafast
ResponsesTransport：base_url:Url,credential:String,scope:String
    new(route:&ProviderRouteInput,config:&impl Serialize) -> Result<Self>
        行为：验证显式HTTP prefix及credential；URL含userinfo/query/fragment、凭据为空或格式错误时失败；scope对端点、credential、thinking/effort与typed配置作长度前缀SHA256。
    source(provider,request:&ResponsesRequest) -> ReplaySource
        行为：绑定原始route.model及完整prefix；Azure deployment仅作为wire model。
Azure<ResponsesRequest> / Codex<ResponsesRequest>
    transport: ResponsesTransport / config: AzureConfig或CodexConfig / reasoning: Option<ReasoningOptions> / request: PhantomData<ResponsesRequest>
    new(route: ProviderRouteInput) -> Result<Self>
        行为：解析必需typed config；deployment/api_version/account_id长度要求1至256字节，含控制字符时报错；校验enabled/disabled及none/minimal/low/medium/high/xhigh/max effort，disabled冲突失败。
    process_request(&self, request: ResponsesRequest) -> Result<ProviderHttpRequest>
        行为：prepare_input先调用response_input按来源恢复原生项，可选system改developer及function_call status=completed。force_stateless_stream设置stream=true/store=false/include encrypted及max至少16。Azure替换wire model为deployment，使用api-key或Bearer发送完整prefix+/responses?api-version；Codex收到top_p或在max能力关闭时收到max均失败，以Bearer及chatgpt-account-id、originator、OpenAI-Beta发送prefix+/responses，附text.verbosity=low/tool_choice=auto/parallel_tool_calls=true及service_tier。稳定session_identity的SHA256用于prompt_cache_key及Codex session-id/x-client-request-id。分别选择AzureResponses/CodexResponses NativeDecoder，保留原生身份、phase/status和加密项。

-- plugin/src/mistral.rs
MistralConfig：prompt_mode:Option<PromptMode(Reasoning)>,reasoning_effort:Option<Effort(None|Low|Medium|High|Max)>,cache_retention:Option<CacheRetention(None|Short|Long)>,tool_choice:Option<ToolChoice>；denyunknown
Mistral<ChatCompletionsRequest>
    base:Url / key:String / config:MistralConfig / marker:PhantomData<ChatCompletionsRequest>
    new(route: ProviderRouteInput) -> Result<Self>
        行为：解析typed配置、校验Bearer credential；route thinking enabled/reasoning映射prompt_mode，disabled/off保持关闭，重复配置失败；route effort与config effort二选一。
    process_request(&self, request: ChatCompletionsRequest) -> Result<ProviderHttpRequest>
        行为：以IdMap可逆映射工具ID并从实际调用取得工具名；assistant正文/thinking转换为typed原生内容块，匹配Source后按区间恢复签名布局。工具失败加固定[tool error]前缀并保留原文空白，工具图片回到对应tool内容。WireRequest序列化model/messages/tools/stream/temperature/max_tokens/top_p/stop及typed选项，short/long缓存采用稳定session_identity的SHA256 prompt_cache_key与x-affinity，Bearer调用base+/v1/chat/completions并选择MistralDecoder。
Source：provider/api/model/scope/prefix: String
    new(provider,api,model,base,prefix) -> Self--scope先取base URL SHA256
    bind(&mut self,key:&str,config:&impl Serialize) -> Result<()>--scope/key/typed config tuple序列化后再SHA256绑定认证配置
    matches(&self,extension,guard,prefix) -> bool--校验version、provider/api/model/scope/prefix及内容摘要
    envelope(&self,content,reasoning,calls) -> Map<String,Value>--创建version=1来源及领域message_guard；明文仅用于计算摘要
RawSse：Mistral/Pi私有共用的有界SSE字节缓冲
    pending:Vec<u8> / data:Vec<String> / total:usize / after_cr:bool / seen_line:bool
    push(&mut self,chunk:&[u8],eof:bool) -> Result<Vec<Value>>--按CR/LF及空行组装多行data，首行允许BOM，忽略[DONE]，解码JSON交具体协议
MistralDecoder
    diagnostics: SharedDecoderDiagnostics
    sse:RawSse / source:Source / content/reasoning:String / parts:Vec<Value>
    calls:BTreeMap<usize,StreamCall> / finished:bool / response_id:Option<String>
    push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>>
    finish(self) -> Result<Vec<ProviderFragment>>
        行为：仅有type而缺少choices的映射外事件报告后跳过，error仍失败；映射外的字符串内容类型报告后继续，缺失/错误类型判别符失败。解析已知text/thinking/tool_calls增量，严格校验JSON参数及ID关联，映射finish_reason与usage，捕获已知内容的签名及区间扩展；EOF须已有合法finish_reason，仅收到[DONE]时失败。

-- plugin/src/pi.rs
PiConfig：reasoning:Option<Reasoning(Minimal|Low|Medium|High|Xhigh|Max)>,cache_retention:Option<CacheRetention>,tool_choice:Option<ToolChoice>,debug:bool默认false；denyunknown
PiMessagesRequest
    model:String / context:TranscriptContext{messages:Vec<TranscriptMessage>} / options:Options / replay_prefix:String / session_identity:String--最后两项serde skip
    TryFrom<DomainRequest> -> Result<Self>
        行为：normalize后检查top_p/stop，提供任一参数时失败；将system/user/assistant/tool映射到独立Transcript Message，工具定义放首system.toolsAdded，必要时创建空内容system承载tools。assistant以typed Text/Thinking/ToolCall及初始metadata表达，timestamp=0，usage初值0；工具结果按真实调用找名称，failed进入isError，媒体使用原生image。Options携带temperature/maxTokens；session_identity以serde skip交具体Pi处理器生成SHA256 sessionId。
TranscriptMessage：wire:Message(flatten),extension/guard/prefix(serde skip)
Message：System{content,tools_added,tools_removed,timestamp} | User{content,timestamp} | Assistant{content:Vec<AssistantPart>,metadata:AssistantMetadata} | ToolResult{tool_call_id,tool_name,content,is_error,timestamp}
AssistantPart：Text{text,text_signature} | Thinking{thinking,thinking_signature,redacted} | ToolCall{PiToolCall}
AssistantMetadata：api/provider/model/usage/stop_reason/timestamp及response_id/response_model/provider_thinking_level/diagnostics
append_text在Pi的单个Block内合并尾端连续的offset/length，输出仍逐片交付。
NativeBlock：Text{segments,signature} | Thinking{segments,signature,redacted} | Tool{index,signature,namespace}；仅区间与原生元数据
Pi<PiMessagesRequest>
    base:Url / key:String / config:PiConfig / marker:PhantomData<PiMessagesRequest>
    new(route: ProviderRouteInput) -> Result<Self>
        行为：解析typed配置及Bearer credential，提供route thinking时失败，route effort映射reasoning，与config重复时失败。
    process_request(&self, request: PiMessagesRequest) -> Result<ProviderHttpRequest>
        行为：核对Source、guard及prefix后恢复blocks与metadata；区间完整覆盖领域正文/思考并校验调用索引。纯redacted空thinking要求同源、含内容的signature且redacted=true；错源或其他用途的opaque的空assistant明确失败。将typed配置写options，POST base+/messages，debug=true附debug=1，选择PiDecoder。
PiDecoder：RawSse、Source、model/started/terminal、blocks、content/reasoning及calls
    diagnostics: SharedDecoderDiagnostics
    BlockKind: Unsupported | Text | Thinking | Tool
    report(&self,subject:&str)--向同一诊断缓冲提交有界行为说明
    push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>>
    finish(self) -> Result<Vec<ProviderFragment>>
        行为：先识别自有start/text_*/thinking_*/toolcall_*/done/error事件；映射外事件报告后跳过，其中_start带合法contentIndex且为下一索引时创建Unsupported占位，对应_end只闭合该占位；已知事件关联Unsupported块时仅报告。原生blocks及终态判定只使用已知块。已知toolCall与rewrite响应的额外字段报告后仅解析支持字段，历史/输入反序列化仍严格。按已知事件解析typed块与metadata，工具参数及索引严格校验，沿唯一ProviderFragment通道交付文本、工具、usage、标准终态及opaque扩展；done保留usage、responseId/responseModel/providerThinkingLevel及rewrite诊断，error按aborted映射Cancelled、error映射ResponseInvalid，metadata仅在成功路径保存；EOF要求done或明确error，仅收到[DONE]时失败。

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
    stop_stream: Arc<dyn Fn() + Send + Sync>--本次StreamGate关闭函数，仅持Weak，由inference_plugin构造
    source_alive: Arc<AtomicBool>--本次生成租约，构造为true，正常完成时已入队full保持有效
    task: Arc<InferenceTaskState>--共享启动状态、Mutex<Option<JoinHandle<()>>>及完成通知
    attach_task(&self, task: JoinHandle<()>) -> Result<(), InferenceError>
        行为：
            只允许启动交接一次，交接前is_finished始终为false；
            启动失败显式记录失败完成，与真实运行任务退出分开标记。
    is_finished(&self) -> bool
        行为：
            区分待启动、运行中、启动失败和真实join完成，slot为None时仍按共享任务状态判定。
    source_lease(&self) -> Arc<AtomicBool>
        行为：返回同一生成的租约，plugin的stream及writer共享；普通cancel保留租约，来源退休由retire_source单独执行。
    wait_finished(&self) -> Future<Output = Result<(), InferenceError>>
        行为：
            Agent退出流程等待真实监督任务结束或明确启动失败，await前释放锁，其他读者在句柄移出后仍按共享完成状态等待。
    retire_source(&self)
        行为：将source_alive置false，Agent关闭或实际来源替换时调用，使旧实例已入队帧失效；实际取消和清理单独执行。
    cancel(&self)
        行为：
            同步调用stop_stream冻结接受门并触发cancel，监督任务继续执行清理；保留source_alive，使正常回合中止仍可交付一次同generation终态full。
            回合中止仅对handle.turn==Some(被中止turn)调用；其他回合start/finish/abort时自由推理保持运行。Agent关闭及调用者取消仍取消并等待真实收口。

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
    api_key: String--仅供路由执行，日志和对外投影均省略此字段
    context_window_tokens: u64
    thinking: Option<String>
    reasoning_effort: Option<String>
    provider_config: Option<serde_json::Value>--原样传递的配置，仅具体厂商工厂解释，PublicModelInfo省略此字段

DomainRequest：拥有所有权的领域输入，通用内容与原样传递的扩展分离
    messages: Vec<InferenceMessage>
    tools: Vec<InferenceToolDefinition>
    config: InferenceParameters--编码前model替换为上游模型名
    session_identity: String--实际Agent稳定身份，与运行实例和可变状态独立
    session_extension: Option<String>--实际Agent持久会话envelope原样快照，仅插件解释
    约束：共享请求仅此一份；provider、api_type、URL、密钥和HTTP材料留在路由与传输侧，Entity、turn、执行句柄和channel留在执行侧。

InferenceMessage：第一层推理领域消息，公开枚举；由AgentMessage经Execution映射，四个变体均带可选extension对象，通用转换保留原始扩展
    System { content: String, extension: Option<Map<String,Value>> }
    User { content: String, images: Vec<InferenceImage>, extension: Option<Map<String,Value>> }--JSON字段名仅用data，images为Rust字段名
    Assistant { reasoning: Option<String>, content: Option<String>, tool_calls: Vec<InferenceToolCall>, extension: Option<Map<String,Value>> }--允许reasoning-only；本类型仅接受system/user/assistant/tool四类领域推理消息
        行为：原始reasoning只保存一份；换厂商、换API格式时从同一原始消息重新转换，请求投影期间领域值和持久历史保持原样。
    Tool { call_id: String, content: String, images: Vec<InferenceImage>, failed: bool, extension: Option<Map<String,Value>> }--JSON字段名为data

InferenceToolDefinition：本次工具定义--name、description、input_schema
InferenceToolCall：模型调用--id、name、arguments
InferenceImage：图片--media_type、标准base64 data
InferenceUsage：用量--input_tokens、output_tokens、可选cache_hit_tokens

InferenceResponse：成功响应，通用语义与原样传递的消息/会话扩展分别持有
    reasoning: Option<String>--可读思考唯一副本，签名和回放复用该副本
    content: Option<String>
    tool_calls: Vec<InferenceToolCall>
    usage: Option<InferenceUsage>
    stop_reason: InferenceStopReason
    extension: Option<Map<String,Value>>
    session_extension: Option<String>--None保持现值，Some字符串为厂商value，插件加来源envelope后提交Agent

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
    RequestFailed | RequestBodyTooLarge | ResponseStatus | ProviderError | ResponseInvalid | ResponseIncomplete | ResponseTooLarge
    Timeout | Cancelled | ReplyClosed | TaskPanicked | CleanupFailed
```

# 持有关系

```text
World
├── InputPreparation: Resource → compact_input
├── ModelRoutes: Resource
└── Agent Entity
    ├── Agent（agent_core）
    ├── ActiveInference（inference_core）
    │   └── Option<InferenceHandle>
    └── Tools（tool_resource_core）

supervise_inference
├── read_provider
│   ├── ProviderHttpRequest
│   │   └── ProviderDecoder（NativeDecoder / GoogleDecoder / BedrockDecoder / MistralDecoder / PiDecoder）
│   └── mpsc::Sender<ProviderFragment>
├── receive_stream
│   ├── mpsc::Receiver<ProviderFragment>
│   └── StreamGate
│       └── ResponseAccumulator
├── 已接受分片的前端发送出口
└── 原请求oneshot回复端
```
