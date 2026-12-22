# 伪代码格式

```text
板块使用一级标题；类型、函数使用二级标题。
列出公开字段、签名与直接行为，不展开领域执行流程。
不写Rust Attribute；持有关系使用树形图。
```

# 板块格式

```text
# lib         src/lib.rs  协议公开入口
# types pub   src/types.rs；src/lib.rs  网络信封、DTO及消息元数据和值校验
# error       src/error.rs  网络错误类型
# 中止与任务查询契约   src/types.rs  中止、回合及任务消息的协议字段
```

# lib

## 函数

公开：
```text
parse_client_message(text: &str) -> Result<ClientMessage, ProtocolError>
    行为：反序列化JSON，校验type、请求id、message对象、字段形状；不设置网络信封字节上限；拒绝未知type及已删除旧字段，不负责领域受理。

encode_server_message(message: &ServerMessage) -> Result<String, ProtocolError>
    行为：按具体variant序列化顶层字段；校验成功/失败互斥、必需结果；不限制序列化后信封字节数；sync不生成请求id。Agent操作按AgentOperationResultKind编码，data直接承载结果。推理chunk的turn必有且可空，None自由调用为null，full保留同一可选关联。

valid_request_id(id: &str) -> bool
    行为：检查非空白、无控制字符及512字节上限。

validate_server_value(value: &serde_json::Value) -> Result<(), ProtocolError>
    行为：检查服务端严格wire type、回执成功/失败互斥、查询载荷、分页游标presence、nullable字段、记录顺序及完整消息序号关联。注册成功client包含合法name与webui标签，连接身份使用资源记录。
        agent.usage.res及agent.usage.sync要求合法address。失败响应要求error，禁止出现revision和usage；成功响应和同步要求完整usage及revision。revision为0时五项计数必须全零，否则为不超过i64::MAX的真实正序号，协议层只校验范围。
        服务端完整记录及分页不套用客户端参数的深度/节点预算，避免内部组合的Block上下文或多条审计聚合阻塞记录同步；具体wire形状及内部消息字段校验保持执行。
        诊断details/context按日志报告处理，不按内部AgentMessage递归解释原错误快照。
        agent.ui.res成功必须出现可空ui，失败省略ui并提供error；agent.ui.sync始终出现ui及error，error非空时ui为null。

validate_value / validate_internal_message_fields / require_fields
    行为：validate_value仅对客户端参数检查递归预算及媒体；validate_internal_message_fields检查已删除旧消息字段及真实正sequence，require_fields检查必有字段；不推断领域权限或实例受理。

validate_ui_bundle(value: &AgentUiBundleDto) -> Result<(), ProtocolError>
    行为：校验sha256内容摘要格式、entry=index.html、files路径唯一且升序、相对路径段、媒体类型及标准base64；不设置完整网络信封字节上限。

logical_name / validate_path / validate_target / validate_address / validate_image
    行为：检查纯网络值形状、绝对节点路径及文件资源路径和标准媒体编码；Workspace/Agent类型由DTO在World验证，不从地址kind猜测，不依赖领域core。
```

# types pub

## 类型

