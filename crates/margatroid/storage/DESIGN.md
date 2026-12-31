# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，仅列有内容的模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
System分别列出请求事件、结果事件、任务提交及oneshot回复，使用Rust名称，空项为None。
逻辑写在对应行为中；持有关系使用树形图。
```

# 板块格式

```text
# lib         core/src/lib.rs；core/src/config.rs；core/src/page_store.rs；core/src/blocks.rs；core/src/blocks/publication.rs；core/src/blocks/snapshots.rs；core/src/messages.rs；core/src/pages.rs；core/src/logs.rs；core/src/types.rs；plugin/src/lib.rs；core/src/close_tests.rs  数据库、快照发布、消息、分页、日志与插件安装；close_tests仅在cfg(test)下编译
# components  core/src/components.rs  AgentStorage
# events      core/src/events.rs  存储请求
# system      plugin/src/system.rs  请求路由
# handler     plugin/src/handler.rs  句柄取得、worker提交与回复
# types       plugin/src/types.rs  异步上下文和回复守卫
# types pub   core/src/types.rs；core/src/page_store.rs；core/src/blocks.rs；core/src/messages.rs  Block、设置、Agent日志及推理会话状态类型
# error       core/src/error.rs  StorageError
```

# lib

## 函数

公开，定义于storage_core：
```text
PageStore::create(pool: Connection, index: Connection) -> Result<Self, StorageError>
    行为：要求两个连接均自动提交且业务表数量为零。建立page_pool单行16字节随机身份及只读pages表，字段page_id、role、content、data、tool_call、payload、created_at_ms（NULL或大于等于零的整数），UPDATE和DELETE触发器均报错。index建立同身份和blocks(inode,name)，分别提交后调用open。
PageStore::open(pool: Connection, index: Connection) -> Result<Self, StorageError>
    行为：核对自动提交、池所需DDL、索引精确DDL和pool_identity；依blocks中合法名称与正inode构造预期指针表结构。要求分页编号连续且每个指针都是池内的正整数。
PageStore::save(&self, messages: &MessageSequence) -> Result<MessageSequence<PageRef>, StorageError>
    行为：validate_batch仅接受已物化序列，逐条调用AgentMessage::validate_for_page；延迟序列或校验失败返回InvalidRecord；write在页池事务中调用insert_typed，后者将messages::split_typed的逐行结果交给insert_batch。以真实插入行号和池身份构造引用，事务提交后返回。
PageStore::save_values(values)
    行为：逐条移交messages::split验证并分列，write在同一页池事务中交insert_batch写入。
PageStore::insert_batch(&self, messages: impl ExactSizeIterator<Item=Result<messages::MessageRow,StorageError>>) -> Result<MessageSequence<PageRef>,StorageError>
    行为：在页池写事务中读取一次SystemTime相对UNIX_EPOCH的毫秒数并检查i64范围，逐行插入时用此值填写created_at_ms，覆盖调用方值；单条编辑也走新页写入。任一条失败整批回滚。
PageStore::index_changes(&self) -> Result<u64,StorageError>--只在同一持锁操作内比较指针库total_changes；引用相同时保留原行。
PageStore::materialize(&self, refs: &MessageSequence<PageRef>) -> Result<MessageSequence, StorageError>
    行为：resolve用messages::decode解码为Arc<AgentMessage>，重复位置共享Arc，以MessageSequence::from_items返回。
PageStore::with_reader<T>(&self, refs: &MessageSequence<PageRef>, operation: FnOnce(&mut Statement) -> Result<T, StorageError>) -> Result<T, StorageError>
    行为：check_refs核对页池身份。pool处于自动提交且引用超过一条时BEGIN DEFERRED；prepare_cached复用按page_id查询的语句并执行operation。归还语句后仅对本次开启的事务调用finish_transaction，失败时回滚，外部事务由调用方结束。
PageStore::values(refs) / resolve(refs, decode)
    行为：values用恒等解码取得Vec<Value>。resolve使用with_reader，结果初始容量至多1024。HashMap按ID存首次结果下标和字节数；首次read_page写入sink并解码，重复时复制对应结果。charge按出现次数扣减64 MiB预算，超限仅返回InvalidRange。
PageStore::write_array(refs, writer)
    行为：with_reader检查并准备查询，依次写左方括号、逗号分隔的各页和右方括号。逐位置read_page后charge，只对消息正文计费；逐页释放正文。
read_page(read, page, writer)
    行为：按ID查询，经messages::from_row和join重建Value，serde_json::to_writer通过CountBytes转写紧凑JSON并累计写入字节数，返回Value与字节数。
PageStore::block_transaction<T>(&self, op: impl FnOnce(&Self) -> Result<T, StorageError>) -> Result<T, StorageError>
    行为：通过write在index开启一次IMMEDIATE事务，闭包内各Block写操作复用该事务，读取可见此前写入。闭包返回错误、Block写入失败（即使闭包捕获错误）或嵌套调用均回滚整个事务，包括目录行及建表；嵌套调用返回InvalidRequest。页池save独立提交，不随index回滚。
PageStore::create_block(&self, name: &str) -> Result<(), StorageError>
    行为：传入单项切片调用create_blocks。
PageStore::create_blocks(&self, names: &[impl AsRef<str>]) -> Result<(), StorageError>
    行为：先校验所有名称；空批只检查开放状态。一次index写事务内逐项按唯一name登记，新增时由实际inode创建block_N(position INTEGER PRIMARY KEY,page_id INTEGER NOT NULL CHECK(page_id>0))。同名时保留已有内容，失败时整批回滚。
PageStore::read(&self, name: &str) -> Result<MessageSequence<PageRef>, StorageError>
    行为：query_refs(name,false,0,-1)读取完整有序页指针。
