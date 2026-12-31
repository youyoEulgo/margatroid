# 伪代码格式

```text
板块使用一级标题；类型、函数使用二级标题。
列出公开字段、签名与协议层直接行为。领域执行流程见对应领域设计。
Rust Attribute 统一省略；持有关系使用树形图。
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
    行为：反序列化JSON，校验type、请求id、message对象及字段形状。网络信封支持任意字节长度。只接受当前type及字段，旧字段触发校验错误。领域层负责受理。

parse_routed_message(text: &str) -> Result<(ClientMessage,Value), ProtocolError>
    行为：执行parse_client_message的实际解析校验，并提取type、id与message.address作为路由信息。parse_client_message只取第一项。
MessageResultEncoder(Vec<u8>)：默认空，缓冲单个待交付结果
    push(&mut self, row: Value) -> Result<(),ProtocolError>--借用单项数组做valid_message_result校验；首项写data数组开头，后续加逗号，to_writer只写当前消息。
    finish(self, kind: AgentOperationResultKind, id: &str) -> Result<String,ProtocolError>--仅接受Evaluate或ToolCall和合法id；支持空数组，补齐id、success=true、type，复用缓冲转UTF-8。

encode_server_message(message: &ServerMessage) -> Result<String, ProtocolError>
    行为：按具体variant序列化顶层字段，校验成功/失败互斥及必需结果。序列化后的信封支持任意字节长度。sync省略请求id。Agent操作按AgentOperationResultKind编码，data直接承载结果。推理chunk的turn必填可空，None表示自由调用，编码为null；full保留同一可选关联。
        有资源包的UI信封以256+地址及id字节数+各文件(48+路径、媒体类型、base64字节数)预留Vec容量，to_writer后原缓冲转String；其余to_string。失败仅返回EncodeFailed。

valid_request_id(id: &str) -> bool
    行为：要求trim后长度大于0，原值最多512字节。出现控制字符时校验失败。

validate_server_value(value: &serde_json::Value) -> Result<(), ProtocolError>
    行为：检查服务端严格wire type、回执成功/失败互斥、查询载荷、分页游标presence、nullable字段、记录顺序及生成消息的类型与标签关联。注册成功client包含合法name与webui标签，连接身份使用资源记录。
        agent.usage.res及agent.usage.sync要求合法address。失败响应须提供error并省略revision和usage；成功响应和同步须提供完整usage及revision。revision为0时五项计数须全零，其余revision为1至i64::MAX的真实序号，协议层只校验范围。
        深度和节点预算仅适用于客户端参数。服务端完整记录及分页按wire形状和内部消息字段校验，支持内部组合的Block上下文和多条日志聚合。
        诊断details/context仅按日志报告处理，原错误快照独立于AgentMessage递归校验。
        agent.ui.res成功须出现可空ui，失败省略ui并提供error；agent.ui.sync始终出现ui及error，error为对象时ui为null。

validate_value / validate_internal_message_fields / require_fields
    行为：validate_value仅对客户端参数检查递归预算及媒体；validate_internal_message_fields遇到sequence等额外消息字段时返回错误；require_fields检查必有字段。领域层判断权限和实例受理条件。

validate_ui_bundle(value: &AgentUiBundleDto) -> Result<(), ProtocolError>
    行为：校验sha256内容摘要格式、entry=index.html、files路径唯一且升序、相对路径段、媒体类型及标准base64。完整网络信封支持任意字节长度。
valid_ui_base64(data: &[u8]) -> bool
    行为：复用3072字节栈缓冲，用STANDARD.decode_slice逐4096字节解码。末块之前的每块须恰好写满。仅末块允许填充，检查标准填充及尾位。

logical_name / validate_path / validate_target / validate_address / validate_image
    行为：仅校验网络值形状、绝对节点路径、文件资源路径和标准媒体编码。协议校验独立于领域core。Workspace/Agent类型由DTO在World中验证，地址kind仅为地址信息。
```

# types pub

## 类型

