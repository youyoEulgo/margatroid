Margatroid领域实现契约；共享Client槽位与直接同步投递已实现，运行进程需使用相应构建。

# 伪代码格式

```text
板块：一级标题，按职责仅列出core与plugin的实际文件。
类型、函数：二级标题，区分公开、crate公开与私有。
类型列字段、签名及直接行为；System列处理事件、闭包结果、提交闭包及产出事件。
属性省略Rust Attribute；持有关系使用树形图。
业务plugin仅向下依赖core和mecs；core仅暴露领域数据与能力。
```

# 板块格式

```text
# lib         core/src/lib.rs；core/src/shared.rs；core/src/output.rs；core/src/probe.rs；core/src/probe_factory.rs；plugin/src/lib.rs  公开出口、Clients、SyncContext、UpdateProbe、ProbeFactory及插件安装
# components  core/src/shared.rs  连接身份仅由Clients资源持有
# events      core/src/events.rs  注册和断连领域事件
# system      plugin/src/system.rs  事件路由
# handler     plugin/src/handler.rs  连接身份注册与清理
# types pub   core/src/types.rs；core/src/shared.rs；core/src/output.rs；core/src/probe.rs；core/src/probe_factory.rs  身份、投递及同步能力
# error       core/src/error.rs；core/src/output.rs  ClientError与ClientPrepareError
```

# lib

## 类型

公开，定义于client_core：
```text
Clients：Client领域Resource及网络/异步任务共用能力
    inner: Arc<ClientSlots>
    default() -> Self
    same_instance(&self, other: &Self) -> bool
    allocate(&self) -> Option<(ConnectionId, ClientReceiver, CancellationToken)>
        行为：为每次连接分配全新的ConnectionId、唯一有界出站队列、取消能力及请求登记集合，插入待注册槽位。
    claim(&self, connection: ConnectionId, id: &str) -> Option<Arc<RequestTicket>>
        行为：在同一连接表中登记连接内唯一的在途id，ticket释放时移除。
    get(&self, connection: ConnectionId) -> Option<ClientSender>
    adopt(&self, connection: ConnectionId, sender: ClientSender) -> Result<(), ClientError>
        行为：显式接入已有传输能力，ConnectionId重复时返回错误；生产WebSocket使用allocate。
    registered(&self, connection: ConnectionId) -> Option<Arc<ClientIdentity>>
        行为：读取唯一身份记录，待注册或已移除时返回None。
    select(&self, targets: &[ClientSelector]) -> Vec<(ConnectionId, ClientSender)>
        行为：短暂持有读锁，筛选已注册、队列开放且取消令牌仍活跃的槽位，匹配Type、Name或Broadcast，按ConnectionId去重；释放锁后才编码或入队。
    commit_registration(&self, connection: ConnectionId, identity: Arc<ClientIdentity>) -> Result<(), ClientError>
        行为：核对identity.connection_id与参数一致、client_type为webui及名称有效；同一写锁验证槽位仍存在、sender存活、单次注册及名称唯一，再同时发布身份与名称索引。
    remove(&self, connection: ConnectionId) -> bool
        行为：从共享表和名称索引移除并取消槽位，后续选择跳过该槽位；重复移除返回false。
    initialize(&self, connection: ConnectionId)
        行为：注册成功后为符合条件的现存状态源投递StateKey，仅读取当前值；chunk、日志、Execution及历史事件仅按后续投递顺序交付。
    register_source(&self, key: SyncKey, targets: Arc<[ClientSelector]>, prepare: StatePrepare) -> SyncSource
        行为：登记owned状态读取源并分配epoch，替换同key旧来源先使其失效；立即向当前符合条件的连接排入一次该StateKey。
    publish_state(&self, source: &SyncSource, revision: u64)
        行为：检查来源存活及版本，缓存轻量来源信息；遍历当前select结果直接调用sender.try_send_state。
    send_ordered(&self, targets: &[ClientSelector], frame: Arc<ClientFrame>)
        行为：仅向当前select结果直接投递有序具体帧，初始化索引保持原状。
    send_scoped(&self, targets: &[ClientSelector], frame: Arc<ClientFrame>, active: Arc<AtomicBool>)
        行为：来源仍存活才选择当前接收者，发送项携带同一来源有效标记；writer取帧时复检，来源失效则丢弃旧帧。
    retire_source(&self, source: &SyncSource)
        行为：直接将来源标为失效，移除初始化入口及旧pending状态。清理独立于ECS事件和运行帧。
    impl Resource + Clone
        行为：World、DTO State、同步入口及异步监控克隆同一个Arc。

SyncContext<T>：状态同步能力
    clients: Clients
    source: SyncSource
    marker: PhantomData<fn() -> T>
    new(clients: Clients, key: SyncKey, targets: Arc<[ClientSelector]>, snapshot: impl Fn() -> Result<(u64, T), ClientPrepareError> + Send + Sync + 'static, encode: impl Fn(T) -> Result<Arc<ClientFrame>, ClientPrepareError> + Send + Sync + 'static) -> Self
        行为：将owned读取及编码封装为StatePrepare，执行时spawn_blocking并await至完成；异步端只捕获Weak领域数据，World留在同步端。
    publish(&self, revision: u64)
        行为：实际更新后调用Clients.publish_state，按当前注册身份选择发送器。
    close(&self)
        行为：Clients.retire_source失效当前来源并移出初始化索引。
    source(&self) -> &SyncSource
    impl Clone
UpdateProbe<T>
    callback: Arc<dyn Fn(T) + Send + Sync>
    new(callback: impl Fn(T) + Send + Sync + 'static) -> Self
    publish(&self, value: T)
        行为：所属领域唯一写入口在实际变化后提交typed派生纯值；装配层须将回调绑定到公共视图及Clients。
ProbeFactory<T>
    callback: Arc<dyn Fn(Entity) -> UpdateProbe<T> + Send + Sync>
    new(callback: impl Fn(Entity) -> UpdateProbe<T> + Send + Sync + 'static) -> Self
    for_owner(&self, owner: Entity) -> UpdateProbe<T>
    impl Clone + Resource（T: Send + Sync + 'static）

```