PageStore::block_len(&self, name: &str) -> Result<usize, StorageError>
    行为：inode查名，在对应指针表执行COUNT(*)；position允许有空洞，长度取实际行数。
PageStore::first(&self, name: &str) -> Result<MessageSequence<PageRef>, StorageError>
    行为：query_refs(name,false,0,1)，空表返回空序列。
PageStore::read_range(&self, name: &str, len: usize, range: Range<usize>) -> Result<MessageSequence<PageRef>, StorageError>
    行为：调用方持同一with_pages锁取得len并传入零基半开区间，反向或越界时报错。比较start与len-end，选择偏移较小的一端，调用query_refs，返回数量须与区间长度一致。
PageStore::query_refs(&self, name: &str, backwards: bool, skip: usize, count: i64) -> Result<MessageSequence<PageRef>, StorageError>
    行为：按inode选择表，SELECT page_id按position升序或降序LIMIT count OFFSET skip，绑定当前池身份，降序结果在返回前反转。
PageStore::append(&self, name: &str, refs: &MessageSequence<PageRef>) -> Result<(), StorageError>
PageStore::set(&self, name: &str, refs: &MessageSequence<PageRef>) -> Result<(), StorageError>
    行为：分别调用put(name,refs,false/true)，先check_refs，在单个index事务中按replace选择是否清空，再按原序插入page_id。
PageStore::insert(&self, name: &str, index: i64, refs: &MessageSequence<PageRef>) -> Result<(), StorageError>
PageStore::remove(&self, name: &str, start: i64, end: i64) -> Result<(), StorageError>
    行为：分别以Index和Range调用splice，删除传空序列。splice先check_refs，再在index事务中read、按range替换切片、put_rows覆盖指针。
PageStore::move_all(&self, from: &str, to: &str) -> Result<(), StorageError>
    行为：在同一index事务查两端inode，两端inode相同时报错。成功时按position顺序INSERT SELECT源指针到目标尾部，再DELETE全部源指针。
PageStore::edit(&self, name: &str, index: usize, replacement: Option<PageRef>) -> Result<(), StorageError>
    行为：异池指针报错；index事务内按零基逻辑序号查position，越界失败。Some替换该指针，None删除该指针，允许物理位置留空，保留原页正文。
PageStore::copy_index(&self, destination: &mut Connection) -> Result<(), StorageError>
    行为：要求目标自动提交且业务表数量为零，SQLite Backup只复制index，每步128页，Done才完成，阻塞或错误返回失败。目标路径、命名及归档由调用方负责。
PageStore::write<T>(&self, db: &Connection, op: FnOnce() -> Result<T,StorageError>) -> Result<T,StorageError>
    行为：check在句柄已停用时报错，BEGIN IMMEDIATE后以finish_transaction确认提交或回滚，提交结果待确认或回滚失败则停用句柄。

PathRegistry<T> = OnceLock<Mutex<HashMap<PathBuf, Weak<T>>>>
path_slot<T: Default>(registry: &PathRegistry<T>, path: &Path) -> Result<Arc<T>, StorageError>
    行为：短持注册表锁，升级规范路径的弱引用；升级失败或路径缺失时清除强引用数为零的条目，插入新槽的弱引用并交付强引用。等待路径锁和执行IO均在释放全局锁后进行。
inspect_storage(database_path: &Path) -> Result<StorageVersion, StorageError>
    行为：持路径槽锁，复用已有管理连接或只读immutable打开独立文件。读user_version，已知版本核对规范化DDL；未知版本照实返回，can_upgrade=false。不创建目录，不扫描消息页或快照，不恢复意图。
upgrade_storage(database_path: &Path, settings_path: &Path, default_settings: &str, backup_path: &Path) -> Result<(), StorageError>
    行为：调用方保证停机和路径稳定。持路径槽锁，拒绝活动连接及管理库旁路日志。按MIGRATIONS从来源版本逐步查找唯一、严格递增的后继，须完整到达SCHEMA_VERSION；断链、歧义、倒退或越界均拒绝。当前仅注册11→12。先复制管理库，按包规则连同原快照校验，再同步并无覆盖发布备份。
        在管理库同目录的私有副本中用单一事务执行整条链。每步校验来源版本和DDL，再执行迁移并将user_version设为该步目标；最后校验当前版本和DDL，任一步失败整链回滚。关闭、同步并重新校验副本、快照引用及有效配置，最后原子替换管理库。发布前失败不修改原库；非Windows同步父目录，发布后同步失败返回CommitUnknown。快照不参与写入或恢复。
validate_package_storage(dir: &Path) -> Result<(), String>
    行为：对已停止或隔离的Agent调用check_package。package_connection用只读immutable连接检查普通文件、SQLite头、版本、文件长度、完整性和外键。按v11旧结构或v12当前结构校验管理库，v12还调用config::read_patch检查JSON对象；预检不写入、不迁移，v11仅可显式升级。检查会话、用量及各消息页。validate_package_snapshots按目录表逐一检查快照、祖先关系、意图、页池身份和Block引用。