公开：
```text
AddressDto = String
AgentCreatorDto { address: AddressDto, task_id: String }
    行为：address仅接受Workspace或Agent地址，task_id须为真实公开任务标识。创建关系只取这两个字段。额外字段及以内部execution_id替代task_id均触发校验错误。
ModelConfigUpdateDto { content: String }--仅传内容；UTF-8最多1MiB
    行为：model.config.res成功必有content，失败省略；sync必有content/error并省略id，可选值均nullable，content为文本时error须为null；update.result只有success/error，沿原请求id关联。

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
    AgentDatabaseUpgrade { id: String, message: AgentDatabaseUpgradeInputDto }
    AgentRename { id: String, message: AgentRenameDto }
    AgentReq { id: String, message: EmptyDto }
    AgentUiReq { id: String, message: AgentTargetDto }
    AgentTurnReq { id: String, message: AgentTargetDto }
    AgentTurnAbort { id: String, message: AgentTurnAbortDto }
    AgentTaskReq { id: String, message: AgentTargetDto }
    AgentUsageReq { id: String, message: AgentTargetDto }--agent.usage.req，校验目标地址
    AgentLogReq { id: String, message: AgentRecordsQueryDto }
    AgentDriverSend { id: String, message: AgentDriverSendDto }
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
    AgentBlockSnapshot { id: String, message: AgentBlockSnapshotDto }
    AgentBlockSnapshots { id: String, message: AgentTargetDto }
    AgentBlockRestore { id: String, message: AgentBlockRestoreDto }
    AgentTurnStart { id: String, message: AgentTargetDto }
    AgentTurnFinish { id: String, message: AgentTurnAbortDto }
    AgentToolImport { id: String, message: AgentToolImportDto }
    AgentToolCall { id: String, message: AgentToolCallDto }

ServerMessage：响应及同步出站枚举，type与其余字段均直接位于顶层，省略message包装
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
    AgentDatabaseUpgradeResult { id: String, success: bool, error: Option<ProtocolErrorDto> }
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
    AgentLogRes { id: String, success: bool, address: AddressDto, records: Option<Vec<AgentLogRecordDto>>, next_before_sequence: Option<u64>, next_after_sequence: Option<u64>, error: Option<ProtocolErrorDto> }
    AgentLogSync { address: AddressDto, records: Vec<AgentLogRecordDto> }
    AgentMessageChunkSync { address: AddressDto, turn: Option<String>, tag: Option<serde_json::Value>, generation: String, sequence: u64, content: String, reasoning: String }
    AgentDriverNotify { address: AddressDto, value: Value }
    AgentBlockSync { address: AddressDto, revision: u64 }
    AgentMessageFullSync { address: AddressDto, turn: Option<String>, tag: Option<serde_json::Value>, generation: String, message: AgentMessageDto }
    AgentOperationResult(AgentOperationResultDto)

    id(&self) -> Option<&str>
        行为：result/res返回原请求id，全部sync返回None。
    impl Serialize
        行为：AgentOperationResult仅success=true、data存在且error缺省时校验id和validate_operation_data，按data、id、success、type顺序借用写入。成功的UI响应及error为null的UI同步调用serialize_ui。
            其余转换私有ServerWire为JSON，成功分页补齐必有nullable游标，然后validate_server_value、从引用严格解码ServerWire再序列化；失败分支省略全部成功字段。
    impl Deserialize
        行为：先读取JSON并validate_server_value，再消费原值严格解码一次ServerWire；若有UI包则借用调用validate_ui_bundle，再转换为公开variant，旧type或额外字段触发校验错误。
    行为：
        agent.start成功仅表示Driver工具调用成功返回。任务结束与Agent ready各有独立时点。stop须等待实际任务清理，archive须等待目录及数据库操作完成。
        command result始终回复原id；状态类成功仅附success=true，失败仅附success=false及error
        连接注册成功须提供client；AgentOperationResult成功须提供data，仅确认成功时为true；失败省略成功载荷
        res成功提供对应集合或state，空集合也须返回；失败须省略集合/state/分页游标
        query成功须提供分页游标，末页为null；失败时省略游标，Option字段序列化受success分支约束
        sync省略请求id；完整状态与新增记录各用专属variant。
```