公开：
```text
AddressDto = String
AgentCreatorDto { address: AddressDto, task_id: String }
    行为：address仅Workspace或Agent地址，task_id为真实公开任务标识；字段严格拒绝未知值及内部execution_id替代，不从名称或路径推断创建关系。
ModelConfigUpdateDto { content: String }--无路径参数；UTF-8最多1MiB
    行为：model.config.res成功必有content，失败省略；sync必有content/error且不带id，可选值均nullable，content为文本时error必须为null；update.result只有success/error，沿原请求id关联。

ClientMessage：请求入站枚举，每个variant均为type、id和message信封
    ConnectionRegister { id: String, message: RegisterConnectionDto }
    ModelConfigReq { id: String, message: EmptyDto }
    ModelConfigUpdate { id: String, message: ModelConfigUpdateDto }
    ResourceReq { id: String, message: ResourceQueryDto }
    WorkspaceReq { id: String, message: EmptyDto }
    WorkspaceCreate { id:String,message:WorkspaceCreateDto }
    WorkspaceDelete { id:String,message:WorkspaceTargetDto }
    WorkspaceRename { id: String, message: WorkspaceRenameDto }
    AgentStart { id: String, message: AgentStartInputDto }
    AgentStop { id: String, message: AgentTargetDto }
    AgentArchive { id: String, message: AgentArchiveInputDto }
    AgentRename { id: String, message: AgentRenameDto }
    AgentReq { id: String, message: EmptyDto }
    AgentUiReq { id: String, message: AgentTargetDto }
    AgentTurnReq { id: String, message: AgentTargetDto }
    AgentTurnAbort { id: String, message: AgentTurnAbortDto }
    AgentTaskReq { id: String, message: AgentTargetDto }
    AgentUsageReq { id: String, message: AgentTargetDto }--agent.usage.req，校验目标地址
    AgentHistoryReq { id: String, message: AgentRecordsQueryDto }
    AgentLogReq { id: String, message: AgentRecordsQueryDto }
    AgentMclReq { id: String, message: AgentRecordsQueryDto }
    AgentMessageSend { id: String, message: AgentMessagesDto }
    AgentEvaluate { id: String, message: AgentEvaluateDto }
    AgentConfigGet { id: String, message: AgentTargetDto }
    AgentConfigSet { id: String, message: AgentConfigSetDto }
    AgentConfigDelete { id: String, message: AgentConfigDeleteDto }
    AgentConfigRead { id: String, message: AgentTargetDto }
    AgentConfigUpdate { id: String, message: AgentConfigUpdateDto }
    AgentWrapperSet { id: String, message: AgentWrapperSetDto }
    AgentModelSet { id: String, message: AgentModelSetDto }
    AgentBlockCreate { id: String, message: AgentBlockCreateDto }
    AgentBlockSet { id: String, message: AgentBlockMessagesDto }
    AgentBlockAppend { id: String, message: AgentBlockMessagesDto }
    AgentBlockRead { id: String, message: AgentBlockDto }
    AgentBlockEdit { id: String, message: AgentBlockEditDto }
    AgentBlockSnapshot { id: String, message: AgentBlockDto }
    AgentBlockSnapshots { id: String, message: AgentBlockDto }
    AgentBlockRestore { id: String, message: AgentBlockRestoreDto }
    AgentTurnStart { id: String, message: AgentTargetDto }
    AgentTurnFinish { id: String, message: AgentTurnAbortDto }
    AgentWake { id: String, message: AgentTargetDto }
    AgentToolImport { id: String, message: AgentToolImportDto }
    AgentToolCall { id: String, message: AgentToolCallDto }

ServerMessage：响应及同步出站枚举，type之外的字段位于顶层，不包message
    ConnectionRegisterResult { id: String, success: bool, client: Option<ClientInfoDto>, error: Option<ProtocolErrorDto> }
    ModelConfigRes { id: String, success: bool, content: Option<String>, error: Option<ProtocolErrorDto> }
    ModelConfigSync { content: Option<String>, error: Option<ProtocolErrorDto> }
    ModelConfigUpdateResult { id: String, success: bool, error: Option<ProtocolErrorDto> }
    ResourceRes { id: String, success: bool, resources: Option<Vec<ResourceInfoDto>>, error: Option<ProtocolErrorDto> }
    WorkspaceRes { id: String, success: bool, workspaces: Option<Vec<WorkspaceInfoDto>>, error: Option<ProtocolErrorDto> }
    WorkspaceSync { workspaces: Vec<WorkspaceInfoDto> }
    WorkspaceCreateResult { id:String,success:bool,error:Option<ProtocolErrorDto> }
    WorkspaceDeleteResult { id:String,success:bool,error:Option<ProtocolErrorDto> }
    WorkspaceRenameResult { id: String, success: bool, error: Option<ProtocolErrorDto> }
    AgentRenameResult { id: String, success: bool, error: Option<ProtocolErrorDto> }
    AgentStartResult { id: String, success: bool, error: Option<ProtocolErrorDto> }
    AgentStopResult { id: String, success: bool, error: Option<ProtocolErrorDto> }
    AgentArchiveResult { id: String, success: bool, error: Option<ProtocolErrorDto> }
    AgentRes { id: String, success: bool, agents: Option<Vec<AgentStateDto>>, error: Option<ProtocolErrorDto> }
    AgentSync { agents: Vec<AgentStateDto> }
    AgentUiRes { id: String, success: bool, address: AddressDto, ui: Option<AgentUiBundleDto>, error: Option<ProtocolErrorDto> }
    AgentUiSync { address: AddressDto, ui: Option<AgentUiBundleDto>, error: Option<ProtocolErrorDto> }
    AgentTurnRes { id: String, success: bool, state: Option<AgentTurnStateDto>, error: Option<ProtocolErrorDto> }
    AgentTurnSync { address: AddressDto, turn: Option<String> }
    AgentTurnAbortResult { id: String, success: bool, error: Option<ProtocolErrorDto> }
    AgentTaskRes { id: String, success: bool, address: AddressDto, tasks: Option<Vec<AgentTaskDto>>, error: Option<ProtocolErrorDto> }
    AgentTaskSync { address: AddressDto, tasks: Vec<AgentTaskDto> }
    AgentUsageRes { id: String, success: bool, address: String, revision: Option<u64>, usage: Option<AgentTokenUsageDto>, error: Option<ProtocolErrorDto> }
    AgentUsageSync { address: String, revision: u64, usage: AgentTokenUsageDto }
    AgentHistoryRes { id: String, success: bool, address: AddressDto, records: Option<Vec<HistoryMessageDto>>, next_before_sequence: Option<u64>, next_after_sequence: Option<u64>, error: Option<ProtocolErrorDto> }
    AgentLogRes { id: String, success: bool, address: AddressDto, records: Option<Vec<AgentLogRecordDto>>, next_before_sequence: Option<u64>, next_after_sequence: Option<u64>, error: Option<ProtocolErrorDto> }
    AgentLogSync { address: AddressDto, records: Vec<AgentLogRecordDto> }
    AgentMclRes { id: String, success: bool, address: AddressDto, records: Option<Vec<AgentMclRecordDto>>, next_before_sequence: Option<u64>, next_after_sequence: Option<u64>, error: Option<ProtocolErrorDto> }
    AgentMclSync { address: AddressDto, records: Vec<AgentMclRecordDto> }
    AgentMessageChunkSync { address: AddressDto, turn: Option<String>, tag: Option<serde_json::Value>, generation: String, sequence: u64, content: String, reasoning: String }
    AgentMessageFullSync { address: AddressDto, turn: Option<String>, tag: Option<serde_json::Value>, generation: Option<String>, history_sequence: Option<u64>, message: AgentMessageDto, error: Option<ProtocolErrorDto> }
    AgentOperationResult(AgentOperationResultDto)

    id(&self) -> Option<&str>
        行为：result/res返回原请求id，全部sync返回None。
    impl Serialize
        行为：转换私有ServerWire为JSON，成功分页补齐必有nullable游标，然后validate_server_value再序列化；失败分支省略全部成功字段。
    impl Deserialize
        行为：先读取JSON并validate_server_value，再反序列化严格ServerWire转换为公开variant，不接受旧type或额外字段。
    行为：
        agent.start的成功是Driver工具调用成功返回，不代表任务结束或Agent已ready；stop须等待实际任务清理，archive须等待目录及数据库完成。
        command result始终回复原id；状态类成功仅success=true，失败success=false及error，不重复状态或目标
        连接注册成功必须提供client；AgentOperationResult成功必须提供data，无值时为true；失败省略成功载荷
        res成功提供对应集合或state，合法空集合仍返回；失败不提供集合/state/分页游标，不能用空数组冒充失败
        query成功的分页游标必须出现，无下一页时为null；失败时字段省略，Option字段序列化受success分支约束
        sync不带请求id；完整状态与新增记录使用不同variant，不保留BackendStateDto、state.*、log.sync或旧别名
```

