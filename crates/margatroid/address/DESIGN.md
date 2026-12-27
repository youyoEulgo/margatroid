# 伪代码格式

```text
板块：一级标题，按职责仅列出实际文件。
类型、函数：二级标题，区分公开与私有。
TypeName：中文名称，可见性类型--用途
    field: Type--字段说明
    method(...) -> ReturnType
        行为：直接描述操作及错误
函数：写明签名和直接行为。
属性：省略Rust Attribute。
持有关系：文末使用树形图。
```

# 板块格式

```text
# lib         src/lib.rs  公开入口与World节点寻址、查重扩展
# components  src/components.rs  实体节点Address组件
# handler     src/handler.rs  文件资源路径定位
# types pub   src/types.rs  文件资源地址解析值
# error       src/error.rs  解析、寻址与文件定位错误
```

# lib

```text
crate address：core
    下层依赖：mecs::core_plugin中的Component、Entity、Resource、World
    通用依赖：标准库
    依赖范围：仅上述下层与通用依赖
    调用方向：plugin → address → mecs
    职责：提供节点地址组件、World查询、文件资源地址解析及文件定位。
        文件定位属于core，IO只使用标准库。
        业务plugin、System、事件、跨领域装配及生命周期编排均在本crate职责之外。
```

## 类型

公开：
```text
WorldAddressExt：实体节点地址注册与查询扩展，公开trait，实现在World上
    register_address(&mut self, entity: Entity, address: &str) -> Result<Address, AddressError>
        行为：调用Address::validate，再用is_alive检查完整实体，失效返回EntityMissing；调用address_index().register(entity, address)，返回组件供调用方挂载。
    address_index(&mut self) -> Arc<AddressIndex>
        行为：已存在AddressRegistry时克隆其Arc；否则用AddressIndex::new创建Arc，将其克隆包装为唯一AddressRegistry插入World，返回原Arc。
    entity_by_address(&self, address: &str) -> Result<Entity, AddressError>
        行为：只读查询。有AddressRegistry时调用其索引的resolve；注册表缺失时调用Address::validate，合法路径返回EntityMissing。
    address_exists(&self, address: &str) -> Result<bool, AddressError>
        行为：调用entity_by_address，成功返回true，EntityMissing返回false，其余错误原样返回。
```

私有：
```text
AddressRegistry：World节点注册表，私有元组结构，impl Resource
    0: Arc<AddressIndex>--本World共享的索引
```

# components

## 类型

公开：
```text
Address：实体节点注册的唯一持有者，公开组件，仅内部构造，以移动转移唯一所有权，省略Clone实现
    value: Arc<str>--私有，完整绝对节点路径，与两张表共享字符串
    entity: Entity--私有，注册时的完整实体
    index: Weak<AddressIndex>--私有，指向注册时的索引
    validate(value: &str) -> Result<&str, AddressError>
        行为：路径以/开头；/表示根节点，其余路径由一个或多个长度为正的节点段组成。
            相对路径、空段、根节点以外的尾部/、节点段.或..、反斜杠、冒号及控制字符均触发InvalidNodePath。
            按大小写精确校验，原样返回输入切片，保留前导/和各段。
            实体Address仅接受节点路径；带kind/scope/tag的type:scope/name:tag由ParsedAddress::parse单独解析。
            校验仅处理字符串，独立于文件系统、符号链接及磁盘目录。组件构造、注册、实体及父节点创建由调用方另行发起。
    as_str(&self) -> &str
        行为：返回完整节点路径。
    entity(&self) -> Entity
        行为：返回注册实体，保留代际。
    impl Component + Debug for Address
    impl Drop for Address
        drop(&mut self)
            行为：升级index失败则返回。取得entries写锁，仅当路径对应本实体且本实体对应本路径时同时删除两项。

AddressIndex：公开只读查询索引
    entries: RwLock<Entries>--私有，两张表共用一把锁；读写锁中毒时均取回内部守卫
    resolve(&self, address: &str) -> Result<Entity, AddressError>
        行为：调用Address::validate，仅在索引读锁内按完整路径精确查by_address，复制Entity或返回EntityMissing。
    new() -> Self--仅父模块可见
        行为：初始化受读写锁保护的空Entries。
    register(self: &Arc<Self>, entity: Entity, address: &str) -> Result<Address, AddressError>--仅父模块可见
        行为：在同一写锁内检查by_address和by_entity，任一键已存在即保留原表并返回DuplicateAddress。
            将已校验路径转为Arc<str>，克隆到正反两表，返回持有路径、实体和Arc::downgrade(self)的Address。
```