公开，定义于client_plugin：
```text
ClientPlugin
    schedule: String
    new() -> Self
    impl Default
    with_schedule(self, schedule: impl Into<String>) -> Self
    impl Plugin
        build(self, app: &mut App)
            行为：检查运行计划和安装标记；复用已有Clients，槽位缺失时安装唯一默认槽位；仅安装注册及断连System。
                system(client_registration_system).on::<RegisterClient>()
                system(client_disconnect_system).on::<ClientDisconnected>()
```

私有，定义于client_plugin：
```text
ClientPluginInstalled：安装标记，Resource
```

# components

## 类型

本领域以Clients Resource持有连接身份。

# events

## 类型

公开，定义于client_core：
```text
ClientRegistrationReply = Arc<Mutex<Option<oneshot::Sender<Result<RegisteredClient, ClientError>>>>>
RegisterClient
    id: String
    connection_id: ConnectionId
    client_type: String
    name: Option<String>
    reply: ClientRegistrationReply
    impl Event + Clone + Debug
    行为：仅从同一Clients槽位取得sender。
ClientDisconnected
    connection_id: ConnectionId
    impl Event + Clone + Debug
    行为：传输任务移除共享槽位后通知连接记录清理，包括尚待注册的连接；沿同一Clients实例幂等处理。
```

# system

## 函数

crate公开：
```text
client_registration_system(world: &mut World)
    处理事件：RegisterClient
    接收闭包结果：None
    提交闭包：None
    产出事件：None
    oneshot回复：Result<RegisteredClient, ClientError>
    行为：逐条调用handle_client_registration。
client_disconnect_system(world: &mut World)
    处理事件：ClientDisconnected
    接收闭包结果：None
    提交闭包：None
    产出事件：None
    行为：逐条调用handle_client_disconnect。
```

# handler

## 函数

crate公开：
```text
handle_client_registration(world: &mut World, request: &RegisterClient)
    行为：认领原reply，调用register_client；成功后initialize当前连接，再通过原oneshot回复；回复丢失时只清理本次注册。
handle_client_disconnect(world: &mut World, event: &ClientDisconnected)
    行为：幂等移除共享连接槽位并取消其发送能力。
```

私有：
```text
register_client(world: &World, request: &RegisterClient) -> Result<RegisteredClient, ClientError>
    行为：
        校验请求id、webui类型和名称，名称缺省为连接id。
        用connection_id、client_type及name构造登记后固定的ClientIdentity，调用Clients.commit_registration统一复核及提交。
        返回RegisteredClient{name,client_type}。initialize在提交成功后通过同一共享槽位发送匹配的状态来源。
valid_client_name(value: &str) -> bool
    行为：空串、点、双点或含控制字符、斜杠、反斜杠、冒号的名称返回false，其余返回true。
```

# types pub

## 类型