```text
ServerWire：私有serde中间枚举，与ServerMessage同一variant及字段，一对一From转换；只用于严格信封序列化
serialize_ui(serializer, address: &str, id: Option<&str>, ui: Option<&AgentUiBundleDto>)
    行为：validate_target、检查存在的id及validate_ui_bundle。按原JSON键序写address，有id写id、success=true、type=agent.ui.res，否则写error=null、type=agent.ui.sync，最后写ui（可空）。借用Bundle按entry、files、revision写入，UiFiles逐项以data、media_type、path的File视图序列化。
ClientMessage.id(&self) -> &str
    行为：原样返回该请求的id。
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
    行为：省略的条件匹配全部值，提供的条件精确匹配并以AND组合。显式null、空串、资源段格式错误及scoope等额外字段均触发校验错误。操作仅查询资源列表，脚本配置和sync独立处理。
ResourceInfoDto
    address: String--原type:scope/name:tag资源标识，字段须一致
    resource_type: String--wire名type
    scope: String
    name: String
    tag: String
    path: String--原资源解析的规范绝对入口，允许根内符号链接的实际目标
    tool_path: Option<String>--wire必有nullable；tool等于path，driver为可选实际清单，其他null
    行为：结果按type/scope/name/tag稳定排序；成功必有resources数组，失败省略。协议层仅校验纯值，独立于address和其他业务core。
WorkspaceTargetDto
    address: AddressDto--完整Workspace节点路径，通过World组件校验类型
WorkspaceCreateDto
    address: AddressDto
    alias: String
    project_root: String--绝对目录
WorkspaceRenameDto
    address: AddressDto--实际Workspace节点路径
    alias: String--必填，trim后长度须大于0，出现控制字符时校验失败；保留原文，允许重名
AgentRenameDto
    workspace: AddressDto--实际Workspace节点路径
    agent_id: String--只接受长度大于0的持久登记记录id，独立于运行地址和节点名
    alias: Option<String>--wire必填nullable；null清空，Some遵循上述别名规则
    行为：只接受声明字段；清空alias须显式传null，省略字段或传空串均触发校验错误。
    rename只修改展示别名，节点、目录和地址保持原样。成功result仅id/success，失败提供error。提交后workspace.sync交付同一已提交快照。
AgentStartInputDto：以mode为判别字段
    Existing { workspace: AddressDto, node_name: String }
    New { workspace: AddressDto, tool_path: String, arguments: serde_json::Value }
    行为：mode分别为existing/new；New的普通节点名及alias仅放在Driver arguments中；工具参数须为对象。
AgentArchiveInputDto
    workspace: AddressDto
    node_name: String--Workspace内唯一普通节点名
AgentDatabaseUpgradeInputDto
    workspace: AddressDto
    agent_id: String--Workspace内持久登记记录id，不是节点名
    from_version: i64--登记的database.version
    to_version: i64--登记的database.current_version
    行为：agent.database.upgrade由Workspace校验版本并执行。agent.database.upgrade.result成功仅含type/id/success，失败另含error。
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
        双边界要求after_sequence < before_sequence，sequence只表示记录序号，独立于offset和条数
        省略下界时读取上界前最近limit条；有下界时读取区间内最早limit条；响应始终按sequence升序排列
        日志查询使用排他序号游标
AgentMessagesDto { address: AddressDto, messages: Vec<AgentMessageDto> }
    行为：客户端操作validate_messages要求标准消息省略sequence；发送只接受至少含一条消息的纯User序列，工具调用仅接受单条Assistant。
AgentEvaluateDto { address: AddressDto, expression: String }
AgentConfigSetDto { address: AddressDto, path: String, value: serde_json::Value }
AgentConfigDeleteDto { address: AddressDto, path: String }
AgentConfigUpdateDto { address: AddressDto, content: String, revision: String }
    行为：parse_client_message按原文处理content，允许空串，UTF-8长度上限为1MiB。valid_revision(&str) -> bool检查恰好64字节且逐字节为0-9或a-f。
AgentWrapperSetDto { address: AddressDto, alias: Option<String> }
    行为：required_nullable_alias要求字段存在，显式null为None；parse_client_message要求字符串trim后长度大于0，保留原文。
AgentModelSetDto { address: AddressDto, parameters: serde_json::Map<String, Value> }
AgentDriverSendDto { address: AddressDto, value: Value }--必填任意JSON，仅检查结构预算
AgentBlockCreateDto { address: AddressDto, block: String }
AgentBlockMessagesDto { address: AddressDto, block: String, messages: Vec<AgentMessageDto> }
AgentBlockEditDto { address: AddressDto, block: String, index: u64, revision: String, messages: Vec<AgentMessageDto> }
    行为：parse_client_message对Read和Edit调用validate_target(address)、validate_identifier(block)。Edit另要求valid_revision(revision)、messages长度为0或1，再调用validate_messages校验原始数组。显式sequence（包括null）触发校验错误。
AgentBlockDto { address: AddressDto, block: String }
AgentBlockSnapshotDto { address: AddressDto, name: Option<String> }--缺省省略，存在时present_string要求字符串
AgentBlockRestoreDto { address: AddressDto, id: u64 }
AgentToolImportDto { address: AddressDto, alias: String, locator: String }
AgentToolCallDto { address: AddressDto, messages: Vec<AgentMessageDto>, turn: Option<String> }
    行为：parse_client_message检查各操作的绝对节点地址。expression和path均要求trim后长度大于0。expression最多16KiB，出现NUL时校验失败；path最多4096字节，出现控制字符时校验失败。
        validate_identifier检查block和alias首字节为ASCII字母或下划线，其后只允许ASCII字母、数字、下划线和连字符；locator按tool:scope/name:tag拆分并校验资源段。
        finish必有turn，tool.call可省略turn。提供的turn须为通过valid_request_id检查的字符串，null触发校验错误。仅接受各自字段。
```