私有：
```text
Entries：双向映射，私有结构，impl Default
    by_address: HashMap<Arc<str>, Entity>
    by_entity: HashMap<Entity, Arc<str>>
```

# handler

## 函数

公开：
```text
resolve_file(root: &Path, address: &str) -> Result<PathBuf, AddressError>
    行为：
        解析type:scope/name:tag，tag须显式填写且长度为正。
        按资源类型的磁盘布局解析真实入口文件，driver和tool入口均为main.lua，message入口为message.toml，wrapper入口按编译目标选择（Windows为main.cmd，其余为main.sh）；类型对应根目录由调用方提供。
        规范化root与候选路径，要求候选仍位于root内且为真实普通文件。
        返回规范绝对路径；格式错误、路径越界、入口缺失或入口类型有误时返回错误。

query_resources(roots: &ResourceRoots, query: &ResourceQuery) -> Result<Vec<ResourceFile>, AddressError>
    行为：同步只读枚举目录项与路径，异步调用方在blocking worker执行。
        可选type限driver/tool/message/wrapper，scope与name遵循文件资源段规则；各条件精确匹配并取交集，省略项匹配全部值，返回所有tag。
        仅扫描匹配的scope/name目录，跳过入口残缺、名称错误及链接越界的项；类型根缺失返回空列表，目录读取失败返回错误。
        入口path沿resolve_file规则，driver与tool的tool_path均为Some(path)，message与wrapper的tool_path为None。
        每次独立读取当前文件系统，仅返回按type/scope/name/tag稳定升序排列的结果。
```

# types pub

## 类型

公开：
```text
ResourceRoots：文件资源根配置，Resource + Clone
    driver: PathBuf
    tool: PathBuf
    message: PathBuf
    wrapper: PathBuf
    new(resource_root: impl AsRef<Path>) -> Self
        行为：仅以compose显式注入的resource_root在内存中拼接agent-drivers/tools/messages/wrappers目录，路径独立于HOME。
    root(&self, kind: &str) -> Result<&Path, AddressError>
        行为：返回四类根之一，其他类型返回InvalidPart。
ResourceQuery：资源筛选，Clone + Default
    resource_type: Option<String>
    scope: Option<String>
    name: Option<String>
    validate(&self) -> Result<(), AddressError>
        行为：校验类型及各单段；空段、路径遍历和分隔符错误触发校验失败，模糊匹配符按字面值处理。
ResourceFile：本次查询的owned值
    address: ParsedAddress
    path: PathBuf
    tool_path: Option<PathBuf>

ParsedAddress：解析后的文件资源地址，公开值类型
    kind: String--类型段
    scope: String--作用域
    name: String--名称
    tag: String--标签
    parse(value: &str) -> Result<Self, AddressError>
        行为：接受type:scope/name:tag，tag须显式填写。类型由小写ASCII字母、数字、下划线或短横线组成；其余段为空、等于点或双点、含路径分隔符、控制字符或冒号时返回错误。
    impl Display for ParsedAddress
        行为：输出type:scope/name:tag。
```

# error

## 类型

公开：
```text
AddressError：地址错误，公开枚举
    InvalidFormat
    InvalidPart
    InvalidNodePath
    EntityMissing--注册实体已失效或路径缺少绑定
    DuplicateAddress--路径或实体已注册
    PathOutsideRoot
    FileMissing
    NotFile
    Io(std::io::Error)
    impl Display for AddressError
        行为：InvalidNodePath说明实体要求绝对节点路径；InvalidFormat及InvalidPart保留文件资源格式和段校验含义，其余错误输出分类及必要路径信息。
    impl std::error::Error for AddressError
```

# 持有关系

```text
业务plugin
└── address（core）
    └── mecs::core_plugin

World
├── AddressRegistry
│   └── Arc<AddressIndex>（与查询方共享）
│       └── RwLock<Entries>
│           ├── by_address：路径 → 完整Entity
│           └── by_entity：完整Entity → 路径
└── Entity
    ├── Address（挂载前或取出后由调用方持有）
    │   ├── Arc<str>
    │   ├── Entity
    │   └── Weak<AddressIndex>
    └── 领域组件

调用方
├── ParsedAddress（文件资源解析期间的临时值）
└── resolve_file返回的PathBuf

各领域集合组件
└── BTreeMap<String, PathBuf>
    ├── key：alias
    └── value：实际文件路径
```