公开，定义于client_core：
```text
ConnectionId：每次分配唯一的newtype(u64)，Copy + Clone + Debug + Eq + Hash + Ord + Display
ClientIdentity
    connection_id: ConnectionId
    client_type: String
    name: String
    impl Clone + Debug
ClientSelector
    Broadcast | Type(String) | Name(String)
    impl Clone + Debug + Eq
ClientSlots
    registry: RwLock<Registry>
    sources: Mutex<BTreeMap<SyncKey, SyncSource>>
Registry
    entries: BTreeMap<ConnectionId, ClientSlot>
    names: BTreeMap<String, ConnectionId>
ClientSlot
    sender: ClientSender
    identity: Option<Arc<ClientIdentity>>
    active: Arc<Mutex<BTreeSet<String>>>
    行为：cancel共享sender内部的唯一取消状态。
RequestTicket
    id: String
    connection: ConnectionId
    active: Arc<Mutex<BTreeSet<String>>>
    impl Drop：释放在途id
SyncKey
    topic: String
    object: String
SyncSource(Arc<StateSource>)
StateSource
    key: SyncKey
    epoch: u64
    active: AtomicBool
    revision: AtomicU64
    targets: Arc<[ClientSelector]>
    prepare: StatePrepare
    行为：key/epoch/active控制来源归属；revision仅在推进时发布，prepare只持Weak状态读取。
StatePrepare = Arc<dyn Fn() -> PrepareFuture + Send + Sync>
PrepareFuture = Pin<Box<dyn Future<Output = Result<PreparedState, ClientPrepareError>> + Send>>
PreparedState
    revision: u64
    frame: Arc<ClientFrame>
    行为：source由ClientReceiver.preparing保存，版本取实际读取快照时刻。
ClientFrame
    Text(String) | Binary(Vec<u8>) | Close { code: u16, reason: String }
OutputItem（私有）
    Ordered { frame: Arc<ClientFrame>, active: Option<Arc<AtomicBool>> }
    State(SyncKey)
ClientOutput
    pending: Mutex<BTreeMap<SyncKey, SyncSource>>
    cancel: CancellationToken
ClientSender
    sender: mpsc::Sender<OutputItem>
    output: Arc<ClientOutput>
    channel(capacity: usize) -> (ClientSender, ClientReceiver)
    try_send(&self, frame: ClientFrame) -> Result<(), ClientSendError>
    try_send_shared(&self, frame: Arc<ClientFrame>) -> Result<(), ClientSendError>
    try_send_scoped(&self, frame: Arc<ClientFrame>, active: Arc<AtomicBool>) -> Result<(), ClientSendError>
        行为：仅有界入队；Full/Closed立即取消连接并终止有序帧投递。
    try_send_state(&self, source: SyncSource) -> Result<(), ClientSendError>
        行为：pending首次出现key时排一个State项，已有key时只替换为最新有效来源；队列只存键，pending直接持有来源。
    cancel(&self)
    cancel_token(&self) -> CancellationToken
    is_closed(&self) -> bool
    impl Clone + Debug
ClientReceiver
    receiver: mpsc::Receiver<OutputItem>
    output: Arc<ClientOutput>--仅共享输出状态，最后一个sender释放后可检测队列结束
    preparing: Option<(SyncSource, PrepareFuture)>
    sent: BTreeMap<SyncKey, (u64, u64)>
    recv(&mut self) -> Future<Output = Option<ClientFrame>>
        行为：Ordered复检可选active，State取pending最新来源并在preparing保存Future；prepare完成后复检来源和已发送epoch/revision，旧内容跳过。
        取消本次recv Future时保留preparing，下次继续等待同一worker的读取结果。
    try_recv(&mut self) -> Result<ClientFrame, mpsc::error::TryRecvError>
    close(&mut self) -> Future<Output = ()>
        行为：取消连接、关闭队列、清空pending，持有已有preparing并等待worker退出。
    impl Drop：请求取消，正常网络退出先await close。

RegisteredClient
    name: String
    client_type: String
    impl Clone + Debug + PartialEq + Eq
```

# error

## 类型

公开：
```text
ClientError
    InvalidRequest | InvalidClientType | InvalidName | DuplicateName
    DuplicateClient | ConnectionMissing
ClientSendError
    Full | Closed
ClientPrepareError
    SourceClosed | EncodeFailed | TooLarge | ReadFailed
    行为：SourceClosed丢弃旧来源；其余错误在异步端记录诊断并按协议关闭受影响连接，处理到此结束。
```

# 持有关系

```text
compose创建唯一Clients
├── World Resource
├── ClientPlugin
├── DTO State / Axum handler
├── 异步文件与记录监控
└── 同步领域统一更新入口
    └── SyncContext / scoped有序发送
        └── 同一个Arc<ClientSlots>
            ├── 待注册及已注册ClientSlot
            │   ├── 同一ClientIdentity Arc（与请求执行来源共享）
            │   └── ClientSender → 每连接唯一有界队列
            └── 各连接共享的状态来源索引（按需独立读取并编码JSON）

Axum serve_connection
├── 唯一ClientReceiver
├── owned状态prepare / 具体有序帧
└── 唯一socket writer
```
