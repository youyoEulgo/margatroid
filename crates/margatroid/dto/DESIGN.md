# 伪代码格式

```text
板块使用一级标题，类型及函数使用二级标题。
类型列出实际Rust字段和持有关系，函数列出签名及直接行为。
System列出处理事件、提交任务、产出事件及回复；实施状态见README。
```

# 板块格式

```text
# lib         plugin/src/lib.rs；plugin/src/probes.rs；plugin/src/workspaces.rs  插件、同步入口及工作区绑定
# system      plugin/src/system.rs  请求和结果路由
# handler     plugin/src/handler.rs；plugin/src/projection.rs；plugin/src/ui.rs；plugin/src/records.rs；plugin/src/probes.rs；plugin/src/workspaces.rs；plugin/src/settings.rs；plugin/src/package.rs；plugin/src/transfer.rs  请求处理、状态投影、同步投递与监控
# types       plugin/src/types.rs；plugin/src/lib.rs；plugin/src/handler.rs；plugin/src/monitor.rs；plugin/src/records.rs；plugin/src/probes.rs；plugin/src/workspaces.rs；plugin/src/settings.rs  请求与回复、同步绑定、监控完成凭证、观察槽位及视图
```

# lib

## 类型

公开：
```text
DtoPlugin：零字段，Default
    new() -> Self
    impl Plugin
        build(self, app: &mut App)
            行为：检查Runtime/AsyncRuntime/Axum及MargatroidConfig，复用World唯一Clients；存在的typed绑定须与该槽位一致。
                取得装配层提供的WorkspaceUpdateContext与AgentUpdateContext，复用World唯一Clients，初始化公共视图和SyncObservations；存在ModelConfigFile时安装其原有来源监控。
                对安装前已有实体初始化一次探针来源；后续只由实际Installed、SourcesInstalled、Changed、Closing及Removed回调驱动。
                Workspace登记仅来自workspace_core数据库确认提交通知；Workspace初始化System负责目录加载，workspace.yaml属于定义文件。
                注册GET /ws、POST /agent-package/{action}及GET/HEAD /{workspace}/{*path}；文件handler复用既有ingress、AxumLifetime及RuntimeEventSender，业务System及公共事件保持原样。
                DtoState.events直接使用world.event_sender()；插件依次注册：
                PRE_UPDATE: system(workspace_root_system).on::<WorkspaceRootRequest>()
                PRE_UPDATE: system(model_routes_system).on::<ModelRoutesLoaded>()
                PRE_UPDATE: system(abort_control_system).on::<AbortTurnControl>()
                DtoState从WorldAddressExt::address_index取得共享索引，克隆已安装的execution_core::ExecutionGateway（缺失时安装失败）、ResourceRoots及WorkspaceSyncBinding；安装模型监控后将ModelConfigView交给Router使用的state。
sync_bindings(clients: Clients) -> DtoSyncBindings
    行为：一次构造AgentUpdateContext及WorkspaceSyncBinding，资源工厂均从同一个AgentUpdateContext派生；任务绑定复用同一Clients但持独立集合来源表，聚合状态只保留一份。
task_sync_binding(clients: Clients) -> TaskObserverBinder
    行为：捕获Arc<Mutex<BTreeMap<Entity, (TaskUpdateContext, SyncContext<AgentTaskSnapshot>)>>>；same_collection去重，替换旧来源时close，snapshot_source仅持集合Weak。
        observe的changed/retired回调发布或关闭来源；retired回调只持来源表Weak，实体编号复用时保留新集合来源。
replace_changed<T: PartialEq>(slot: &mut T, value: T) -> bool
    行为：只比较目标字段，值变化时才写入并返回true。
agent_sync_context(clients: Clients) -> AgentUpdateContext
    行为：创建AgentViews；AgentUpdateContext::new的World发布回调与public纯值回调共享同一AgentViews Arc。
        World回调更新Agent及turn快照；Installed安装任务和Tools观察，SourcesInstalled创建UI/记录/设置监控，SourcesClosing/Removed停止监控并返回完成等待。
        public回调由owner定位地址和当前行。SyncPayload、Tools、Wrappers、Wrapper与Model用replace_changed更新对应字段，变化时更新版本并publish；Notification(value)与MemoryChanged(revision)释放视图锁后分别encoded为AgentDriverNotify与AgentBlockSync，通过Clients.send_ordered按当前注册身份直投，独立于状态快照，编码失败记录诊断。
resource_sync_bindings(context: AgentUpdateContext) -> ToolObserverFactory
    工具公开投影字段为alias、description、input_schema、script_path、owner_task_id及binding；入口字段script_path取ToolEntry的实际脚本路径。
    行为：for_owner取得context.scoped(owner)，将ToolEntry映射为AgentPublicUpdate::Tools交给同一public回调。
model_sync_binding(context: AgentUpdateContext) -> inference_core::ModelObserverFactory
wrapper_sync_binding(context: AgentUpdateContext) -> wrapper_resource_core::WrapperObserverFactory
    行为：按owner衍生scope，模型/列表/选择提交同一公共视图；来源关闭后旧scope回调失效。
workspace_sync_binding(clients: Clients) -> WorkspaceSyncBinding
    行为：创建独立WorkspaceViews；生命周期回调更新rows，Installed按database.same_connection去重并订阅changes；Closing移除watch并取消，Removed移除rows。
sync_selectors() -> Arc<[ClientSelector]>
    行为：返回仅含ClientSelector::Type("webui")的固定Arc数组；状态、任务、资源、持久记录及推理出口统一使用该固定范围，独立于配置和wire消息。

```

# system

## 函数