open_storage(database_path: &Path, settings_path: &Path, default_settings: &str) -> Result<AgentStorage, StorageError>
    行为：同步打开Agent管理库、Block工作文件和快照管理器，验证管理库和已登记Block文件的目标schema与映射；管理库与settings_path绝对路径不得相同。每次打开用config::parse解析Driver传入的default_settings，校验TOML与JSON往返一致。settings_path仅用于v11迁移，不创建或更新节点配置文件。快照文件发布前刷新文件；发布后在Windows刷新目标文件的可写句柄，其他平台同步父目录。
        用已有持久记录的真实最大sequence初始化record_changes通知值。消息正文按需读取。仅在初始化全部成功后返回已连接的AgentStorage，异常时关闭本次已开的连接并返回错误。
        新管理库在同一创建事务建立agent_session并以lower(hex(randomblob(32)))生成固定identity，extension初始NULL；新开库校验精确DDL和版本，所有打开路径校验恰有一条id=1、长度大于零的文本identity及可空文本extension，缺行或结构错误时直接报错并保留原库。

        absolute规范路径后从DATABASES取得OpenSlot，只持该槽的锁查询和初始化共享状态。已有非共享库在准备设置目录或打开可写连接前以immutable只读预检版本和DDL，拒绝已有空文件及空结构库。仅路径缺失时独占创建。现有状态在管理锁内确认物理关闭后才可替换；关闭失败、退役但仍有连接时返回错误。新库初始化成功后槽保存其Weak，DatabaseState持有槽。释放槽锁后构造含本次defaults的AgentStorage，执行ReadConfig验证有效配置。
        新建DatabaseState时调用initialize校验或创建管理库，再调用blocks::initialize(&connection, &block_root, &db_path, new_db)得到PageStore，使用initialize返回的汇总初始化usage监控值；复用共享连接时先用schema_version检查版本，版本12继续校验会话及用量并沿用当前watch值，其他版本返回SchemaMismatch。

config::migrate(db: &Connection, legacy: &Path, defaults: &Value) -> Result<(), StorageError>
    行为：仅在upgrade_storage的v11迁移事务内执行。legacy存在时解析旧setting.toml，调用diff(defaults,旧配置,&mut patch)，缺失时从空补丁开始；原文件保留，升级后不再读取。
        从agent_data读取原键、JSON文本与可见性。若delegation.description和delegation.guide均为workspace可见的字符串，有效配置含tools.agent_introduce且initialization.custom是尚无此工具的数组，则追加agent_introduce初始化项，arguments为介绍和指南组成的JSON字符串。
        其余旧键按原名保存在配置表legacy_agent_data，各值为未解码的原JSON文本字符串。需要写入而同名字段已存在时返回ConfigConflict。创建agent_config，保存补丁，删除旧agent_data表，调用方将user_version置12。

config::merge(base: Value, patch: &Value) -> Value
    行为：对象逐键递归合并，遇到非对象底值时以空对象为底；字段值为null时移除对应键，数组和标量整体替换。缺失的父表若仅因屏蔽子键而合并为空，则不生成该表；显式空对象仍可创建空表。以Driver默认值为底合并私有补丁得到有效配置。
config::diff(before: &Value, after: &Value, patch: &mut Value)
    行为：值相等时不改补丁。对象按字段比较，删除写入null，新增写入新值，已有字段变化时递归处理；非对象变化整体替换。保留未编辑的显式覆盖和不可见的屏蔽项。

read_session_state(storage: &AgentStorage) -> Result<AgentSessionState, StorageError>
    行为：取得同一管理连接受理锁，检查retired及Connection；DEFERRED事务中调用session_state校验并读取唯一会话行，经finish_transaction确认完成后返回；当前状态逐次读取，仅通过返回值交付。异步调用方使用blocking worker并等待真实join。

write_session_extension(storage: &AgentStorage, extension: Option<&str>) -> Result<(), StorageError>
    行为：取得同一受理锁并检查连接，BEGIN IMMEDIATE后先以session_state校验当前唯一行；extension相等时保留原行，仅在值变化时UPDATE id=1行的extension，要求实际更新一行；identity保持创建时的值。
        通过finish_transaction提交或回滚，失败遵循现有CommitUnknown/CleanupFailed契约；记录和record_changes水位保持原值，结果仅通过返回值交付。异步调用方使用blocking worker并等待真实join。
        extension为推理插件解释的opaque序列化source/value信封，存储逐字保存原文本或保留NULL；Agent维护内存当前状态。

close_storage(storage: &AgentStorage) -> Result<(), StorageError>
    行为：同步操作，异步调用者放blocking worker并等待真实结束；同管理库受理锁下置retired，停止受理新的配置、记录、Block读写，等待已持锁操作释放。
        依次取得pages锁、取走PageStore并调用close关闭index及pool，再关闭管理库Connection，成功将共享连接置None；所有AgentStorage克隆统一退役，record_changes仅反映已提交记录，关闭时保留原记录。
        管理库关闭失败保留仍可关闭的Connection，retired仍为true，只允许后续close_storage显式重试；业务句柄保持退役，已关闭部分保持关闭。
        Agent关闭调用此方法前先完成子任务、推理、Execution及记录/UI监控收口；外部分页读取在管理锁中完成后才能实际关闭。

execute_storage(storage: &AgentStorage, operation: StorageOperation) -> Result<StorageValue, StorageError>
    行为：
        配置操作调用config_transaction，在管理连接锁内检查开放状态，关闭后返回Closed；通过config::execute读取agent_config.patch并与storage.defaults合并。
        ReadConfig返回Config(toml::Table)。ReadConfigText用toml::to_string生成有效配置文本，返回ConfigText，revision为该文本UTF-8字节的SHA-256（64位小写十六进制）。
        UpdateConfig按顺序校验全文大小、版本和格式。超过1048576字节或TOML无效返回ConfigInvalid；版本不匹配返回ConfigConflict。以当前有效配置为before，以提交的完整配置为after执行diff，仅保存字段值变化，不保留注释和格式。
        SetConfig按路径写入显式覆盖（允许与默认值相同），DeleteConfig写入null屏蔽字段，ResetConfig移除路径上的覆盖或屏蔽以恢复继承。点分路径最多96段，空段、段首尾空白及方括号返回ConfigPathInvalid；已有中间值非对象返回ConfigTypeMismatch。
        写操作调用store校验补丁可重新解析且合并结果可序列化为TOML，更新id=1行，成功返回Unit。配置不改变记录水位和用量。
        Block操作通过with_pages调用blocks::execute，管理锁仅获取一次。