```text
ServerWire：私有serde中间枚举，与ServerMessage同一variant及字段，一对一From转换；只用于严格信封序列化，不是另一份业务状态
ClientMessage.id(&self) -> &str
    行为：返回该请求的id，不生成或改写。
EmptyDto：空结构体
RegisterConnectionDto
    client_type: String--当前仅webui
    name: Option<String>
ClientInfoDto
    name: String
    client_type: String--当前webui标签
ResourceQueryDto
    resource_type: Option<String>--wire名type，仅driver/tool/message/wrapper
    scope: Option<String>
    name: Option<String>
    行为：省略不限，提供时精确匹配并以AND组合；显式null、空串、非法资源段及scoope等未知字段拒绝，不读取脚本配置，不创建sync。
ResourceInfoDto
    address: String--原type:scope/name:tag资源标识，字段须一致
    resource_type: String--wire名type
    scope: String
    name: String
    tag: String
    path: String--原资源解析的规范绝对入口，允许根内符号链接的实际目标
    tool_path: Option<String>--wire必有nullable；tool等于path，driver为可选实际清单，其他null
    行为：结果按type/scope/name/tag稳定排序；成功必有resources数组，失败省略。协议仅校验纯值，不依赖address或其他业务core。
WorkspaceTargetDto
    address: AddressDto--完整Workspace节点路径，通过World组件校验类型
WorkspaceCreateDto
    address: AddressDto
    alias: String
    project_root: String--绝对目录
WorkspaceRenameDto
    address: AddressDto--实际Workspace节点路径
    alias: String--必填非空、非全空白，无控制字符，不trim、不要求唯一
AgentRenameDto
    workspace: AddressDto--实际Workspace节点路径
    agent_id: String--持久登记记录id，非空，不用运行地址或节点名替代
    alias: Option<String>--wire必填nullable；null清空，Some遵循上述别名规则
    行为：严格拒绝未知字段；alias不能通过省略表达清空，空字符串也不等于null。
    rename只修改展示别名；不重命名节点、目录或地址，成功result仅id/success，失败error，提交后workspace.sync交付同一已提交快照。
AgentStartInputDto：以mode为判别字段
    Existing { workspace: AddressDto, node_name: String }
    New { workspace: AddressDto, tool_path: String, arguments: serde_json::Value }
    行为：mode分别为existing/new；普通节点名及alias属于Driver arguments，不重复放在New顶层；工具参数必须为对象。
AgentArchiveInputDto
    workspace: AddressDto
    node_name: String--Workspace内唯一普通节点名
AgentTargetDto
    address: AddressDto
AgentTurnAbortDto
    address: AddressDto
    turn: String
AgentRecordsQueryDto
    address: AddressDto
    before_sequence: Option<u64>
    after_sequence: Option<u64>
    limit: Option<usize>
    行为：
        双边界要求after_sequence < before_sequence，sequence不解释为offset或条数
        无下界时读取上界前最近limit条；有下界时读取区间内最早limit条；响应始终sequence升序
        三种记录共享查询形状但各自访问所属记录域，日志序号不能用作消息或操作审计游标
AgentMessagesDto { address: AddressDto, messages: Vec<AgentMessageDto> }
    行为：客户端操作validate_messages要求标准消息且禁止提供sequence；发送只接受非空User序列，工具调用仅接受单条Assistant。
AgentEvaluateDto { address: AddressDto, expression: String }
AgentConfigSetDto { address: AddressDto, path: String, value: serde_json::Value }
AgentConfigDeleteDto { address: AddressDto, path: String }
AgentConfigUpdateDto { address: AddressDto, content: String, revision: String }
    行为：parse_client_message限制content的UTF-8长度不超过1MiB，允许空串；不解析配置。valid_revision(&str) -> bool检查恰好64字节且逐字节为0-9或a-f。
AgentWrapperSetDto { address: AddressDto, alias: Option<String> }
    行为：required_nullable_alias要求字段存在，显式null为None；parse_client_message拒绝trim后为空的字符串，其他字符串保留原文。
AgentModelSetDto { address: AddressDto, parameters: serde_json::Map<String, Value> }
AgentBlockCreateDto { address: AddressDto, block: String, temporary: bool }--省略temporary取false
AgentBlockMessagesDto { address: AddressDto, block: String, messages: Vec<AgentMessageDto> }
AgentBlockEditDto { address: AddressDto, block: String, index: u64, revision: String, messages: Vec<AgentMessageDto> }
    行为：parse_client_message对Read和Edit调用validate_target(address)、validate_identifier(block)。Edit另要求valid_revision(revision)、messages长度不超过1，再调用validate_messages校验原始数组，禁止显式sequence（包括null）。
AgentBlockDto { address: AddressDto, block: String }
AgentBlockRestoreDto { address: AddressDto, block: String, id: u64 }
AgentToolImportDto { address: AddressDto, alias: String, locator: String }
AgentToolCallDto { address: AddressDto, messages: Vec<AgentMessageDto>, turn: Option<String> }
    行为：parse_client_message检查各操作的绝对节点地址。expression非空白、不含NUL且最多16KiB；path非空白、无控制字符且最多4096字节。
        validate_identifier检查block和alias首字节为ASCII字母或下划线，其后只允许ASCII字母、数字、下划线和连字符；locator按tool:scope/name:tag拆分并校验资源段。
        finish必有turn，tool.call可省略但不能为null；turn用valid_request_id检查。仅接受各自字段。
```