crate公开：
```text
workspace_root_system(world: &mut World)
    处理事件：WorkspaceRootRequest
    行为：按完整地址查找Workspace，查找失败回复404，Deleting回复409，其他状态回复实例的project_root。
model_routes_system(world: &mut World)
    处理事件：ModelRoutesLoaded
    行为：逐条收集当前AgentInferenceConfig，若有ModelRoutes资源，调用replace(routes.entries().clone(), &configs)；处理后回复()。
abort_control_system(world: &mut World)
    处理事件：AbortTurnControl
    产出事件：None
    回复：Result<(), ProtocolErrorDto>
    行为：调用handle_abort_control，经Agent统一入口同步清turn，再仅对显式绑定该turn的推理执行冻结、对该turn的工具执行中止裁决；自由调用保持原状态；各领域入口直接发布实际变化。
```

# handler

## 函数

crate公开：
```text
transfer::handle(State(state): State<DtoState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, Route(action): Route<String>, headers: HeaderMap, options: Result<Query<Options>, QueryRejection>, body: Body) -> Future<Output = Response>
    行为：校验ingress和X-Margatroid-Package；以AddressIndex及WorkspaceSyncBinding在上传前绑定运行中的WorkspaceDatabase。upload限量接收临时文件，带AxumWorkGuard的blocking工作执行transfer。
    export：按登记ID取得普通Agent，持有try_operation并排除活动地址。query_resources反查Driver，validate_package_storage只读验证；package::encode生成临时包，HTTP流式下载。
    inspect：inspection_dir 先解析系统临时目录的真实路径，再创建私有隔离目录并调用unpack，package::decode检查zstd帧、tar文件清单与SHA-256，校验存储并解析目标机Driver入口；返回format、version、driver。
    import：验证目标子目录并持有新节点操作凭证，重复unpack校验，按目标节点、别名、相对路径和本机Driver调用prepare_agent。同文件系统移动目录后commit_agent，提交失败且确认无登记时清理。响应返回新登记ID和节点名；启动沿用agent.start existing，首次margatroid:create_agent依据目标Driver的config_path生成配置，使用已导入的管理库和快照。
workspace_file_handler(State(state): State<DtoState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, uri: OriginalUri, method: Method, path: Result<Path<(String, String)>, PathRejection>) -> Future<Output = Response>
    行为：GET/HEAD只读访问，独立于Agent、turn、Execution和WebSocket注册。按现有ingress策略检查peer、Host和可选Origin；省略Origin时仍须通过peer和Host检查。
        workspace为encodeURIComponent(完整Workspace节点路径)对应的单个URL段，解码一次并通过World核对Workspace组件；仅完整节点路径有效，展示名称、定义文件路径、主机绝对路径或其他kind均触发校验错误。
        通过state.events发送WorkspaceRootRequest，等待Reply结果；停止或回复丢失时返回503，目录以World中实际运行的Workspace为准。
        取得owned根路径后在持有AxumWorkGuard的受监督blocking读取中调用read_workspace_file；仅读取工作目录内的普通文件，任务和历史保持原样。文件响应由同一Axum普通HTTP生命周期监督，读取使用自有路径，World和数据库保留在原作用域。
        成功返回200、准确Content-Type、Content-Length、Cache-Control: no-store、X-Content-Type-Options: nosniff；GET直接返回文件原始字节流，省略base64包装；HEAD只返回相同响应头。
        路径或编码格式错误400，越界、符号链接或权限受限403，Workspace或文件缺失、普通文件类型检查失败404，关闭中的Workspace409，服务停止503，其他读取失败500。仅支持安全锚定打开，Unix和Windows以外的目标返回501。错误正文为空，主机路径仅留在服务端。
        接口仅提供按请求读取单个文件的GET和HEAD。写入、目录浏览、自动文件监控、条件缓存和分段读取（206）均在接口范围外。带Range的GET仍返回200和完整文件。
read_workspace_file(root: PathBuf, path: String, head_only: bool) -> Result<Response, StatusCode>
    行为：handler先核对原始URI编码，Path extractor只解码一次，本函数直接使用已解码路径。编码错误、NUL、反斜杠、绝对路径、盘符及解码后.或..目录段均触发校验错误。编码后的分隔符同样参与分段校验。
        以实际project_root为锚点打开目录，按平台验证并打开相对路径。根下的符号链接及特殊文件触发错误。starts_with仅检查路径前缀，文件归属以目录句柄相对打开的结果为准，检查与打开之间发生路径替换时仍须保证最终文件位于根内。
        project_root按实际配置解析，是唯一读取根，独立于数据根、Agent目录、Driver UI和平台静态资源。
        Unix与Windows打开成功后取得该句柄长度，GET用tokio File及ReaderStream流式读取并take该长度，HEAD只构建响应头，文件Body留空；类型按扩展名静态映射，默认application/octet-stream。

validate_workspace_file_path(path: &str) -> Result<(), StatusCode>
    行为：空路径、绝对路径、反斜杠、NUL、盘符、空段及.段400，..段403；直接校验经过一次解码的相对路径。
open_workspace_file(root: &Path, path: &str) -> Result<File, StatusCode>--Unix
    行为：打开根目录句柄，按路径段以fstatat(AT_SYMLINK_NOFOLLOW)核对类型，再以openat(O_NOFOLLOW|O_CLOEXEC|O_NONBLOCK)逐级打开，目录段额外要求O_DIRECTORY；符号链接及特殊文件（含FIFO和设备）在读取前返回错误；最终再次确认普通文件。
open_workspace_file(root: &Path, path: &str) -> Result<File, StatusCode>--Windows
    行为：拒绝设备名、备用数据流、非法字符和带尾随空格或点的路径段。以BACKUP_SEMANTICS和OPEN_REPARSE_POINT取得根目录句柄并核对属性。NtOpenFile以该句柄为RootDirectory和UTF-16相对路径执行同步只读打开，OBJ_DONT_REPARSE禁止跟随中间及末级重解析点。核实最终句柄为普通文件，重解析点返回403。
workspace_file_status(error: io::Error) -> StatusCode
    行为：路径缺失或目录段类型错误404，权限受限及ELOOP403，其余IO失败500；HTTP错误正文为空。

ws_handler(State(state): State<DtoState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Future<Output = Response>
    行为：评估入口策略和退出状态，通过state.clients.allocate取得真实连接、唯一ClientReceiver及取消能力；升级任务持有AxumWorkGuard。
        WebSocket消息与帧大小均设置usize::MAX，覆盖Axum/Tungstenite默认字节上限；JSON字段语义仍由protocol校验。

dispatch_payload(state: &DtoState, payload: DtoPayload)
    行为：Server在当前连接内按枚举分派，DTO包装仅留在Server，World接收领域事件。resource.req交给resources进行异步只读查询，workspace.rename/agent.rename交给rename_alias进行数据库别名事务，其余转换为领域请求或查询；原reply继续沿领域执行链回复；agent.start/stop/archive按各自事件分派，重启依次调用agent.stop和agent.start。

handle_abort_control(world: &mut World, event: AbortTurnControl)
    行为：认领原请求，校验真实Client、Agent及turn，调用WorldAgentExt的统一turn入口及相关领域取消能力；原oneshot回复。

projection::address(world: &World, entity: Entity) -> Option<String>
projection::workspace(world: &World, entity: Entity) -> Option<(WorkspaceInfoDto, u64)>
    行为：一次borrow数据库提交快照，投影metadata.alias与agents并返回同一revision；地址、project_root和运行state直接取自同一实体组件。投影仅读取内存快照和组件，独立于SQL查询。
projection::agents(world: &World) -> Vec<AgentStateDto>
    行为：读取当前Agent组件的workspace/state/sync_payload()及已挂载的Tools、ToolTasks、推理公共信息；状态只取Starting/Running/Closing，独立于目录类别和任务returned。turn独立发布，creator取Agent.parent地址和task_id，运行会话取Agent.instance。error只投影parent任务的公开错误，Agent自身省略fault字段。
projection::turn(world: &World, entity: Entity) -> Option<AgentTurnStateDto>
projection::tasks(address: String, tasks: Vec<ToolTaskSnapshot>) -> AgentTaskStateDto
    行为：仅服务req只读查询，从所属领域共享状态取得完整快照。观察、脚本cursor保持原状，sync和IO调查独立执行。

state_source<T>(clients: Clients, targets: Arc<[ClientSelector]>, key: SyncKey, view: &View<T>, encode: impl Fn(T) -> Result<Arc<ClientFrame>, ClientPrepareError> + Send + Sync + 'static) -> SyncContext<T>
    行为：prepare只捕获view的Weak，升级后在短锁读取同版本owned快照，实际读取和编码在ClientReceiver监督的blocking worker执行。
update<T>(view: &View<T>, context: &SyncContext<T>, value: T)
    行为：短锁比较实际值，变化才递增版本，释放锁后直接publish，独立于事件和World帧。
initialize_agent_sources(world: &mut World)
    行为：DTO首次安装时处理已有Agent，之后只由实际生命周期notify创建/关闭观察。
get_or_create_agent_context(world: &mut World) -> AgentUpdateContext
install_resource_bindings(world: &mut World, context: AgentUpdateContext)
    行为：复用装配层现存能力，独立DTO测试缺少该能力时从同一Clients构造并插入typed工厂。
refresh_ui_watch(world: &mut World, entity: Entity, ui_path: Option<PathBuf>) -> Vec<AgentObservationWait>
refresh_record_watch(world: &mut World, entity: Entity) -> Vec<AgentObservationWait>
    行为：只在SourcesInstalled回调绑定实际AgentStorage及显式ui_path；路径和数据库共享身份相同时复用现有绑定。先订阅真实来源再取初始快照，旧来源失效、取消并返回真实完成等待，新来源持AxumWorkGuard。
        UI/记录监控直接取得AsyncRuntimeHandle，spawn提交owned Future<Output=()>；调用方await tokio::spawn的监控结果，join失败映射DtoAsyncError(error.to_string())，失败用tracing诊断。UI、记录、设置和Workspace监控提交被拒时移除本次登记并记录诊断，任务释放工作凭证。
        ui_path来自Driver创建注入方法的可信宿主材料，独立于tool_path、Workspace目录和配置内容；持久化来源从实际AgentStorage取得。
        read、req/res与重复ready沿用现有监控，SourcesClosing须等待已返回的完成句柄。
        refresh_record_watch同时订阅storage_core::subscribe_usage，注册按地址区分的agent.usage.sync来源，snapshot从watch读取同版本完整值，encode经usage_dto、encoded投影。外层监督任务持MonitorCompletionGuard与AxumWorkGuard，tokio::join!等待记录监控与独立用量监听。用量监听只在changed后publish实际revision，独立于记录批次进度；共享取消和服务退出信号。
usage_dto(v: storage_core::AgentTokenUsage) -> AgentTokenUsageDto
    行为：投影五个累计计数，revision由调用方置于消息顶层。
encoded(message: ServerMessage) -> Result<Arc<ClientFrame>, ClientPrepareError>
    行为：用协议编码完整状态帧，失败映射TooLarge。
stop_ui_watch(world: &mut World, entity: Entity) -> Vec<AgentObservationWait>
stop_record_watch(world: &mut World, entity: Entity) -> Vec<AgentObservationWait>
refresh_settings_watch(world: &mut World, entity: Entity) -> Vec<AgentObservationWait>
stop_settings_watch(world: &mut World, entity: Entity) -> Vec<AgentObservationWait>
    行为：移除并失效对应source、请求取消，返回Completion等待；Agent生命周期真实await之后才能宣告资源释放。
run_ui_watch(context: UiMonitorContext) -> Future<Output = Result<(), DtoAsyncError>>
    行为：先挂notify观察再初读实际ui_path，覆盖文件及目录新增、删除和原子替换；过滤Access和目标以外的路径，连续构建变更在安静窗口合并。
        稳定变化由blocking worker读取完整UI集合，更新版本化UiDelivery并经同一SyncContext直投StateKey，仅在revision或错误变化时发布。
        只监控本次实际UI目录，来源替换后只使用新目录；取消后仍等待当前文件worker和monitor真实结束，再完成MonitorCompletion。
run_record_watch(context: RecordMonitorContext) -> Future<Output = Result<(), DtoAsyncError>>
    行为：先取得record_changes接收端和当前真实高水位作为初始position，从该位置之后开始投递；等待实际COMMIT的watch高水位，只对新增sequence执行有界索引查询。
        通知合并时持续按真实sequence追齐，所有批次保持升序；read_logs在阻塞线程生成有序帧，经同一Clients.send_scoped直接选择当前接收者，投递独立于ECS同步事件，追齐后等待下一次提交通知。
        取消时停止新读取，等待在途blocking读取结束后完成monitor；来源替换使用独立active标记，每批只投递到原实例。
read_logs(storage: &AgentStorage, address: &str, position: u64, high: u64) -> Result<(u64, Option<Arc<ClientFrame>>), DtoAsyncError>
    行为：只读取(position, high]区间内的日志，每批最多50条；结果为空时返回high与None。否则编码agent.log.sync，返回末条序号和帧。读取或编码失败时监控任务保留游标、诊断并重试。
install_model_config_monitor(world: &mut World)
    行为：取得实际ModelConfigFile；来源缺失时直接返回。使用同一Clients及固定webui目标建立model.config.sync的state_source，来源view与SyncContext同归ModelConfigSource；直接调用AsyncRuntimeHandle::spawn提交持AxumWorkGuard的任务，await watch_model_config的任务结果及join错误并以tracing报告。提交失败时移除ModelConfigView并记录诊断。
watch_model_config(source: ModelConfigView) -> Future<Output=Result<(),String>>
    行为：notify观察文件父目录NonRecursive，只接受目标来源路径的实际变更及观察错误，忽略Access和其他文件；先挂观察再初读，AtomicBool/Notify合并脏信号，顺序await read，闲时等待；取消仍等待当前文件worker完成，监控独立于ECS同步事件和World帧。
ModelConfigView::read(&self) -> Future<Output=Result<String,ProtocolErrorDto>>
ModelConfigView::replace(&self, content:String) -> Future<Output=Result<(),ProtocolErrorDto>>
ModelConfigView::refresh_locked(&self) -> Future<Output=Result<String,ProtocolErrorDto>>
    行为：operations锁统一串行监控/查询/修改；调用inference的read/load能力取得原文与最近校验路由，通过RuntimeEventSender发送ModelRoutesLoaded，等待Reply确认后更新来源；停止或回复丢失返回Closed。来源校验失败时发送空路由，清空旧模型路由。
        原文读取成功即可供编辑，语义校验失败的文本也可编辑；读取失败发布content=None及error。视图实际变化经update直接提交SyncContext，初始None/None表示待读取。
        replace先await inference的完整校验和原子写入能力，成功后refresh_locked，再完成请求；校验/写入失败返回原错误。
rename_alias(state: &DtoState, ticket: Arc<Ticket>, workspace: String, rename: Rename, reply: PreparedReply<(), WorkspaceError>)
    行为：workspace.rename认领Prepared<WorkspaceRenameDto, (), WorkspaceError>；agent.rename认领Prepared<AgentRenameDto, (), WorkspaceError>，校验真实Client和完整Workspace实体。
        Workspace须Running；克隆database、owned参数及AxumWorkGuard，由Server提交tokio::spawn，再在spawn_blocking调用rename_workspace_alias或rename_agent_alias。
        Agent只按所属Workspace数据库中的agent_id定位，独立于运行实体；normal、temporary、archived及尚待启动的登记都可修改。
        仅通过原reply回复数据库确认结果，沿用现有System和事件。客户端断开后继续完成已受理事务，等待worker结束后释放guard。
        成功只返回()；失败映射InvalidRequest、WorkspaceMissing、AgentRecordMissing、StateRejected或实际数据库错误。sync与原result独立交付，顺序取决于实际调度。
        Agent别名为必填nullable参数，None清空；node、目录、Driver参数和任务状态保持原样；仅在值变化时发布同步。

resources(state: &DtoState, request: Prepared<ResourceQueryDto, Vec<ResourceInfoDto>>)
    行为：认领Prepared<ResourceQueryDto, Vec<ResourceInfoDto>>，校验真实已注册Client，克隆address::ResourceRoots及AxumWorkGuard。
        以tokio::spawn提交持guard的Future，再用spawn_blocking调用address::query_resources；将owned条目转为协议字段，显式提供nullable tool_path。
        目录读取、worker或UTF-8路径转换失败通过原reply返回ResourceReadFailed并省略resources；成功返回完整列表，匹配数为零时返回[]。
        Server从state.roots克隆装配时的根路径，缺失返回ResourceQueryUnavailable；任务使用自有数据，独立于World帧直接回复网络请求。
model_config<T, R, F>(state: &DtoState, request: Prepared<T, R>, operation: impl FnOnce(ModelConfigView, T) -> F)
    行为：校验真实注册Client，克隆ModelConfigView并取得AxumWorkGuard；用tokio::spawn执行read/replace，原oneshot回复。
install_workspace_monitor(world: &mut World)
    行为：DTO首次安装时，对已有Workspace调用Installed并发布当前rows；后续仅由领域探针驱动。
Workspace Installed回调中的spawn异步任务
    行为：subscribe_changes后先borrow_and_update当前确认快照，再等待changes.changed/cancel/lifetime；在同一视图锁下更新owner的metadata.alias及agents并publish，保留运行state。
        组件Changed投影也读取同一数据库确认快照，保留已提交的alias和登记列表。整个Workspace快照按同来源revision过滤迟到值。
        WorkspaceWatch保存实际database、active及cancel；Closing/Removed移除watch时先失效active再cancel。工作Future持AxumWorkGuard，退出后释放。
run_settings_watch(context: SettingsContext) -> Future<Output = ()>
    行为：绑定实际AgentStorage的settings_path，目录缺失时观察可用的父来源并报告读取状态；观察父目录以覆盖原子替换、删除及恢复；先订阅再读取，过滤Access与目标以外的路径，读取在blocking worker执行。
        配置内容是Driver自定义值，仅通过storage_core既有CONFIG读取入口做通用语法验证和发布；alias、模型、归档和启动规则的解释及热更新执行归Driver。
        配置正文只通过CONFIG查询直接读取当前来源。监控只记录来源读取状态和去重的tracing诊断，配置正文仅按需读取，省略正文sync和持久缓存。
        Agent关闭或来源替换先取消，再等待当前worker和监控实际完成。

```