save_with_usage(storage: &AgentStorage, messages: &MessageSequence, usage: &margatroid_message::TokenUsage) -> Result<MessageSequence<PageRef>, StorageError>
    行为：在with_pages内先validate_batch。用PageStore::write在同一pool连接内调用update_usage，校验通过则insert_typed；校验失败只提交用量并返回校验错误。确认提交后在锁内publish_usage，再交付结果。
        已更新累计值而写页或提交失败时，只有事务已回滚且页池仍开放才单独用write提交一次用量，确认后发布并返回原错误。提交结果待确认、清理失败或更新失败时直接返回错误。
record_usage(storage: &AgentStorage, usage: &margatroid_message::TokenUsage) -> Result<(), StorageError>
    行为：持管理连接锁检查开放状态，IMMEDIATE事务内调用update_usage，finish_transaction确认提交后在锁内publish_usage；仅成功时通知，记录水位保持原值。
update_usage(db: &Connection, usage: &margatroid_message::TokenUsage) -> Result<AgentTokenUsage, StorageError>
    行为：在调用方事务内load_usage读取单行累计值；revision加一，溢出失败，inference_count同步等于revision。输入和输出token按u64饱和相加；仅cache_hit_tokens为Some时饱和累计命中数及对应输入，含显式0。序列化并UPDATE id=1，要求命中一行，返回待提交的累计值。

append_agent_log(storage: &AgentStorage, record: AgentLogRecord) -> Result<StoredAgentLog, StorageError>
    行为：
        同步执行独立日志写事务，与execute_storage共用连接管理器和串行锁
        校验level、source及JSON对象，缺省created_at_ms取真实写入时间
        以agent_logs自身MAX(sequence)+1分配序号，空表从1开始；超过SQLite整数范围返回错误
        使用普通SQLite INTEGER PRIMARY KEY，序号由写入逻辑显式分配；提交成功后用新增日志真实sequence调用publish_record_changes，再返回已落库记录
        后续通知仅限记录水位，推理、StorageRequest和System事件各由独立入口触发
        异步调用方克隆AgentStorage，在spawn_blocking中调用并等待真实join，以实际执行结果判定成功

read_agent_logs(storage: &AgentStorage, after_sequence: Option<u64>, limit: usize) -> Result<Vec<StoredAgentLog>, StorageError>
    行为：
        同步取得独立日志读事务快照，与其他同库操作共用连接及串行锁
        None从首条读取，Some仅取sequence严格大于给定值的记录
        按sequence升序至多返回limit条，limit为0返回空数组
        结果仅通过返回值交付；异步调用方使用spawn_blocking并等待真实join
        仅供core诊断读取，LLM访问需显式提供数据；网络范围查询使用独立分页函数，本函数保持after升序语义

read_agent_log_page(storage: &AgentStorage, query: RecordRange) -> Result<RecordPage<StoredAgentLog>, StorageError>
    行为：同一只读快照仅查询agent_logs，保留级别、来源、阶段、上下文及原始诊断，使用该表独立sequence，保留原日志。

read_record_watermarks(storage: &AgentStorage) -> Result<RecordWatermarks, StorageError>
    行为：在同一管理库读事务取得Agent日志表已提交最大sequence，空表为0；仅返回已提交水位，记录与本地序号保持原值。

subscribe_usage(storage: &AgentStorage) -> tokio::sync::watch::Receiver<AgentTokenUsage>
    行为：返回共享usage的独立接收端，当前值及变化均为完整汇总。

token_usage(storage: &AgentStorage) -> AgentTokenUsage
    行为：直接复制内存中共享usage的当前值。

subscribe_record_changes(storage: &AgentStorage) -> RecordChanges
    行为：取得共享管理库record_changes的独立watch接收端，当前值为已提交的两个真实高水位；仅登记进程内watch观察者，业务数据保持原值。
        同一共享数据库句柄的所有成功写入经publish_record_changes统一推进；失败、回滚、配置写入、分页读取和工具输出游标读取均保持原水位，通知仅针对新增记录。
        plugin在实际存储来源挂载后先取得接收端和当前高水位，再建立监控，通知可合并但读取位置以数据库真实sequence为准。

with_pages<T>(storage: &AgentStorage, op: impl FnOnce(&PageStore) -> Result<T, StorageError>) -> Result<T, StorageError>
    行为：通过locked在管理库及pages锁内调用同步闭包，闭包内仅通过传入的PageStore操作存储。

read_block_versioned(storage: &AgentStorage, name: &str) -> Result<(Vec<serde_json::Value>, String), StorageError>
    行为：with_pages中读取全块指针并values，返回消息及block_revision。

edit_block_message(storage: &AgentStorage, name: &str, revision: &str, index: u64, replacement: Option<serde_json::Value>) -> Result<(), StorageError>
    行为：with_pages中读取全块指针，write_array流式写入Sha256，核对小写十六进制摘要，摘要有差异时返回BlockConflict；零基位置越界返回InvalidRange。Some先save_values取新指针，None表示删除；调用PageStore::edit。

take_block_message<T: DeserializeOwned>(storage: &AgentStorage, name: &str) -> Result<Option<T>, StorageError>
    行为：with_pages中以first取首个指针，空返回None。values后解码为T，成功才edit删除第0项并返回Some。

move_block_messages<T: DeserializeOwned>(storage: &AgentStorage, from: &str, to: &str) -> Result<(), StorageError>
    行为：with_pages中逐项验证两端消息可解码为T，调用move_all移动指针。

snapshot_block(storage: &AgentStorage, name: Option<&str>) -> Result<(), StorageError>
    行为：publish(storage,name,None)，整个工作指针库复制为快照，更新工作库上游。