```text
WorkspaceInfoDto
    address: AddressDto
    alias: String
    project_root: String
    status: String--running/deleting/error，来自实际Workspace组件
    agents: Vec<WorkspaceAgentInfoDto>--数据库确认提交的登记，不冒充运行实体
WorkspaceAgentInfoDto
    id: String
    parent_node: AddressDto
    node_name: Option<String>
    alias: Option<String>
    category: String--normal/temporary/archived
    tool_path: String
    tool_arguments: serde_json::Value
    previous_node_name: Option<String>
    previous_alias: Option<String>
AgentStateDto
    行为：status严格为starting/running/closing，turn通过独立消息提供，不保留旧ready/working/restarting/failed枚举。
    address: AddressDto
    workspace: AddressDto
    creator: AgentCreatorDto--取Agent.parent实际地址及task_id，首次公开前绑定真实任务
    status: String
    tools: Vec<AgentToolDto>
    sandboxes: Vec<AgentSandboxDto>
    sandbox: Option<String>
    model: Option<AgentModelDto>
    error: Option<ProtocolErrorDto>
    行为：只投影实际已激活实例；停止完成后从集合移除，不为未激活定义成员生成占位项
AgentUiBundleDto
    revision: String
    entry: String
    files: Vec<AgentUiFileDto>
AgentUiFileDto
    path: String
    media_type: String
    data: String
AgentSandboxDto
    alias: String
    path: String
AgentModelDto
    id: String
    model: String
    provider: String
    api_type: String
    context_window_tokens: u64
    thinking: Option<String>
    reasoning_effort: Option<String>
AgentToolDto
    alias: String
    script_path: String
    description: String
    input_schema: serde_json::Value
    owner_task_id: Option<String>
    binding: Option<serde_json::Value>
    行为：完整保留Tools中全部工具记录及属性，Tools为空返回空数组，不混入运行任务
AgentTurnStateDto
    address: AddressDto
    turn: Option<String>
AgentTaskStateDto
    address: AddressDto
    tasks: Vec<AgentTaskDto>
AgentTaskDto
    task_id: String
    call_id: String
    alias: String
    returned: bool
    output: Vec<serde_json::Value>
    error: Option<ProtocolErrorDto>
    行为：完整活跃集合包含未return及已return未finish任务；finish真实移除，不保留完成缓存
```