私有：
```text
serve_connection(state: DtoState, connection: ConnectionId, socket: WebSocket, pushes: ClientReceiver, cancel: CancellationToken) -> Future<Output = ()>
    行为：
        持有唯一socket读写端和FuturesUnordered<ReplyFuture>，等待普通请求、原oneshot结果、唯一出站队列及退出。
        仅Json回复交trace_response检查失败；AgentUiNotReady用warn，其余失败用error，只记录连接、请求id、路由、code及固定说明，省略message、details和原帧。解析失败只由invalid_reply尝试恢复响应，随后丢弃原请求，诊断路由为protocol。
        Ordered帧先检查可选来源active，再保持入队顺序发送；正常生成结束时accepting=false，保留已入队full；StateKey从同一ClientReceiver取最新pending来源，失效来源直接跳过。
        来源prepare持有可独立读取的Arc状态，受监督的blocking worker独立于World完成必要IO和编码。
        每连接至多准备一个状态快照，准备期间继续接收请求、控制帧及取消，worker数量受每连接并发上限约束。
        完成快照后核验source epoch、revision及协议字段合法性，整体编码支持任意字节长度；旧来源或已发送版本跳过，实际发送由唯一writer串行进行。
        状态更新在准备期间可合并为一个新的StateKey；有序chunk及记录逐项保留。
        入队Full/Closed按ClientSender规则取消慢连接；编码或预算错误直接记录诊断并关闭受影响连接。
        退出先clients.remove，关闭队列、清空pending和请求等待，等待本连接真实准备worker结束，再发送一次ClientDisconnected并释放guard。

prepare_request(state: &DtoState, connection: ConnectionId, message: ClientMessage, original: Value) -> Result<ReplyFuture, Value>
    行为：
        从唯一Clients.claim取得ticket，创建具体领域Result的原oneshot。serve_connection经parse_routed_message取得的original在等待回复期间仅保留type、id和message.address，省略完整Block内容。
        普通请求在连接内调用dispatch_payload，提交领域事件或直接查询；中止只发送AbortTurnControl；注册只携带ConnectionId及自报标签，共用sender和网络注册表。
        注册成功后Client领域在Clients共享槽位原子发布身份；注册结果投影为client={name,client_type}。
        Agent操作使用AgentOperation持有目标地址和GatewayAction。标准消息Vec<AgentMessageDto>经serde转换为MessageSequence，请求与结果的消息均省略sequence；evaluate先Expression::parse再构造MessageAction::Evaluate，tool.call仅构造MessageAction::Execute(Arc<Invocation::ToolCall { turn }>, messages)，转换失败返回InvalidRequest。
        其余请求按字段构造HostAction::Send(至少一条消息的User批次)/DriverSend(value)/Create { blocks: vec![block] }/Set/Append/Snapshot { name }/Snapshots/Restore { id }/ConfigGet/ConfigSet/ConfigDelete/SetModel/StartTurn/FinishTurn/ImportTool；ImportTool.address取locator，保留目标Agent地址。
        AgentBlockRead、AgentBlockEdit经operation!将address与GatewayAction::Host配对，分别构造HostAction::BlockRead { block }、BlockEdit { block, index, revision, messages: messages(m.messages)? }。沿用消息转换，保留空数组或单条替换；DTO将版本比较交给网关。网关返回的BlockConflict经operation_error保留同名code。
        AgentConfigRead、AgentConfigUpdate和AgentWrapperSet同样用operation!构造GatewayAction::Host，分别传HostAction::ConfigRead、ConfigUpdate { content, revision }和SetWrapper(alias)。配置原样传递，运行时选择仅作用于当前运行实例；operation_result将HostOutput::Value原样放入data。
        一次性回复沿原oneshot交付。
        workspace.create/delete按原reply转交CreateWorkspace/DeleteWorkspace；agent.start按Existing/New构造StartWorkspaceAgent<ToolExecuteResponse, ToolError>并原样转交reply，agent.stop/archive对应StopAgent/ArchiveAgent。
        workspace.rename只修改展示别名，地址保持原样。agent.start在网络层只发起Driver工具调用，Agent持久化组件准备与实体创建由领域层负责。
        客户端断开取消本连接token及网络等待，已经受理的业务由所属监督等待实际收口。
        UI查询沿原oneshot返回观察状态；base64和wire编码保持在网络边界。

request<T, R, E, P: Into<ReplyBody>>(ticket: Arc<RequestTicket>, wrap: fn(Prepared<T, R, E>) -> DtoPayload, input: T, response: &str, project: impl FnOnce(R) -> Result<P, ProtocolErrorDto> + Send + 'static, original: Value) -> (DtoPayload, ReplyFuture)
    行为：原接收端与纯投影组成ReplyFuture，原发送端交给具体领域。Host操作及UI查询成功投影为完整ServerMessage，直接返回Typed；Message操作对已校验编码器调用finish后返回Encoded；其余成功字段及全部错误由frame组装，按响应类型补address，返回Json。
dispatch<T: IntoEvent>(state: &DtoState, request: T)
    行为：into_event成功后发送领域请求事件；此入口只受理业务请求，sync独立投递。
query<T, R>(state: &DtoState, r: Prepared<T, R>, read: impl FnOnce(&DtoState, &T) -> Result<R, ProtocolErrorDto>)
    行为：校验真实Client及目标后只读并完成原reply。agent.usage.req读取活跃AgentStorage的token_usage内存快照，成功投影revision及usage，失败省略统计，响应保留address及原请求id。
records<T>(state: &DtoState, r: RecordRequest<T>, read: fn(&AgentStorage, RecordRange) -> Result<RecordPage<T>, StorageError>)
    行为：克隆实际AgentStorage及分页范围，用tokio::spawn提交持AxumWorkGuard的单元Future；await spawn_blocking调用对应分页core函数，join失败映射StorageErrorKind::WorkerFailed，仅通过原reply返回分页结果或错误。

agent_ui(state: DriverUiState) -> Result<Option<Arc<DriverUiBundle>>, ProtocolErrorDto>
    行为：按实际Agent实体仅读取SourcesInstalled绑定的UI来源已有观察状态，待就绪时返回AgentUiNotReady。该查询独立于旧AgentResources组件。

project_agent_ui(value: Option<Arc<DriverUiBundle>>) -> Result<Option<AgentUiBundleDto>, ProtocolErrorDto>
    行为：保持原字节、排序相对路径、媒体类型、entry及内容revision，data使用标准base64。validate_ui_bundle失败映射PathInvalid；查询将结果移入AgentUiRes，同步移入AgentUiSync，均直接使用目标信封。
build_ui_delivery(address: &str, state: DriverUiState) -> UiDelivery
    行为：投影完整稳定UI集合或错误并编码一次，内容key去重；内部单调版本负责时序，revision仅表示内容摘要。
client(state: &DtoState, connection: ConnectionId) -> Result<Arc<ClientIdentity>, ProtocolErrorDto>
    行为：从state.clients共享槽位取得registered身份与发送器，发送器有效且取消token存活时返回Arc身份；连接待注册、关闭或已取消时返回Unregistered。
target(state: &DtoState, address: &str) -> Result<Entity, ProtocolErrorDto>
agent(state: &DtoState, address: &str) -> Result<Entity, ProtocolErrorDto>
workspace_target(state: &DtoState, address: &str) -> Result<Entity, ProtocolErrorDto>
    行为：target用state.addresses.resolve解析完整Entity；agent与workspace_target分别核对AgentQueries及WorkspaceSyncBinding中的实体归属，StopAgent始终使用首次解析的entity。
deliver<R, E>(reply: &PreparedReply<R, E>, result: Result<R, E>)
reject<T, R, E: BoundaryError>(request: Prepared<T, R, E>, failure: ProtocolErrorDto)
    行为：只认领原oneshot发送端一次。
encode_response(value: ReplyBody) -> Option<String>
    行为：Encoded直接移交完整字符串；Typed借用ServerMessage调用encode_server_message；Json先严格反序列化为ServerMessage再调用同一编码入口。失败返回None，连接按1007关闭。
invalid_reply(text: &str) -> Option<Value>
frame(kind: &str, id: &str, result: Result<Value, ProtocolErrorDto>) -> Value
    行为：成功对象字段移入信封，其他类型返回Null并触发编码失败；失败保留error。
agent_operation(state: &DtoState, r: AgentOperation)
    行为：client校验注册身份，agent以AddressIndex解析并检查AgentQueries，在启动任务前绑定Entity。取当前ClientSender.cancel_token，构造ExecutionSource::External { identity: client:<connection_id>:<name>, cancel }，identity超过512字节时返回错误。
        tokio::spawn任务持AxumWorkGuard和ticket；使用request_id(ticket)作为网关请求id，按Host或Message分别await gateway.host_with_id或call_with_id，传入绑定来源、目标及同一取消token。Host成功返回OperationOutput::Host；Message成功结果经spawn_blocking调用try_map_loaded，逐条Arc::unwrap_or_clone后调用into_json转移元数据并交给MessageResultEncoder.push校验编码，await后返回OperationOutput::Messages，worker或物化编码失败返回ExecutionFailed；断开或取消后仍等待网关实际回复，再deliver原oneshot。
operation_error(failure: MessageFailure) -> ProtocolErrorDto
    行为：kind转code，摘要限512字节，完整失败对象保留在details。
operation_result(kind: AgentOperationResultKind, id: String, output: HostOutput) -> Result<ServerMessage, ProtocolErrorDto>
    行为：operation!将原请求type追加.result解码成kind，保留原id。已物化Message仅转一次Value数组，转换失败返回ExecutionFailed；已有Value直接移入data，组装AgentOperationResult。invalid_reply识别相同AgentOperationResultKind，已知请求的参数校验失败时回复InvalidRequest。
log_record(value: StoredAgentLog) -> Value
clean_internal(value: &mut Value)
    行为：保持原网络type/id、规范持久内容及真实sequence，内部VM元数据仅在网络边界过滤。
```