read_block_snapshots(storage: &AgentStorage) -> Result<serde_json::Value, StorageError>
    行为：locked中读catalog并核对文件存在，返回timeline与按ID升序的snapshots，每项包含snapshot_id、name、file_name、upstream_id。
restore_block(storage: &AgentStorage, id: u64) -> Result<(), StorageError>
    行为：将id转为i64，publish(storage,None,Some(id))；改名归档当前工作指针库，再复制目标，恢复全部Block，保留页池、用量、日志、会话和agent_config补丁。
```

私有，定义于storage_core：
```text
range(selection: MessageSelection, len: usize, write: bool) -> Result<(usize, usize), StorageError>
    行为：返回半开区间；零或正端点取原值，负端点换算为len+1+n。All取0..len，Range要求两端均小于零或均大于等于零；溢出、逆序或越界返回InvalidRange。
        Index写入取端点处空区间以插入；读取时零或正索引取从端点开始的一条，负索引取端点前一条，空序列读取Index(0)返回空区间。

config_transaction<T>(storage: &AgentStorage, write: bool, operation: impl FnOnce(&Connection) -> Result<T, StorageError>) -> Result<T, StorageError>
    行为：持管理连接锁并经open_connection检查开放状态，ReadConfig和ReadConfigText用DEFERRED事务，其他配置操作用IMMEDIATE事务，执行闭包后交finish_transaction提交或回滚。
schema_version(db: &Connection) -> Result<i64, StorageError>
    行为：读取PRAGMA user_version，查询失败返回SchemaMismatch。

session_state(db: &Connection) -> Result<AgentSessionState, StorageError>
    行为：读取agent_session全部行，要求恰有一行、id=1、identity为长度大于零的文本、extension为NULL或文本，错误返回SchemaMismatch；保留原数据。

initialize(db: &Connection, new_db: bool) -> Result<AgentTokenUsage, StorageError>
    行为：IMMEDIATE事务内读取用户表结构和user_version。仅本次独占新建且业务结构为空、版本0时执行management_ddl（含AGENT_CONFIG），版本置12，插入页池身份、零用量和初始会话。已有库须匹配v12版本及DDL，否则返回SchemaMismatch。校验会话与用量，finish_transaction确认后返回累计值。
load_usage(db: &Connection) -> Result<AgentTokenUsage, StorageError>
    行为：要求agent_usage仅一行并读取id=1的totals，反序列化完整汇总，要求revision等于inference_count、已报告缓存的输入量小于等于总输入量，错误返回SchemaMismatch。

publish_usage(database: &DatabaseState, committed: AgentTokenUsage)
    行为：仍持连接锁，仅汇总发生变化时send_replace，订阅者为零时仍保留最新值。

publish_record_changes(database: &DatabaseState, committed: RecordWatermarks)
    行为：
        在待提交事务内取得各表真实最大sequence，事务确认提交后才发布；仍持有同库串行锁，通知顺序与提交顺序一致。
        用watch::Sender::send_if_modified在值实际变化时通知观察者；空批次、重复引用、读取、失败及回滚均保持原通知水位。
        单次通知可合并多次提交，持久sequence仍是数据读取依据。
        本函数仅更新watch水位；记录页读取、World事件投递和ClientSender访问各由外部处理。

page<T>(db: &Connection, table: &str, query: RecordRange, decode: impl Fn(&Connection, i64) -> Result<T, StorageError>) -> Result<RecordPage<T>, StorageError>
    行为：
        实际SQL统一为sequence > lower AND sequence upper_op upper；after缺省时lower=0，有before时upper_op为<，before缺省时upper为SQLite最大整数且upper_op为<=。
        有after按ASC限量读取，after缺省按DESC取最近页，最终输出始终升序。
        继续游标的EXISTS查询使用相同排他范围和主键边界；表名来自内部固定类别。
        仅用直接范围谓词，由INTEGER PRIMARY KEY索引定位，空增量范围也走索引。
```

私有，定义于storage_core::blocks：
```text
    locked(storage, op)
        行为：先锁管理连接并检查开放状态，再锁pages并检查PageStore仍开放；传管理连接、快照目录、可变页槽和retired给op。返回时槽为空或PageStore退役则共享状态退役。
    valid_name(name)
        行为：Block名以ASCII字母或下划线开头，后续为ASCII字母数字、下划线或连字符。
    block_revision(values) / decode<T>(value)
        行为：分别返回紧凑消息数组JSON的SHA256小写十六进制摘要、T反序列化值（失败InvalidRecord）。
    selected(pages, selector) / source_values(pages, sources)
        行为：前者全选直接read，其余以block_len和range换算下标后调用read_range；后者按顺序拼接Stored选中的页正文和Literal字面量，空结果直接接管下一组Vec，返回Messages。
    execute(pages, op)
        行为：CreateBlock调用create_block；ReadMessages将选择器转为Stored，与ReadMessageSources同走source_values。ReplaceMessages先校验目标范围，解析全部Stored为原指针，汇总Literal并保留占位，save_values一次写入新页后填回占位，splice更新目标。页与指针分别提交。

私有，定义于storage_core::blocks::snapshots：
    initialize(db, root, db_path, new_db) -> Result<PageStore, StorageError>
        行为：catalog按ID检查连续性、名称和上游，读取intent。新库或映射为空时须有初始化意图；核验目录、新库目标空闲和既有快照。存在意图则finish，随后open_pages打开管理库另一读写连接及@.sqlite交给PageStore::open。
    publish(storage, requested, target)
        行为：locked内核对目录映射、待办意图为空、目标ID及文件，取映射数为下一ID。指定名称须唯一，长1至200字节，只含字母数字及_-.，首尾仅允许字母数字及_-；缺省snapshot_ID，重名加数字后缀。确认新文件及.pending空闲、工作库有效，事务登记意图，取走并关闭PageStore，finish后重开填回。意图提交后失败则槽空并退役。
    finish(db, root, all, retired)
        行为：核对意图ID、名称及目标。初始化发布空索引；普通快照复制工作索引；回档在归档路径空闲时将工作库改名归档，再从目标复制工作库。事务登记新映射并继承原上游，普通快照和回档时工作库上游设为目标或新ID，同事务删除意图。事务提交事实待确认则退役。