```text
AgentMessageDto：厂商无关消息枚举
    System { sequence: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, content: String }
    User { sequence: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, content: String, data: Vec<UserImageDto> }
    Assistant { sequence: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, request_id: Option<String>, reasoning: Option<String>, content: Option<String>, tool_calls: Vec<ToolCallDto>, usage: Option<TokenUsageDto>, stop_reason: Option<String> }
    ToolCall { sequence: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, tool_call_id: String, tool_name: String, content: String, data: Vec<UserImageDto>, failed: bool }
    Inject { sequence: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, messages: Vec<AgentMessageDto> }
    Error { sequence: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, message: String, request_id: Option<String>, code: Option<String>, details: Option<Value> }
    Tag { sequence: Option<u64>, tag: Map<String,Value>, extension: Option<Map<String,Value>> }
    行为：JSON type为system/user/assistant/tool_call/inject/error/tag；可选tag省略时使用None，提供时通过message_tag要求对象；每类extension可省略，提供时复用message_tag要求对象；Tag的tag对象必填。sequence存在时要求真实正整数形状。
        inject_messages复用本枚举解码，再限制为System/User/Assistant/ToolCall四种；messages必填，保持原顺序及各项自有tag与extension。
        标签对象内部按任意JSON值保存；客户端入站参数内的tag和extension受结构预算约束，服务端出站不累计此预算，载荷保持不透明。纯Tag提供type、sequence、tag及可选extension。
        data为媒体数组，reasoning和content各保存一份；codec按sequence/role/content/data/tool_call/payload重建，payload仅保存剩余字段及各一份tag和extension。
assistant_stop_reason(deserializer: D) -> Result<Option<String>,D::Error>
    行为：字段存在时要求completed、tool_calls、length或content_filter字符串，返回Some；字段省略时使用None。
message_tag(deserializer: D) -> Result<Option<Map<String,Value>>,D::Error>
    行为：字段存在时反序列化为对象并返回Some。
inject_messages(deserializer: D) -> Result<Vec<AgentMessageDto>,D::Error>
    行为：解码消息数组后核对四种基础类型，其余类型返回解码错误。
validate_agent_message_metadata(value: &Value) -> Result<(),ProtocolError>
    行为：校验tag及extension对象、纯Tag字段与inject基础消息范围，Assistant的stop_reason要求四种标准值；完整tag与extension载荷保持各自不透明语义。
validate_value(value: &Value, depth: usize, nodes: &mut usize, inspect_images: bool) -> Result<(),ProtocolError>
    行为：validate_messages先按standard_messages限定操作消息数组为system/user/assistant/tool_call，再按原始JSON检查消息元数据、序号、媒体与累计结构预算（深度64、节点100000）。配置value、模型parameters、消息tag与extension内容只作结构预算检查。

UserImageDto
    media_type: String
    data: String
ToolCallDto
    id: String
    tool_name: String
    arguments: String
AgentTokenUsageDto
    input_tokens: u64
    output_tokens: u64
    cache_hit_tokens: u64
    cache_reported_input_tokens: u64
    inference_count: u64
TokenUsageDto
    input_tokens: u64
    output_tokens: u64
    cache_hit_tokens: Option<u64>
HistoryMessageDto
    sequence: u64
    turn: Option<String>
    kind: String
    content: String
    payload: AgentMessageDto
    created_at_ms: u64
AgentLogRecordDto
    sequence: u64
    created_at_ms: u64
    level: String
    source: String
    stage: String
    message: String
    details_json: Option<serde_json::Value>
    context_json: Option<serde_json::Value>
    行为：投影turn、task、call及alias等业务关联，过滤driver_instance等内部VM标识。
    origin: Option<String>
    raw_error: Option<String>
    traceback: Option<String>
AgentMclRecordDto
    sequence: u64
    created_at_ms: u64
    source: AddressDto
    turn: Option<String>
    content: String
    payload: serde_json::Value
    行为：agent.mcl.req/res/sync沿用记录名称表示操作审计；承载DTO层过滤内部VM标识后的记录，不是命令入口。
AgentMessageChunkSync累计文本约束
    content、reasoning必须同时存在且为字符串；未收到对应内容时为""，不省略、不使用null。
    chunk及full顶层tag是必填nullable对象，None序列化为null，Some保持Driver自定义对象。
    同次生成冻结tag并附到成功assistant及失败error；生成full的message.tag与顶层tag相同，空标签时消息省略tag。
    generation=null的持久full顶层tag为null，message.tag继续保留落库标签。纯tag历史和带标签消息使用真实sequence。
    每条表示同一generation截至sequence的完整已接受文本，至少一侧非空；未知delta字段严格拒绝，不提供旧格式别名。
    sequence用于丢弃同generation迟到或重复快照，跳号不需要补拼前缀；不冒充持久消息sequence。
    chunk不承载工具参数增量、usage或stop_reason，完整生成结果仍由原AgentMessageFullSync交付。
AgentOperationResultDto
    kind: AgentOperationResultKind--wire名type，ServerWire最后一个variant直接使用该结构，不另加标签
    id: String
    success: bool
    data: Option<serde_json::Value>
    error: Option<ProtocolErrorDto>
AgentOperationResultKind：对应请求名追加.result
    MessageSend / Evaluate / ConfigGet / ConfigSet / ConfigDelete / ConfigRead / ConfigUpdate / WrapperSet / ModelSet
    BlockCreate / BlockSet / BlockAppend / BlockRead / BlockEdit / BlockSnapshot / BlockSnapshots / BlockRestore
    TurnStart / TurnFinish / Wake / ToolImport / ToolCall
    行为：成功时TurnStart要求合法turn字符串；Evaluate、ToolCall要求valid_message_result(data)；BlockRead要求对象仅含通过valid_revision的revision字符串和通过valid_message_result的messages。ConfigGet要求对象，ConfigRead要求对象仅含不限长度的content字符串和通过valid_revision的revision字符串，BlockSnapshots要求timeline对象和snapshots数组；其余含BlockEdit要求布尔true。配置与错误详情不按消息解释。
valid_message_result(value: &Value) -> Result<bool, ProtocolError>
    行为：先validate_internal_message_fields，允许合法历史sequence；再要求standard_messages且可解码为Vec<AgentMessageDto>。
```