# types

## 类型

公开：
```text
TaskObserverBinder = Arc<dyn Fn(Entity, String, &tool_core::ToolTasks) + Send + Sync>
TaskSyncInstaller(TaskObserverBinder)：Resource + Clone
ToolChangeObserver = Arc<dyn Fn(Vec<(String, tool_resource_core::ToolEntry)>) + Send + Sync>
ToolObserverFactory：Clone，普通类型，独立于Resource
    bind: Arc<dyn Fn(Entity) -> ToolChangeObserver + Send + Sync>
    for_owner(&self, owner: Entity) -> ToolChangeObserver
DtoSyncBindings
    agent: AgentUpdateContext
    workspace: workspace_core::WorkspaceUpdateContext
    workspace_binding: WorkspaceSyncBinding
    tasks: TaskObserverBinder
    tools: ToolObserverFactory
    models: inference_core::ModelObserverFactory
    wrappers: wrapper_resource_core::WrapperObserverFactory
WorkspaceSyncBinding：Resource + Clone
    updates: workspace_core::WorkspaceUpdateContext
    views: Arc<WorkspaceViews>
    workspaces(&self) -> Vec<WorkspaceInfoDto>
        行为：克隆rows后释放锁，按各数据库watch补入较新提交的别名和记录，按地址排序。
    contains(&self, entity: Entity) -> bool
        行为：按完整Entity查找rows。
    running_database(&self, entity: Entity) -> Result<WorkspaceDatabase, WorkspaceError>
        行为：缺失返回WorkspaceMissing，closing时返回StateRejected；其余情况仅running可克隆数据库句柄，其他状态返回StateRejected。

```