私有，定义于storage_core::blocks::publication：
    root_dir / exists / sidecars / vacant / connection / validate
        行为：验证目录、常规文件和sidecar，符号链接报错，Unix下多硬链接也报错；指针库要求DELETE日志模式、quick_check通过，再以PageStore::validate_index核对身份、结构与引用。
    publish(pool, source, dest) / rename(source, dest)
        行为：已发布则验证目标，存在源时逐字节核对；否则在意图所属.pending复制关闭的源文件或初始化索引，同步并校验后改名，确认目录持久化。改名前要求目的文件和sidecar路径均空闲。

私有，定义于storage_core::pages：
    read(storage, operation)
        行为：持管理连接锁，检查retired并开启DEFERRED读事务，执行读取闭包后通过finish_transaction提交或回滚，Connection仅在锁内使用。
    bounds(query: RecordRange) -> Result<(Option<i64>, Option<i64>, i64), StorageError>
        行为：零limit、after>=before及超出SQLite整数范围的边界/limit均报错，校验通过后转换为SQL参数。
    page<T>(db, table, query, decode) -> Result<RecordPage<T>, StorageError>
        行为：在所属表按排他上下界有界选择sequence；after缺省时降序选最新，有after升序选最早，再按sequence升序排列。
            同事务检查本页最小/最大序号之外且原范围内是否有记录，存在才返回对应游标；逐条按真实ID解码，仅按序号范围定位本页。

私有，定义于storage_core::messages：
    validate(message)
        行为：只接受system、user、assistant、tool_call。system、user和tool_call的正文为文本；assistant的reasoning与content若存在只能为字符串或null，stop_reason可选completed、tool_calls、length、content_filter。可选tag和extension须是对象；出现sequence、replay、images时报错。
    split(message) -> MessageRow
        行为：take_map暂取tag和extension对象并原位留空对象，其他类型保持原值；用AgentMessage反序列化并调用validate_for_page后放回，validate后移出type、正文、data和tool_calls分列编码，assistant正文为reasoning与content构成的对象，保留缺省与显式null的区别，移除顶层created_at_ms，payload只存剩余元数据。
    split_typed(message) -> MessageRow
        行为：按已通过写入检查的AgentMessage变体分列；借用tag、extension及文本，BTreeMap按键序编码payload和assistant正文，data与tool_calls通过局部Media、Call借用各字符串并按排序键写出，usage经Value保持嵌套键序。
    decode(value) -> AgentMessage
        行为：take_map取出tag和extension对象，剩余消息经serde_json::from_value解码，按变体移回两个对象。
    from_row(row) -> MessageRow<Payload>
        行为：从role、content、data、tool_call、payload、created_at_ms六列读取，Payload::column_result借用SQLite文本解析对象并保存解析结果。
    join(row) -> Value
        行为：检查payload解析结果，保留字段（含created_at_ms）重复时报错，按角色重建内部消息，仅时间列有值时加入created_at_ms，借用调用validate，sequence仅用于独立记录
    encode / take_json
        行为：序列化结构化内容，移出data及tool_calls，payload仅存其余元数据

数据库结构
    Agent管理库：保留原数据库路径
        main.agent_config：id INTEGER PRIMARY KEY CHECK(id=1)、patch TEXT NOT NULL CHECK(json_valid(patch) AND json_type(patch)='object')，唯一行初值(1,'{}')
        main.agent_session：id INTEGER PRIMARY KEY CHECK(id=1)、identity TEXT NOT NULL CHECK(typeof(identity)='text' AND length(identity)>0)、extension TEXT CHECK(extension IS NULL OR typeof(extension)='text')
            创建时插入唯一id=1行，identity为SQLite randomblob(32)的64字符小写十六进制值，独立于provider会话扩展；只更新extension，独立于Block快照和回档
        main.agent_usage：id INTEGER PRIMARY KEY CHECK(id=1)、totals TEXT NOT NULL，JSON对象仅保存AgentTokenUsage汇总
        main.page_pool：唯一id=1、identity为16字节随机BLOB
        main.pages：page_id正整数主键、role、content、data、tool_call、payload、created_at_ms（NULL或大于等于零的整数），UPDATE和DELETE触发器均报错
        main.agent_logs：sequence、created_at_ms、level、source、stage、message、details_json、context_json、origin、raw_error、traceback
        main.block_snapshots：snapshot_id主键、name唯一、upstream_id可空外键，工作库为(0,'@')，快照ID为正，上游须为既有快照
        main.snapshot_intent：singleton=1、snapshot_id、name、target_id可空外键；新库插入(1,0,'@',NULL)，回档意图有目标ID
    指针库：管理库同级snapshots/@.sqlite及snapshots/<快照名>.sqlite
        page_pool与管理库同身份，blocks(inode,name)登记全部Block，block_N(position,page_id)按位置存有序页指针，正文仅存于页池
    行为：管理库普通打开仅接受user_version=12及对应结构，旧库直接报错并原样保留；缺失映射或索引明确失败，仅依据已提交意图恢复发布。
```

## 类型

公开，定义于storage_plugin：
```text
StoragePlugin：存储执行插件
    schedule: String
    impl Plugin for StoragePlugin
        build(self, app: &mut App)
            行为：检查异步设施，重复安装时报错；注册system(storage_system).on::<StorageRequest>()。