# error

## 类型

公开：
```text
ProtocolError：网络格式错误，公开类型
ProtocolErrorDto：对外错误，公开结构体
    code: String
    message: String
    details: Option<serde_json::Value>
```

# 持有关系

```text
ClientMessage / ServerMessage
└── 协议DTO
    ├── 字符串、数字、数组和纯值
    └── 协议自身的嵌套DTO

protocol
└── 标准库与serde等通用库
```

# 中止与任务查询契约

```text
agent.turn.abort使用address、turn精确选择原目标，agent.turn.abort.result只回复原id及success/error，不重复回合状态。
中止请求由DTO进入既有控制路径，先清turn，再取消当前推理、强制return并终止未return工具；已return未finish任务保留。
中止回执不等同于整个Agent停止或工具全部清理完成；agent.turn.sync交付实际回合状态，不以sync完成命令等待。
agent.task.req/res/sync使用address；res和sync均提供全部活跃任务和完整输出窗口，不分块、不带removed补丁。
任务查询和同步不调用脚本task_read、不推进其共享游标、不清除replaced标记、不触发finish。
finish真实清理后移除任务，集合不提供completed=true条目或完成缓存；后续read/send/finish返回TaskMissing。
agent.message.chunk.sync与agent.message.full.sync是生成内容通知；full携带完整消息和可选持久序号，不恢复独立finished消息。
full.history_sequence非null时必须等于message.sequence；null不伪造序号，生成失败或落库失败通过full.error表达。
```