私有：
```text
ModelFileSnapshot
    content: Option<String>
    error: Option<ProtocolErrorDto>
ModelConfigSource
    file: ModelConfigFile
    view: View<ModelFileSnapshot>
    sync: SyncContext<ModelFileSnapshot>
    operations: tokio::sync::Mutex<()>
    world: RuntimeEventSender
    lifetime: AxumLifetime
    Drop：关闭sync来源
ModelConfigView(Arc<ModelConfigSource>)--Resource、Clone
DtoState
    gateway: execution_core::ExecutionGateway
    addresses: Arc<AddressIndex>
    agents: AgentQueries
    workspaces: WorkspaceSyncBinding
    roots: Option<ResourceRoots>
    models: Option<ModelConfigView>
    events: RuntimeEventSender--文件请求、业务请求和连接生命周期
    ingress: IngressPolicy
    clients: Clients
    lifetime: AxumLifetime
    impl Resource + Clone
ReplyBody = Json(Value) | Encoded(String) | Typed(Box<ServerMessage>)--分别实现From<Value>及From<ServerMessage>
ReplyOutput
    value: ReplyBody
    request: Value
ReplyFuture = Pin<Box<dyn Future<Output = ReplyOutput> + Send>>
Ticket = RequestTicket
PreparedReply<R, E> = Arc<Mutex<Option<oneshot::Sender<Result<R, E>>>>>
Prepared<T, R, E = ProtocolErrorDto>
    ticket: Arc<Ticket>
    input: T
    reply: PreparedReply<R, E>
WorkspaceRootRequest { workspace: String, reply: Reply<Result<PathBuf, StatusCode>> } impl Event
ModelRoutesLoaded { routes: ModelRoutes, reply: Reply<()> } impl Event + Clone
RecordRequest<T> = Prepared<AgentRecordsQueryDto, RecordPage<T>, StorageError>
GatewayAction：Host(execution_core::HostAction) / Message(execution_core::MessageAction)
OperationOutput = Host(execution_core::HostOutput) | Messages(MessageResultEncoder)
AgentOperation = Prepared<(String, GatewayAction), OperationOutput>
DtoPayload：枚举，网关操作共用AgentOperation(AgentOperation)，其余与ClientMessage除AgentTurnAbort之外的变体同名，每个变体持有对应的具体Prepared；日志分页使用RecordRequest。
AbortTurnControl
    request: Arc<Mutex<Option<Prepared<AgentTurnAbortDto, ()>>>>
    impl Event + Clone
IntoEvent
    type Event: core_plugin::Event
    into_event(self, state: &DtoState) -> Result<Self::Event, ()>
RegisterClientDto(Prepared<RegisterConnectionDto, RegisteredClient, ClientError>)
CreateWorkspaceDto(Prepared<WorkspaceCreateDto, Entity, WorkspaceError>)
DeleteWorkspaceDto(Prepared<WorkspaceTargetDto, (), WorkspaceError>)
AgentStartDto(Prepared<AgentStartInputDto, tool_core::ToolExecuteResponse, tool_core::ToolError>)
    行为：Existing和New都经workspace领域；New的node_name/alias仅放在arguments内。
AgentStopDto(Prepared<AgentTargetDto, (), agent_core::AgentError>)
AgentArchiveDto(Prepared<AgentArchiveInputDto, (), workspace_core::WorkspaceError>)
    impl IntoEvent
BoundaryError
    boundary(value: ProtocolErrorDto) -> Self
    external(self) -> ProtocolErrorDto
SyncObservations：Resource
    records: BTreeMap<Entity, RecordWatchSlot>
    ui: BTreeMap<Entity, UiWatchSlot>
    行为：只持监控归属和查询能力，独立于每连接全量投影及每帧发送位置。
SettingsObservations(BTreeMap<Entity, SettingsSlot>)：settings模块私有Resource
SettingsSlot
    storage: AgentStorage
    path: PathBuf
    cancel: CancellationToken
    completion: Arc<MonitorCompletion>
    impl Drop：cancel；完成由monitor实际退出通知。
SettingsContext
    storage: AgentStorage
    path: PathBuf
    cancel: CancellationToken
    lifetime: AxumLifetime
    guard: AxumWorkGuard
    completion: MonitorCompletionGuard
UiWatchSlot
    completion: Arc<MonitorCompletion>
    ui_path: PathBuf
    address: String
    watch: DriverUiWatch
    sync: SyncContext<UiDelivery>
    impl Drop：失效source并取消watch。
RecordWatchSlot
    usage: SyncContext<storage_core::AgentTokenUsage>
    completion: Arc<MonitorCompletion>
    storage: AgentStorage
    cancel: CancellationToken
    active: Arc<AtomicBool>
    impl Drop：关闭usage来源、active=false并取消monitor。
UiMonitorContext
    completion: MonitorCompletionGuard
    monitor: DriverUiMonitor
    watch: DriverUiWatch
    lifetime: AxumLifetime
    guard: AxumWorkGuard
RecordMonitorContext
    storage: AgentStorage
    address: String
    clients: Clients
    targets: Arc<[ClientSelector]>
    active: Arc<AtomicBool>
    changes: RecordChanges
    position: RecordWatermarks
    cancel: CancellationToken
    lifetime: AxumLifetime
UiDelivery
    key: UiDeliveryKey
    frame: Arc<str>
UiDeliveryKey
    Initializing | Missing | Ready(String) | Failed { code: String, message: String }
View<T> = Arc<Mutex<(u64, T)>>
AgentViews
    clients: Clients
    targets: Arc<[ClientSelector]>
    view: View<Vec<AgentStateDto>>
    sync: SyncContext<Vec<AgentStateDto>>
    turns: Mutex<BTreeMap<Entity, TurnView>>
    install_sources(&self, world: &World, owner: Entity)
        行为：在Installed和SourcesInstalled时取得任务快照源、存储和UI观察句柄写入TurnView；SourcesClosing清空能力，Removed时移除TurnView。
AgentQueries(Arc<Mutex<Weak<AgentViews>>>)：Clone + Default，AgentUpdateContext的World回调绑定同一AgentViews
    views(&self) -> Option<Arc<AgentViews>>
        行为：升级共享弱引用。
    agents(&self) -> Vec<AgentStateDto>
        行为：克隆当前同步列表，视图缺失时返回空列表。
    contains(&self, entity: Entity) -> bool
        行为：检查turns是否包含完整实体标识。
    turn(&self, entity: Entity) -> Option<AgentTurnStateDto>
        行为：克隆该实体的当前回合投影。
    tasks(&self, entity: Entity) -> Option<AgentTaskStateDto>
        行为：取地址和快照源，释放turns锁后读取任务并调用projection::tasks。
    storage(&self, entity: Entity) -> Option<AgentStorage>
        行为：取得该实体的存储句柄克隆。
    ui(&self, entity: Entity) -> Result<Option<Arc<DriverUiBundle>>, ProtocolErrorDto>
        行为：实体缺失返回AgentMissing，待绑定时按Initializing处理，调用agent_ui转换观察状态。
AgentSources
    tasks: Option<TaskSnapshotSource>
    storage: Option<AgentStorage>
    ui: Option<DriverUiWatch>
TurnView
    view: View<AgentTurnStateDto>
    sync: SyncContext<AgentTurnStateDto>
    sources: AgentSources
WorkspaceViews
    rows: Mutex<BTreeMap<Entity, WorkspaceView>>
    view: View<Vec<WorkspaceInfoDto>>
    sync: SyncContext<Vec<WorkspaceInfoDto>>
    sources: Mutex<BTreeMap<Entity, WorkspaceWatch>>
WorkspaceView
    closing: bool--Closing时标记，Installed时解除
    database: workspace_core::WorkspaceDatabase
    revision: u64
    row: WorkspaceInfoDto
    project(&mut self, database: WorkspaceDatabase, row: WorkspaceInfoDto, revision: u64)
        行为：保存World投影；同连接旧revision只更新运行字段，保留较新的alias、agents和revision。
    apply_snapshot(&mut self, database: &WorkspaceDatabase, snapshot: WorkspaceRecordsSnapshot)
        行为：仅相同连接且版本大于或等于当前版本时更新alias、agents和revision，保留运行字段。
WorkspaceWatch
    database: workspace_core::WorkspaceDatabase
    active: Arc<AtomicBool>
    cancel: CancellationToken
    impl Drop：active=false并cancel；异步循环只捕获WorkspaceViews Weak。
MonitorCompletion
    done: AtomicBool
    changed: Notify
    wait(self: Arc<Self>) -> AgentObservationWait
MonitorCompletionGuard(Arc<MonitorCompletion>)
    impl Drop：真实monitor Future结束才设done并通知等待者。
DtoAsyncError(String)：Clone + Debug，监控调用方持有错误及join映射
```

# 持有关系

```text
compose
├── 唯一Clients Arc槽位
├── DTO具体编码函数及typed probe工厂
│   ├── Workspace组件探针及数据库确认提交监控
│   ├── Agent/Turn/Tools/Wrapper/Model公共信息统一入口
│   ├── Task创建、输出、Return、错误、移除统一入口
│   ├── 创建时传入的UI目录磁盘监控
│   ├── 成功提交驱动的持久记录监控及独立用量快照同步
│   └── 推理chunk/full执行链
└── 所有发送源直接遍历Clients并投递ClientSender
    └── 每连接唯一有界出站队列 → Axum唯一writer → WS

World DTO
├── workspace_root_system：实际工作目录
├── model_routes_system：模型路由投影
└── abort_control_system：中止控制

Server → DtoState → ExecutionGateway、共享地址索引、Clients、AgentQueries、WorkspaceSyncBinding及资源根和模型配置访问能力
└── dispatch_payload → 直接发送领域事件或读取已绑定来源 → 原ReplyFuture
```