```

# components

## 类型

公开：
```text
AgentStorage：Agent持久存储，公开组件
    database: StorageDatabase--私有，共享管理库、Block映射及当前文件连接能力
    settings_path: PathBuf--私有，旧节点配置的迁移路径
    defaults: Arc<serde_json::Value>--私有，本次打开时解析的Driver默认配置
    impl Component for AgentStorage
    impl Clone for AgentStorage
    is_open(&self) -> bool
        行为：同步检查共享连接存在且retired为false；仅返回受理状态，Connection由存储内部持有。
    settings_path(&self) -> &Path
        行为：返回旧配置路径，不表示文件存在或仍为配置来源。
    data_dir(&self) -> &Path
        行为：返回本Agent实际绝对settings_path的父目录，仅计算路径。
    same_database(&self, other: &Self) -> bool
        行为：比较管理库共享状态Arc身份，供来源生命周期核对。
        行为：克隆共享连接、数据和默认配置；Driver与工具的host持有owned克隆作为日志能力，仅依赖storage_core；生命周期覆盖Driver及工具清理和最后一次日志写入的真实join，再释放句柄。
```

# events

## 类型

公开：
```text
StorageRequest：存储操作，公开事件
    owner: Entity
    operation: StorageOperation
    cancel: CancellationToken
    reply: Arc<Mutex<Option<oneshot::Sender<Result<StorageValue, StorageError>>>>>
    impl Event for StorageRequest
```

# system

## 函数

crate公开：
```text
storage_system(world: &mut World)
    处理事件：StorageRequest
    接收结果事件：None
    提交任务：handle_storage_request直接调用AsyncRuntimeHandle::spawn
    产出事件：None
    oneshot回复：Result<StorageValue, StorageError>
    行为：克隆并收集请求，逐条调用handle_storage_request(world, request)。
```

# handler

## 函数

crate公开：
```text
handle_storage_request(world: &mut World, request: StorageRequest)
    行为：
        认领reply，按完整owner克隆AgentStorage；缺组件回复OwnerMissing，已取消回复Cancelled。
        构造StorageContext；保留Arc<PendingReply>至提交结束，在catch_unwind内从World取得AsyncRuntimeHandle，直接spawn监督Future。
        句柄缺失、运行时停止接收或提交panic时在PendingReply清理并尝试回复Cancelled前先deliver WorkerFailed。
        监督Future克隆reply并等待tokio::spawn(storage_task(context))，仅遇JoinError时尝试deliver WorkerFailed。
```

私有：
```text
storage_task(context: StorageContext) -> Future<Output = ()>
    行为：WorkerGuard接管回复，停用PendingReply；spawn_blocking复检取消后调用execute_storage，经同步通道返回结果。
        等待真实join并读取结果；worker panic、join失败或结果丢失映射CommitUnknown。停用WorkerGuard，直接deliver到原oneshot，事后取消时保留提交结果。
WorkerGuard::drop(&mut self)
    行为：仍active时等待已有worker退出，从通道取得结果并deliver；结果丢失回复CommitUnknown。
deliver(reply: &Reply, result: Result<StorageValue, StorageError>)
    行为：在锁内取出可用的sender并回复一次。
```

# types

## 类型

私有：
```text
Reply：Arc<Mutex<Option<oneshot::Sender<Result<StorageValue, StorageError>>>>>
StorageContext：执行上下文--AgentStorage、StorageOperation、cancel、reply、pending: Arc<PendingReply>
PendingReply：reply、active: AtomicBool；最后释放时若仍active且sender仍在槽内，回复Cancelled
```

# types pub

## 类型

```text
PageRef { pool: [u8;16], id: i64 } -- 字段私有，Clone、Copy、Debug、PartialEq、Eq，仅作内存引用，序列化入口仅面向物化后的消息
PageStore { pool: Connection, index: Connection, identity: [u8;16], retired: AtomicBool, block_tx: RefCell<BlockTransaction> } -- 独立持有页池与指针库连接，Agent通过DatabaseState持有

AgentStorage的Block：一个Block只对应一条有序消息序列
    定位：宿主确定目标Agent及Block名称；选择范围直接作用于该序列。
    读取：返回已固定的消息数据，释放读取资源后才交付；覆盖、恢复或关闭后已返回内容保持原值。
    写入：只由宿主显式提交；组合表达式和消息资源均为只读。
    快照：以全部Block共用的指针库为单位。
    持久化：仅持久Block。
```

公开：
```text
OpenSlot = Mutex<Weak<DatabaseState>>
DatabaseState：私有，定义于core/src/types.rs
    _slot: Arc<OpenSlot>
    connection: Mutex<Option<Connection>>--管理库连接同时作为串行受理门；None表示已物理关闭
    retired: AtomicBool
    record_changes: tokio::sync::watch::Sender<RecordWatermarks>
    usage: tokio::sync::watch::Sender<AgentTokenUsage>
    block_root: PathBuf--管理库父目录下snapshots
    pages: Mutex<Option<PageStore>>--回档期间及关闭后为空
    closing: AtomicBool
Mapping：私有，定义于core/src/blocks/snapshots.rs
    id: i64
    name: String
    upstream: Option<i64>
MessageRow<P = String>：私有，定义于core/src/messages.rs
    role: String
    created_at_ms: Option<u64>--写入分列时为None，读列时保留SQL NULL
    content: Option<String>
    data: Option<String>
    tool_call: Option<String>
    payload: P--写入为String，读取为Payload(serde_json::Result<Map<String, Value>>)

StorageDatabase：封装的SQLite连接能力
    impl Clone
        行为：共享管理库连接、Block工作文件及快照管理器、串行受理门、记录watch及退役标记，Connection保持私有，timeline及回档操作统一经过受理门。