```text
WorkspaceInfoDto
    address: AddressDto
    alias: String
    project_root: String
    status: String--running/deleting/error，来自实际Workspace组件
    agents: Vec<WorkspaceAgentInfoDto>--数据库确认提交的登记，独立于运行实体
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
    database: AgentDatabaseInfoDto--workspace.res和workspace.sync中每条登记均必填
AgentDatabaseInfoDto
    version: Option<i64>--必填可空，无法取得版本时为null
    current_version: i64
    status: AgentDatabaseStatusDto--compatible/upgrade_required/newer/unsupported/unavailable
AgentStateDto
    sync_payload: Option<Value>--必填可空，按原始JSON值处理
    行为：status只接受starting/running/closing，turn通过独立消息提供。旧ready/working/restarting/failed枚举值触发校验错误。
    address: AddressDto
    workspace: AddressDto
    creator: AgentCreatorDto--取Agent.parent实际地址及task_id，首次公开前绑定真实任务
    status: String
    tools: Vec<AgentToolDto>
    wrappers: Vec<AgentWrapperDto>
    wrapper: Option<String>
    model: Option<AgentModelDto>
    error: Option<ProtocolErrorDto>
    行为：只投影实际已激活实例；停止完成后从集合移除
AgentUiBundleDto
    revision: String
    entry: String
    files: Vec<AgentUiFileDto>
AgentUiFileDto
    path: String
    media_type: String
    data: String
AgentWrapperDto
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
    行为：仅投影Tools中全部工具记录及属性，Tools为空返回空数组。运行任务单独投影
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
    行为：活跃集合包含等待return及已return待finish的全部任务；finish清理后从集合移除，仅保留活跃任务
```

