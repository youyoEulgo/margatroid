# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，仅列出含定义的模块。
类型、函数使用二级标题；列出字段、签名及直接行为。
System分别列出处理事件、接收异步结果、提交任务与产出事件，使用Rust类型和函数名；空项使用None。
省略Rust Attribute；持有关系使用树形图。
```

# 板块格式

```text
# lib         core/src/lib.rs；core/src/pending.rs；core/src/sync.rs；plugin/src/lib.rs  配置、在途工作凭证、更新上下文与插件安装
# components  core/src/components.rs  Workspace工作区组件
# events      core/src/events.rs  工作区生命周期契约
# system      plugin/src/system.rs  事件收集与路由
# handler     plugin/src/handler.rs  生命周期编排
# types       plugin/src/types.rs  私有完成事件
# types pub   core/src/types.rs；core/src/database.rs  状态、定义、数据库与操作凭证
# error       core/src/error.rs  Workspace错误
```

# lib

## 类型

公开，定义于workspace_core：
```text
WorkspaceConfig：工作区运行配置，公开Resource
    root: PathBuf--Workspace目录根路径
    impl Resource for WorkspaceConfig

WorkspaceUpdateContext：Workspace组件生命周期探针，公开Resource
    publish: Arc<dyn Fn(&mut World, Entity, WorkspaceUpdateKind) + Send + Sync>--装配方注入，客户端依赖留在装配层
    new(publish: impl Fn(&mut World, Entity, WorkspaceUpdateKind) + Send + Sync + 'static) -> Self
    notify(&self, world: &mut World, owner: Entity, kind: WorkspaceUpdateKind)
        行为：plugin的统一入口在组件安装、状态实际变化或实体移除时同步调用注入回调，直接完成同步通知。
    impl Resource + Clone

WorkspacePendingWork：初始化加载及已受理创建的完成观察，独立Resource
    shared: Arc<Mutex<WorkspacePendingState>>
    begin_load(&self) -> Option<WorkspaceWorkToken>
        行为：只受理一次初始化加载；首次提交前load_completed=false，重复请求返回None。
    begin_create(&self) -> WorkspaceWorkToken
        行为：登记一项已认领原reply的创建；World和数据库连接由调用方管理。
    load_completed(&self) -> bool
    is_idle(&self) -> bool
        行为：加载已完成且创建计数为零时才为true；应用退出须等待此条件并清理后续安装的Workspace。
    impl Resource + Clone + Default
WorkspacePendingState：core私有
    load_started: bool
    load_completed: bool
    creates: usize
WorkspaceWorkToken：core公开句柄，内部实现私有
    shared: Arc<Mutex<WorkspacePendingState>>
    load: bool
    impl Drop
        行为：load标记加载完成，否则减少创建计数；异步任务完成后，plugin保留token到World处理完前序StartWorkspace再释放。
```

公开，定义于workspace_plugin：
```text
WorkspacePlugin：工作区插件
    root: PathBuf--插件安装时提供的Workspace目录根路径
    impl WorkspacePlugin
        install(self, app: &mut App)
            行为：校验root为绝对路径，写入独立的WorkspaceConfig及WorkspacePendingWork资源，依次注册：
                STARTUP: #[sekaio::system(always)] load_workspace_system
                UPDATE: #[sekaio::system(on(CreateWorkspace))] create_workspace_system
                UPDATE: #[sekaio::system(on(StartWorkspace, WorkspaceWorkCompleted))] start_workspace_system
                UPDATE: #[sekaio::system(on(WorkspaceCleanupResult, DeleteWorkspace))] delete_workspace_system
                UPDATE: #[sekaio::system(on(StartWorkspaceAgent<tool_core::ToolExecuteResponse, tool_core::ToolError>))] start_agent_system
                UPDATE: #[sekaio::system(on(ArchiveAgent))] archive_agent_system
```

# components

## 类型

公开：
```text
Workspace：工作区组件，定义于workspace_core
    project_root: PathBuf--工作区基础工作目录，供Driver上下文使用
    state: WorkspaceState--仅驻内存的实体运行状态
    database: WorkspaceDatabase--该Workspace数据库的访问句柄，记录所属的全部Agent
    set_state(&mut self, state: WorkspaceState) -> bool
        行为：相同状态返回false；实际修改后返回true，由plugin释放组件借用后调用WorkspaceUpdateContext::notify(Changed)。
```

# events

## 类型

公开：
```text
CreateWorkspace：工作区文件创建事件，定义于workspace_core
    address: String--工作区的完整节点地址
    alias: String--展示名称
    project_root: PathBuf--工作区基础工作目录
    reply: Arc<Mutex<Option<oneshot::Sender<Result<Entity, WorkspaceError>>>>>
    impl Event for CreateWorkspace

StartWorkspace：工作区启动事件，定义于workspace_core
    address: String--工作区实体的完整节点地址，由workspace_plugin使用address校验
    alias: String--展示名称
    project_root: PathBuf--工作区基础工作目录
    database: WorkspaceDatabase--已打开的工作区数据库句柄
    reply: Option<Arc<Mutex<Option<oneshot::Sender<Result<Entity, WorkspaceError>>>>>>--创建请求转交，加载为None
    impl Event for StartWorkspace

DeleteWorkspace：工作区删除事件，定义于workspace_core
    workspace: Entity--待删除的Workspace实体
    reply: Arc<Mutex<Option<oneshot::Sender<Result<(), WorkspaceError>>>>>--原请求的唯一回复端
    impl Event for DeleteWorkspace

StartWorkspaceAgent<R, E>：启动Driver工具调用的事件枚举，定义于workspace_core
    Existing
        workspace: Entity--所属Workspace实体，指定查询的数据库
        node_name: String--该Workspace内已登记Agent的单段相对节点名
        reply: Arc<Mutex<Option<oneshot::Sender<Result<R, E>>>>>
    New
        workspace: Entity--发起工具调用的Workspace实体
        tool_path: PathBuf--实际Driver工具入口路径
        arguments: serde_json::Value--原样传给Driver的工具调用参数
        reply: Arc<Mutex<Option<oneshot::Sender<Result<R, E>>>>>
    impl<R: Send + 'static, E: Send + 'static> Event for StartWorkspaceAgent<R, E>

ArchiveAgent：工作区Agent归档事件，定义于workspace_core
    workspace: Entity--所属Workspace实体，指定查询的数据库
    node_name: String--该Workspace内的单段相对节点名
    reply: Arc<Mutex<Option<oneshot::Sender<Result<(), WorkspaceError>>>>>--归档完成的唯一回复端
    impl Event for ArchiveAgent
```

# system

## 函数

crate公开：
```text
create_workspace_system(world: &mut World)
    处理事件：CreateWorkspace
    接收异步结果：None
    提交任务：create_workspace内直接spawn Future<Output = ()>
    产出事件：None
    行为：收到CreateWorkspace后认领唯一reply，取得WorkspaceConfig.root、事件发送器及begin_create操作token，使用AsyncRuntimeHandle::spawn提交任务；提交失败时释放token并回复DatabaseFailed。
        受理后先发送StartWorkspace或原失败reply，再通过私有WorkspaceWorkCompleted把token交给World释放。

load_workspace_system(world: &mut World)
    处理事件：None
    接收异步结果：None
    提交任务：load_workspaces内直接spawn Future<Output = ()>
    产出事件：None
    行为：在初始化schedule执行一次，调用WorkspacePendingWork.begin_load取得token，取得root和发送器后提交扫描任务；提交失败时释放token并记录错误。
        扫描成功和失败两条路径都在发完所有StartWorkspace后发送携带token的私有WorkspaceWorkCompleted。

start_workspace_system(world: &mut World)
    处理事件：StartWorkspace、WorkspaceWorkCompleted
    接收异步结果：StartWorkspace、WorkspaceWorkCompleted
    提交任务：None
    产出事件：None
    行为：先处理全部StartWorkspace，再接收私有WorkspaceWorkCompleted，take并释放其中token。现有System通过该私有事件在实体装配成功或明确失败后确认完成。

delete_workspace_system(world: &mut World)
    处理事件：WorkspaceCleanupResult、DeleteWorkspace
    接收异步结果：WorkspaceCleanupResult普通事件
    提交任务：Future<Output = ()>，通过RuntimeEventSender发送WorkspaceCleanupResult
    产出事件：None
    行为：接收DeleteWorkspace，校验目标Workspace及管理目录。管理目录须位于WorkspaceConfig.root内，project_root须在管理目录外。仅Running或Error可受理删除，记录目录后置为Deleting。Deleting时重复删除及其他受理失败均通过原reply直接回复错误。
        状态实际转为Deleting后，通过WorkspaceUpdateContext::notify(Changed)发布变化。
        同步调用Workspace.database.close_admission()及ToolTasks.close_admission()，同时关闭直接Path工具请求和Lua新建Agent的受理入口。
        克隆ToolTasks、数据库及原reply交给异步任务；提交失败时保留数据库连接和目录，置Error、通知Changed并回复CloseFailed。
        受理后先取消所有已受理任务并等待finish()，再等待database.wait_idle()确认在途创建及归档凭证全部释放。
        任一任务清理失败时，等待本轮其他已请求关闭项结束，返回清理错误并跳过wait_idle和数据库关闭。
        取消时也要等待已受理的Agent创建监督结束，保留StartAgent的reply并完成实体绑定或清理。
        await前释放World及组件借用。清理完成后发送携带完整Entity、原reply及Result<(), WorkspaceError>的WorkspaceCleanupResult普通事件。
        System确认结果事件的result成功，复核完整Entity仍对应原Workspace且状态为Deleting，再同步调用Workspace.database.close()。关闭要求在途操作计数归零，受理计数大于零时立即返回Busy。
        数据库关闭前调用WorkspaceUpdateContext::notify(Closing)，使该Workspace的数据库和任务同步来源失效；数据库关闭通知直接结束观察者。
        数据库关闭成功后销毁实体，释放全部组件，调用WorkspaceUpdateContext::notify(Removed)，再仅删除已记录的管理目录，保留project_root和共享资源。
        任务清理或数据库关闭失败时保留实体及目录，保持任务受理关闭，置为Error并通过原reply返回错误。调用WorkspaceUpdateContext::notify(Changed)发布Error状态，收到新的删除事件后可重试。
        目录删除失败时实体已销毁，原reply返回含entity_removed=true和已校验管理路径的错误。原Entity失效，实体保持销毁状态，残留目录须显式修复。
        实体销毁且目录删除完成后通过原reply返回Ok(())；所有分支均take唯一Sender，仅通过原reply回复一次。

start_agent_system(world: &mut World)
    处理事件：StartWorkspaceAgent<tool_core::ToolExecuteResponse, tool_core::ToolError>
    接收异步结果：None
    提交任务：None
    产出事件：tool_core::ToolExecuteRequest::Path
    行为：接收StartWorkspaceAgent并检查Workspace Running；Existing按Workspace内唯一node_name读取普通记录并调用database.ensure_startable(id)，New使用请求的tool_path和arguments。
        Driver工具参数为对象，提供专用node_name、alias和相对工作目录path。node_name缺省或为null时创建临时节点；显式名称须为长度大于零的单段名，前缀~temporary-仅供系统生成临时名。
        New在arguments.node_name已登记时返回错误；Existing以数据库tool_arguments为模板，保留其余Driver参数。用当前登记node_name覆盖同名参数，alias有值时覆盖alias，为空时移除旧alias。
        tool_arguments记录上次提交Agent登记时的启动调用参数。节点身份和展示别名以当前登记为准；参数仅在内存重建，数据库沿用原记录。
        Existing按记录parent_node定位原父实体。顶层记录以Workspace为父，子Agent要求原父Agent仍存在且可受理，否则保留原归属并返回错误。
        构造ToolExecuteRequest::Path，initiator为选定父实体，path和arguments取自变体材料，原reply直接转交；工具登记须重新检查initiator的ToolTasks受理门。
        同步阶段只构造并转交请求；工具执行margatroid:create_agent时统一检查Driver归属、准备Agent文件、打开Agent数据库、登记并创建实体。
        专用节点名和别名只经arguments进入Driver；ToolExecuteRequest::Path仅含initiator/path/arguments/reply四字段。

archive_agent_system(world: &mut World)
    处理事件：ArchiveAgent
    接收异步结果：None
    提交任务：Future<Output = ()>
    产出事件：None
    行为：同步阶段检查Workspace Running，调用database.try_operation(node_name)取得节点归档操作凭证；已有创建或归档操作时立即返回Busy。
        从数据库读取记录及parent_node，普通按node_name、临时按runtime_name定位。构造完整目标节点并查找Agent，核对workspace、parent，凭Agent.task_id从Agent.parent的ToolTasks取得实际任务句柄。匹配Agent存在但父任务缺失时返回错误。
        仅Agent缺失时取None。已有在途创建时try_operation返回Busy；归档凭证独占同节点操作权。
        将Option<ToolTaskHandle>、操作凭证、数据库及原reply交给异步任务；提交失败时释放操作凭证并回复CloseFailed。Some先调用finish()，等待任务及其绑定Agent、存储和来源监控关闭，None跳过。
        blocking worker调用database.archive_agent，在同一受保护操作下记录归档意图、移动目录并提交类别及曾用名；成功后通过原reply回复。
        移动或提交失败返回带阶段的WorkspaceError，保留新旧目录路径并报告实际回滚状态。数据库内的归档意图持续阻止节点重启，清除条件见archive_agent。
        所有分支释放操作凭证；归档意图仍待恢复时，须先完成显式修复或加载恢复，再继续操作。

```

# handler

## 函数

crate公开：
```text
handle_start_workspace(world: &mut World, event: StartWorkspace)
    行为：校验数据库元数据及管理目录，通过entity_by_address查询地址；已占用时按下述规则复用实体或返回错误。
        地址空闲时建立实体，调用register_address注册并挂载返回的Address，注册失败销毁新实体并返回DuplicateNode。
        校验event.alias与已连接数据库metadata一致；用event.project_root、event.database构造Workspace，state初始化为Running并挂载；alias仅存数据库。
        将tool_core公开的ToolTasks::new()挂载到同一实体。
        组件全部就绪后调用WorkspaceUpdateContext::notify(Installed)，由注入探针发布初始Workspace视图并绑定任务集合及数据库提交通知；event.reply为Some时通过原Sender返回Entity。
        地址已占用时，管理目录及元数据一致则复用现有Workspace实体和共享连接，仅在same_connection为false时关闭本次独立重复连接，原reply返回该Entity；否则关闭本次连接并回复错误。加载时reply为None则记录tracing，沿用原挂载。
```

私有：
```text
create_workspace(w: &mut World, r: CreateWorkspace)
    行为：在异步任务内通过blocking worker，根据CreateWorkspace创建Workspace目录及数据库文件，写入address、alias、project_root。
        Workspace地址仅限根下单段/name，独占创建管理目录root/name。创建workspace.sqlite和agents/normal、temporary、archived并初始化Schema。
        等待实际写入提交和同步完成（Windows使用可写数据库句柄，其他平台同时同步父目录），构造以空Agent列表为初始changes快照的数据库句柄，通过events直接发送携带address、alias、project_root、database及Some(event.reply)的StartWorkspace。
        目标已存在或写入失败时保留已有Workspace，通过原reply返回错误并跳过启动事件；只回收本次独占创建且仍待发布的目录，回收失败在原错误中保留路径。
        实体创建及组件挂载由启动流程负责。

load_workspaces(w: &mut World)
    行为：在异步任务内通过blocking worker检查root下所有Workspace目录。
        每个Workspace目录使用workspace.sqlite；只读写打开已存在文件，校验schema后recover_archives，再取得地址、别名和项目根构造句柄。
        root/agents/normal、temporary、archived布局仅由创建流程建立；加载时结构校验失败直接报错。
        初始化数据库句柄时读取WorkspaceMetadata及已提交Agent记录，组成同一changes初始快照；数据库提交仅以事务确认为准，独立于SQLite/WAL文件事件。
        每发现一个有效Workspace，通过events发送携带address、alias、project_root、database及reply=None的StartWorkspace。
        目录校验或读取失败时记录tracing错误并继续检查其他目录；加载仅使用已有目录和数据库，实体创建与组件挂载由World负责。
```

# types

## 类型

私有：
```text
WorkspaceWorkCompleted：plugin私有Event
    token: Arc<Mutex<Option<WorkspaceWorkToken>>>
    行为：仅确认World已消费提交的异步工作，独立于Agent和Workspace业务状态；克隆事件共享一次take能力。

WorkspaceCleanupResult
    workspace: Entity--完整目标身份
    directory: PathBuf--受理时记录并在结果阶段复核的管理目录
    reply: Arc<Mutex<Option<oneshot::Sender<Result<(), WorkspaceError>>>>>
    result: Result<(), WorkspaceError>--清理成功或实际失败，均保留原目标和reply

```

# types pub

## 类型

公开：
```text
WorkspaceUpdateKind
    Installed--组件装配完成，建立一次实际来源观察
    Changed--组件状态或可见字段实际改变
    Closing--失效数据库和任务同步来源
    Removed--实体已销毁，从运行视图移除

WorkspaceMetadata：数据库元数据的公开owned值
    address: String
    alias: String--数据库独占存储的权威值
    project_root: PathBuf
WorkspaceRecordsSnapshot：数据库确认提交的完整Workspace快照
    revision: u64--同一来源中元数据或Agent记录变化共同递增
    metadata: WorkspaceMetadata
    agents: Vec<WorkspaceAgent>--仅已提交的持久记录

WorkspaceState：工作区实体状态，定义于workspace_core
    Running--已启动，可受理操作
    Deleting--已受理删除，清理期间新操作和重复删除均返回错误
    Error--删除清理失败，保留实体及资源，任务受理保持关闭，可重试删除
    行为：启动挂载时为Running；删除受理时Running或Error转为Deleting。
        任务清理或数据库关闭失败时Deleting转为Error；成功后销毁实体，状态生命周期随之结束。

WorkspaceAgent：Workspace数据库中的Agent记录，定义于workspace_core
    parent_node: String--实际创建者的完整节点路径，用于重启时按原层级定位运行Entity
    id: String--记录的唯一标识
    tool_path: PathBuf--实际工具入口文件路径
    tool_arguments: serde_json::Value--上次实际进入Agent登记提交的完整启动调用参数；只是历史记录及下次业务参数模板，当前node_name和alias以登记列为准
    node_name: Option<String>--当前普通节点名；临时及归档记录为None
    alias: Option<String>--当前展示别名
    category: AgentCategory--持久目录类别，实时运行状态由实体提供
    directory_name: String--类别目录下的单段名，普通为node_name，临时为记录id
    runtime_name: String--普通为node_name，临时为~temporary-<id>；归档后启动返回错误
    previous_node_name: Option<String>--归档前曾用的普通节点名
    previous_alias: Option<String>--归档前曾用的别名

AgentCategory：Agent目录类别，定义于workspace_core
    Normal--普通Agent，directory_name为node_name
    Temporary--临时Agent，节点名缺省，directory_name独立分配
    Archived--归档Agent，directory_name在归档时重新分配

WorkspaceAdmission：私有，workspace_core内部
    accepting: bool
    nodes: BTreeSet<String>--仅含正在创建或归档的节点操作键，Workspace删除单独管理
    count: usize
WorkspaceOperation：公开RAII句柄，内部实现私有
    key: String
    database_identity: usize--仅供内部识别共享数据库，网络寻址独立处理
    admission: Arc<Mutex<WorkspaceAdmission>>
    idle: Arc<Notify>
    impl Drop
        行为：短锁移除自身key并减count，解锁后Notify唤醒wait_idle；持久类别保持原值。

WorkspaceDatabase：工作区数据库访问句柄，定义于workspace_core
    path: PathBuf--私有，数据库文件的绝对路径
    connection: Arc<Mutex<Option<rusqlite::Connection>>>--私有，None表示已关闭
    admission: Arc<Mutex<WorkspaceAdmission>>--私有，仅管理在途操作，运行状态由组件维护
    idle: Arc<Notify>
    changes: Arc<watch::Sender<Option<WorkspaceRecordsSnapshot>>>--共享确认快照；None表示来源已关闭
    subscribe_changes(&self) -> watch::Receiver<Option<WorkspaceRecordsSnapshot>>
        行为：返回共享提交来源的独立接收端，当前值为最近确认快照；仅建立进程内观察，独立于数据库读写和网络投递。
    metadata(&self) -> Result<WorkspaceMetadata, WorkspaceError>
        行为：从同一已提交共享快照克隆最新元数据；来源关闭时返回Closed。
    publish_committed(&self, metadata: WorkspaceMetadata, agents: Vec<WorkspaceAgent>)
        行为：私有，持数据库操作锁在确认提交后更新同一完整快照；同时比较metadata与agents，内容变化时才推进revision。
            登记、归档及别名更新均从当前事务读取完整元数据和Agent列表，保留其他已提交变更，先提交快照再释放操作锁。
    rename_workspace_alias(&self, alias: String) -> Result<(), WorkspaceError>
        行为：同步事务函数，异步调用方在blocking worker中执行；先认领在途写操作凭证，受理门关闭时返回错误，wait_idle等待凭证释放后才退出。
            alias为空、全为空白或含控制字符时返回错误。trim仅用于校验，保留首尾空白，允许重名；只UPDATE workspace.alias，同值直接返回成功。
            确认提交后publish_committed最新metadata及agents，再返回Ok；失败时回滚，保留原组件、路径和启动材料。
    rename_agent_alias(&self, agent_id: &str, alias: Option<String>) -> Result<(), WorkspaceError>
        行为：按持久记录id精确定位，缺失返回AgentRecordMissing；Normal、Temporary、Archived均可编辑，None明确清空alias。
            Some沿用上述alias校验规则，归档时的previous_alias和tool_arguments中的Driver参数保持原值。
            与该记录的创建、归档共用操作受理键，冲突返回Busy。prepare_agent至提交期间凭证独占该键，保护当前别名。wait_idle等待已受理操作释放凭证后才可关闭数据库。
            事务仅UPDATE agents.alias，同值直接返回成功；提交后发布当前完整快照再回复。运行Agent沿用原有字段，别名仅从数据库agents.alias读取。
    path(&self) -> &Path
        行为：返回数据库文件路径。
    same_connection(&self, other: &Self) -> bool
        行为：比较共享connection的Arc身份；同路径的新连接也返回false。
    try_operation(&self, key: &str) -> Result<WorkspaceOperation, WorkspaceError>
        行为：短锁检查受理门及节点操作占用，冲突立即返回Busy。普通键为Workspace唯一节点名；临时键为~temporary-<新随机id>，同时作为该临时Agent的runtime_name。成功登记操作并返回RAII凭证，异步等待前释放数据库连接锁。
    close_admission(&self)
        行为：同步关闭新操作受理，保留连接供已受理凭证继续清理。
    wait_idle(&self) -> Future<Output = ()>
        行为：先登记Notify等待，再检查操作计数；在World外异步等待计数归零通知。
    prepare_agent(&self, operation: &WorkspaceOperation, parent_node: String, node_name: Option<String>, alias: Option<String>, tool_path: PathBuf, arguments: serde_json::Value) -> Result<WorkspaceAgent, WorkspaceError>
        行为：读取记录并校验Driver规范路径及parent_node一致；原记录已归档或存在归档意图时返回错误，普通记录仅允许同Driver同父复用。
            记录缺失时分配唯一id，仅构造候选记录，agents行由commit_agent提交。临时id取临时操作键的随机部分，普通目录为node_name，临时目录为id，运行名为~temporary-<id>。
            在节点凭证保护下把候选记录交给注入方法准备文件；新记录的目录已存在且对应数据库记录缺失时，原样保留目录并返回UnregisteredDirectory。
    commit_agent(&self, operation: &WorkspaceOperation, record: WorkspaceAgent) -> Result<WorkspaceAgent, WorkspaceError>
        行为：确认凭证与目标节点一致，事务重新核对原记录Driver/父节点及id；首次插入保存创建别名，复用已有记录只更新本次实际调用参数，保留当前数据库alias。
            参数重建后至prepare之间若发生rename，以prepare读取的最新别名为准；并发冲突时保留其他记录并返回错误。
            确认提交后publish_committed，仅实际变化时通知。文件准备、StartAgent回复及子Agent绑定均持有同一operation，await前释放SQL锁。
    agent_by_node(&self, node_name: &str) -> Result<WorkspaceAgent, WorkspaceError>
        行为：优先按普通node_name查询，保留前缀节点按临时runtime_name查询，缺失返回错误。查询可返回归档中的原记录；Existing仅启动通过ensure_startable的Normal记录，临时记录仅供查询。
    ensure_startable(&self, id: &str) -> Result<(), WorkspaceError>
        行为：只读校验，记录缺失返回Missing，Archived返回InvalidRequest，存在archive_intents返回ArchivePending，其余通过。
    archive_agent(&self, operation: &WorkspaceOperation, id: &str) -> Result<WorkspaceAgent, WorkspaceError>
        行为：同步数据库/文件操作，由plugin在blocking worker调用；operation须属于目标节点，实际运行任务由plugin事先关闭。
            已有同记录归档意图时，按recover_archives的单记录规则继续，沿用原意图目标目录，仅执行剩余步骤。可在正常受理凭证保护下再次显式调用ArchiveAgent恢复。
            首次归档时在同一数据库archive_intents表确认写入id、原类别及目录名、新分配归档名；归档名使用全新随机值。
            用std::fs::rename将整个目录移入agents/archived，sync父目录；再事务标记Archived、保存previous_node_name及previous_alias、清空当前node_name、更新directory_name并删除意图，确认提交后publish_committed。
            rename失败且确认仍在原位置时清除意图并返回失败；rename成功但提交失败时保留意图和移动结果，返回ArchivePending，归档期间及归档后均限制该节点启动。
    recover_archives(&self) -> Result<(), WorkspaceError>
        行为：加载数据库时、发布初始快照前处理archive_intents。仅原目录存在时完成移动，仅目标目录存在时完成数据库提交；两处同时存在或同时缺失时保留现场并返回加载错误。
            仅恢复已持久受理的归档操作，沿用现有结构和文件。目录检查、移动及链接解析目标均限于Workspace管理根内。
    close(&self) -> Result<(), WorkspaceError>
        行为：取得连接访问锁并直接关闭连接；随后通过任一共享句柄访问数据库均返回错误。
            校验受理计数为零，先关闭受理，已关闭时成功返回；成功关闭后将changes置为None，使所有持有接收端的监控结束；关闭失败保留连接和来源并返回错误。
    impl Clone for WorkspaceDatabase
        行为：仅克隆访问句柄，共享同一已打开连接和changes来源。

Workspace数据库结构
    PRAGMA user_version = 1；版本差异直接报错，保留原结构
    workspace：单行address、alias、project_root
    agents：id主键，parent_node、node_name、alias、category、directory_name、runtime_name、tool_path、tool_arguments、previous_node_name、previous_alias
        node_name有值时在整个Workspace唯一；category只允许Normal/Temporary/Archived，tool_arguments为JSON对象。
        Normal须有合法node_name且directory_name等于node_name，Temporary的node_name为空，Archived只保留previous_node_name；所有目录名仅限普通单段名，路径分隔符和父级遍历均触发校验错误。
    archive_intents：agent_id主键及外键，source_category、source_directory、destination_directory
        仅表示待提交的目录移动；实时Agent状态由运行实体提供。

```

# error

## 类型

公开：
```text
WorkspaceError：工作区操作错误
    kind: WorkspaceErrorKind
    message: String
    phase: Option<String>--发生失败的实际步骤
    managed_directory: Option<PathBuf>--需要显式修复的已验证管理路径
    entity_removed: bool--删除是否已经移除实体
    impl Clone + Display + std::error::Error
WorkspaceErrorKind：Clone
    InvalidRequest | Missing | Busy | Closed | DriverMismatch | ParentMismatch | DuplicateNode
    UnregisteredDirectory | DatabaseFailed | CloseFailed | ArchivePending | RecoveryFailed | DeleteFailed
    AgentRecordMissing--按持久记录id修改别名时记录缺失
    StateRejected--仅Running受理别名写入，Deleting和Error返回此错误
```

# 持有关系

```text
WorkspacePlugin
└── root: PathBuf

World
├── WorkspaceConfig（Resource）
│   └── root: PathBuf
└── WorkspaceUpdateContext（Resource）
    └── 组件生命周期回调 → plugin公共视图及来源绑定

Workspace实体
├── Address（address定义）
├── ToolTasks（tool_core定义）
└── Workspace
    ├── project_root: PathBuf
    ├── state: WorkspaceState
    └── database: WorkspaceDatabase
        ├── path: PathBuf
        ├── connection: Arc<Mutex<Option<rusqlite::Connection>>>
        └── changes → 确认提交的登记快照及关闭通知

CreateWorkspace
├── address: String
├── alias: String
├── project_root: PathBuf
└── reply: 原创建请求Sender

StartWorkspace
├── address: String
├── alias: String
├── project_root: PathBuf
├── database: WorkspaceDatabase
└── reply: 可选原创建请求Sender

DeleteWorkspace
├── workspace: Entity
└── reply: Arc<Mutex<Option<oneshot::Sender<Result<(), WorkspaceError>>>>>

StartWorkspaceAgent<R, E>
├── Existing
│   ├── workspace: Entity
│   ├── node_name: String
│   └── reply: Arc<Mutex<Option<oneshot::Sender<Result<R, E>>>>>
└── New
    ├── workspace: Entity
    ├── tool_path: PathBuf
    ├── arguments: serde_json::Value
    └── reply: Arc<Mutex<Option<oneshot::Sender<Result<R, E>>>>>

ArchiveAgent
├── workspace: Entity
├── node_name: String
└── reply: Arc<Mutex<Option<oneshot::Sender<Result<(), WorkspaceError>>>>>

Workspace管理目录
├── Workspace数据库文件
└── agents
    ├── normal
    │   └── <节点名>：普通Agent的完整持久化目录
    ├── temporary
    │   └── <分配名>：临时Agent的独立目录
    └── archived
        └── <归档时新分配名>：整体移入的数据目录，数据库保留曾用节点名和别名
```