AgentSessionState：持久推理会话状态，公开类型
    identity: String--创建管理库时生成，固定缓存身份；厂商扩展更新时保持原值
    extension: Option<String>--opaque序列化source/value信封，仅推理插件解释；None保存为NULL
    impl Clone + Debug + PartialEq + Eq + Serialize + Deserialize
    行为：Agent维护内存当前值，storage仅提供同步持久读写；Block快照与回档时保留本行。

AgentLogLevel：日志级别，公开枚举
    Debug | Info | Warn | Error--数据库分别保存debug、info、warn、error

AgentLogSource：可信运行身份，公开枚举
    Driver | Tool | Host--数据库分别保存driver、tool、host

AgentLogRecord：独立Agent日志写入值，公开类型
    created_at_ms: Option<u64>--宿主时间；None由写事务填入真实写入时间
    level: AgentLogLevel
    source: AgentLogSource--宿主按原始可信运行身份填入，跨host转发保留原身份
    stage: String--阶段描述，如load、configure、execute、driver、hostlog，独立于操作路由
    message: String
    details_json: Option<serde_json::Value>--可选JSON对象，调用方结构化详情
    context_json: Option<serde_json::Value>--可选宿主关联JSON对象；turn、task、call、alias、driver_instance均可缺省，关联信息仅存于该JSON对象
    origin: Option<String>--仅由宿主确定的程序来源地址
    raw_error: Option<String>--自动故障格式化前的完整原始错误
    traceback: Option<String>--自动故障格式化前的完整Lua traceback，可用时保存

StoredAgentLog：持久日志返回值，公开类型
    sequence: u64--agent_logs独立序号
    record: AgentLogRecord--成功写入或读取时created_at_ms为Some真实存储值

StorageOperation：机械存储操作，公开枚举
    CreateBlock { name: String }
    ReadMessages { selectors: Vec<MessageSelector> }
    ReadMessageSources { sources: Vec<MessageSource> }
    ReplaceMessages { sources: Vec<MessageSource>, target: MessageSelector }
    ReadConfig
    ReadConfigText
    UpdateConfig { content: String, revision: String }
    SetConfig { path: String, value: toml::Value }
    DeleteConfig { path: String }
    ResetConfig { path: String }

MessageSelector：消息选择器
    block: String
    selection: MessageSelection

MessageSelection：选择范围，公开枚举
    All | Index(i64) | Range(i64, i64)

MessageSource：固定工作文件视图后读取的消息来源，公开枚举
    Stored(MessageSelector)
    Literal(Vec<serde_json::Value>)

RecordRange：记录范围，公开纯值类型
    before_sequence: Option<u64>--排他上界
    after_sequence: Option<u64>--排他下界
    limit: usize--正数；双界同时存在时after须小于before
    行为：after缺省时选上界之前最新limit条；有after时选下界之后最早limit条并受上界约束，仅按sequence定位，结果始终升序。
RecordPage<T>：有界读取结果，公开纯值类型
    records: Vec<T>
    next_before_sequence: Option<u64>--当前范围内仍有更早记录时为本页最小sequence
    next_after_sequence: Option<u64>--当前范围内仍有更新记录时为本页最大sequence
    行为：记录与游标由同一读事务确定；对应方向记录耗尽时游标为None，空页为成功结果。
AgentTokenUsage：公开纯值类型，Copy、Clone、Debug、Default、PartialEq、Eq
    revision: u64--已提交用量更新次数，初始0
    input_tokens: u64
    output_tokens: u64
    cache_hit_tokens: u64
    cache_reported_input_tokens: u64
    inference_count: u64
RecordChanges = tokio::sync::watch::Receiver<RecordWatermarks>
RecordWatermarks：独立持久记录水位
    agent_log: u64
    impl Clone + Copy + Debug + PartialEq + Eq

StorageValue：存储成功值，公开枚举
    Unit
    Messages(Vec<serde_json::Value>)
    Config(toml::Table)
    ConfigText { content: String, revision: String }
```

# error

## 类型

公开：
```text
StorageError：存储错误，公开类型
    kind: StorageErrorKind
    message: String
    impl Display + std::error::Error

StorageErrorKind：错误类别，公开枚举
    Closed | CloseFailed--共享来源关闭及关闭失败，可重复close收口
    OwnerMissing | Closed | InvalidRequest | InvalidRecord
    SchemaMismatch | BlockMissing | BlockConflict | InvalidRange
    ConfigInvalid | ConfigConflict | ConfigPathInvalid | ConfigTypeMismatch
    ReadFailed | WriteFailed | Cancelled | CommitUnknown | CleanupFailed | WorkerFailed
```

# 持有关系

```text
PageStore
├── pool → page_pool、pages
└── index → page_pool、blocks、block_N

Agent Entity
└── AgentStorage
    ├── StorageDatabase
    │   ├── Arc<OpenSlot> → Mutex<Weak<DatabaseState>>，DATABASES仅持槽的弱引用
    │   ├── 共享串行受理门及退役标记
    │   ├── Agent管理库连接
    │   │   ├── main.pages及page_pool--只读消息页及池身份
    │   │   ├── main.agent_config--Agent私有JSON合并补丁
    │   │   ├── main.agent_usage--累计用量
    │   │   ├── main.agent_session--固定缓存身份及opaque推理扩展
    │   │   ├── main.agent_logs--独立会话日志
    │   │   └── main.block_snapshots及snapshot_intent--快照映射与发布意图
    │   └── PageStore
    │       ├── pool--管理库独立连接
    │       └── index--snapshots/@.sqlite全部Block指针工作库
    ├── settings_path
    └── defaults--本次打开的Driver默认配置

监督Future
├── 共享reply（内部任务JoinError时使用）
└── storage_task的JoinHandle
    └── storage_task
        ├── StorageContext及共享reply
        └── WorkerGuard
            └── blocking worker的JoinHandle及结果接收端
```