```text
AgentMessageDto：跨厂商通用消息枚举
    System { created_at_ms: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, content: String }
    User { created_at_ms: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, content: String, data: Vec<UserImageDto> }
    Assistant { created_at_ms: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, request_id: Option<String>, reasoning: Option<String>, content: Option<String>, tool_calls: Vec<ToolCallDto>, usage: Option<TokenUsageDto>, stop_reason: Option<String> }
    ToolCall { created_at_ms: Option<u64>, tag: Option<Map<String,Value>>, extension: Option<Map<String,Value>>, tool_call_id: String, tool_name: String, content: String, data: Vec<UserImageDto>, failed: bool }
    行为：JSON type为system/user/assistant/tool_call；created_at_ms省略或null为None，输出时省略None。可选tag省略时使用None，提供时通过message_tag要求对象；每类extension可省略，提供时复用message_tag要求对象。deny_unknown_fields对额外字段报错，包括值为null的sequence。
        标签对象内部按任意JSON值保存。结构预算仅累计客户端入站参数内的tag和extension等值，服务端出站原样保留载荷。
        data为媒体数组，reasoning和content各保存一份。
assistant_stop_reason(deserializer: D) -> Result<Option<String>,D::Error>
    行为：字段存在时要求completed、tool_calls、length或content_filter字符串，返回Some；字段省略时使用None。
message_tag(deserializer: D) -> Result<Option<Map<String,Value>>,D::Error>
    行为：字段存在时反序列化为对象并返回Some。
validate_agent_message_metadata(value: &Value) -> Result<(),ProtocolError>
    行为：校验tag及extension对象，Assistant的stop_reason要求四种标准值；分别原样保留tag与extension的完整载荷。
validate_value(value: &Value, depth: usize, nodes: &mut usize, inspect_images: bool) -> Result<(),ProtocolError>
    行为：validate_messages先按standard_messages限定操作消息数组为system/user/assistant/tool_call，再按原始JSON检查消息元数据、额外字段、媒体与累计结构预算（深度64、节点100000）。配置value、模型parameters、消息tag与extension内容只作结构预算检查。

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
AgentMessageChunkSync累计文本约束
    content、reasoning均为必填字符串；对应内容为空时使用""，省略或传null均触发校验错误。
    chunk及full顶层tag是必填nullable对象，None序列化为null，Some保持Driver自定义对象。
    同次生成冻结tag并附到成功assistant；生成full的message.tag与顶层tag相同，空标签时消息省略tag。
    每条表示同一generation截至sequence的完整已接受文本，至少一侧有内容；按正整数sequence丢弃重复或迟到快照。delta触发校验错误。
    chunk只交付累计文本及关联字段，省略工具参数增量、usage和stop_reason。AgentMessageFullSync交付完整生成结果。
AgentOperationResultDto
    kind: AgentOperationResultKind--wire名type，ServerWire最后一个variant直接使用该结构，仅以type标识
    id: String
    success: bool
    data: Option<serde_json::Value>
    error: Option<ProtocolErrorDto>
AgentOperationResultKind：对应请求名追加.result
    MessageSend / DriverSend / Evaluate / ConfigGet / ConfigSet / ConfigDelete / ConfigRead / ConfigUpdate / WrapperSet / ModelSet
    BlockCreate / BlockSet / BlockAppend / BlockRead / BlockEdit / BlockSnapshot / BlockSnapshots / BlockRestore
    TurnStart / TurnFinish / ToolImport / ToolCall
validate_operation_data(operation: AgentOperationResultKind, data: &Value) -> Result<(), ProtocolError>
    行为：成功时TurnStart要求合法turn字符串；Evaluate、ToolCall要求valid_message_result(data)；BlockRead要求对象仅含通过valid_revision的revision字符串和通过valid_message_result的messages。ConfigGet要求对象，ConfigRead要求对象仅含任意长度的content字符串和通过valid_revision的revision字符串，BlockSnapshots要求timeline对象和snapshots数组；其余含BlockEdit要求布尔true。配置与错误详情按各自的值处理。
valid_message_result(value: &Value) -> Result<bool, ProtocolError>
    行为：先用validate_internal_message_fields检查元数据，遇到sequence等额外字段时报错，再要求standard_messages。逐条用MapDeserializer借用字段解码严格AgentMessageDto，跳过已确认对象类型的tag和extension；仅字符串content及reasoning用空串作类型检查，保留键和其他原值。逐条释放临时DTO，编码仍使用原data。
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
agent.turn.abort使用address、turn精确选择原目标，agent.turn.abort.result只回复原id及success/error。
DTO沿既有控制路径先清turn，再取消当前推理，对仍在执行且等待return的工具强制执行return并终止；保留已return待finish的任务。
命令只等待中止回执。Agent停止和工具清理各自确认完成。状态sync独立于命令等待，agent.turn.sync交付实际回合状态。
agent.task.req/res/sync使用address；res和sync均一次性交付全部活跃任务和完整输出窗口，省略removed补丁。
任务查询和同步只读集合，独立于脚本task_read和finish，共享游标及replaced标记保持原值。
finish完成清理后移除任务，集合只保留活跃任务，省略completed=true条目和完成缓存；后续read/send/finish返回TaskMissing。
agent.message.chunk.sync与agent.message.full.sync是生成内容通知；full仅携带成功生成的完整assistant，generation是合法请求标识，turn必填可空，message省略sequence。
推理失败通过独立日志或通知报告。agent.driver.notify的value为任意JSON，agent.block.sync的revision为u64变更号；两者均省略请求id。
```
