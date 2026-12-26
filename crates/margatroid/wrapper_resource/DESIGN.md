# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，只为有内容的板块建立模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
System区分请求事件、结果事件、任务提交与oneshot回复，使用Rust名称，空项为None。
逻辑写入对应函数或方法的行为；持有关系使用树形图。
```

# 设计范围

core提供包装器读取、路径集合与选择；plugin通过mecs异步运行时提交导入校验，使用私有结果事件返回ECS登记路径。

# 板块格式

```text
# lib         core/src/lib.rs；plugin/src/lib.rs  路径扩展及文件读取；Plugin安装
# components  core/src/components.rs  Wrappers与SelectedWrapper
# events      core/src/events.rs  ImportWrapper
# system      plugin/src/system.rs  导入请求与异步结果路由
# handler     plugin/src/handler.rs  路径校验与登记
# types       plugin/src/types.rs  导入上下文与异步载荷
# types pub   core/src/types.rs；core/src/lib.rs  临时读取材料、预算和包装器观察回调
# error       core/src/error.rs  WrapperResourceError
```

# lib

## 类型

公开，定义于wrapper_resource_core：
```text
WorldWrapperResourceExt：包装器路径扩展，公开trait
    wrapper_path(&self, owner: Entity, alias: &str) -> Result<&Path, WrapperResourceError>
        行为：只从Wrappers借用登记路径。
    wrapper_select(&mut self, owner: Entity, alias: Option<String>) -> Result<(), WrapperResourceError>
        行为：校验目标和alias已登记，仅调用已装配的SelectedWrapper::set，通过回调同步选择，策略由脚本管理。
    impl WorldWrapperResourceExt for World
```

公开，定义于wrapper_resource_plugin：
```text
WrapperResourcePlugin
    schedule: String
    limits: WrapperReadLimits
    impl Plugin
        build(self, app: &mut App)
            行为：检查运行设施和安装次数，重复安装触发断言，注册system(wrapper_resource_system).on::<ImportWrapper>().on::<ImportResult>()；导入创建集合时只通过core的WrapperObserverFactory绑定通用回调。
```

## 函数

公开，定义于wrapper_resource_core：
```text
read_wrapper(path: &Path, limits: &WrapperReadLimits) -> Result<WrapperInput, WrapperResourceError>
    行为：有界读取所选入口（main.sh或main.ps1）并校验UTF-8，要求源码trim后至少一个字符，返回WrapperInput {script, origin}；策略格式及具体后端由资源脚本管理。
```

# components

## 类型

公开：
```text
Wrappers：包装器路径集合，公开组件
    entries: BTreeMap<String, PathBuf>--私有alias到规范路径
    updates: Arc<dyn Fn(Vec<(String, PathBuf)>) + Send + Sync>--core通用值回调，client_core由装配方对接
    new(updates: impl Fn(Vec<(String, PathBuf)>) + Send + Sync + 'static) -> Self
    get(&self, alias: &str) -> Option<&Path>
        行为：借用路径。
    insert(&mut self, alias: String, path: PathBuf) -> Option<PathBuf>
        行为：同一insert入口替换路径，只有值变化时publish_current，返回原路径。
    remove(&mut self, alias: &str) -> Option<PathBuf>
        行为：同一remove入口删实际登记，存在时publish_current。
    iter(&self) -> impl Iterator<Item = (&String, &PathBuf)>
        行为：按alias顺序遍历。
    impl Component for Wrappers

SelectedWrapper：当前选择，Component + Clone + Debug
    data: SelectedWrapperData--只实现Deref，写入统一用set代替DerefMut
    updates: Arc<dyn Fn(Option<String>) + Send + Sync>--core通用值回调
    new(alias: Option<String>, updates: impl Fn(Option<String>) + Send + Sync + 'static) -> Self
    set(&mut self, alias: Option<String>)
        行为：仅在alias实际改变后publish。
    publish_current(&self)
SelectedWrapperData
    alias: Option<String>
    行为：通过Deref只读访问，赋值统一经set同步。

```

# events

## 类型

公开：
```text
ImportWrapper：路径登记请求，公开事件
    owner: Entity
    alias: String
    path: PathBuf--调用方通过address解析的真实入口文件
    cancel: CancellationToken
    reply: Arc<Mutex<Option<oneshot::Sender<Result<(), WrapperResourceError>>>>>
    impl Event for ImportWrapper
```

# system

## 函数

crate公开：
```text
wrapper_resource_system(world: &mut World)
    处理事件：ImportWrapper, ImportResult
    接收结果事件：ImportResult(Result<ImportOutput, ImportTaskError>)
    提交任务：handle_import直接调用AsyncRuntimeHandle::spawn
    产出事件：监督Future发送ImportResult
    oneshot回复：Result<(), WrapperResourceError>
    行为：ImportWrapper -> handle_import；ImportResult(Ok(output) | Err(Validation(error))) -> handle_import_result；Err(Runtime)由ImportContext::drop处理回复。
```

# handler

## 函数

crate公开：
```text
handle_import(world: &mut World, request: ImportWrapper)
    行为：
        认领reply；校验完整owner、alias和取消状态，读取ImportConfig.limits，构造Arc<ImportContext>。
        保留上下文副本；在catch_unwind内从World取得AsyncRuntimeHandle和event_sender()，直接spawn监督Future。
        句柄缺失、提交失败或提交panic时调用respond回复带原路径的WorkerFailed。
        Future等待tokio::spawn(validate_import(context))，校验错误包装为Validation，JoinError映射为Runtime，发送ImportResult。

handle_import_result(world: &mut World, result: Result<ImportOutput, ImportError>)
    行为：复检owner和cancel；成功时创建或更新Wrappers对应alias路径，再回复Ok(())；失败保持旧路径并回复错误。
```

私有：
```text
ImportContext::drop(&mut self)
    行为：最后一个Arc释放时调用respond；若仍能取出原sender，回复带原路径的WorkerFailed。
validate_import(context: Arc<ImportContext>) -> Future<Output = Result<ImportOutput, ImportError>>
    行为：spawn_blocking验证规范路径、必要文件及读取格式，调用read_wrapper后丢弃临时正文；等待真实join，保留原请求关联并返回。
```

# types

## 类型

私有：
```text
ImportConfig：impl Resource；limits: WrapperReadLimits，用于检测重复安装
ImportContext：导入上下文--owner、alias、path、cancel、读取预算和原reply
ImportOutput：校验成功载荷--Arc<ImportContext>及规范入口路径，正文仅用于校验
ImportError：校验失败载荷--Arc<ImportContext>及WrapperResourceError
ImportTaskError：Validation(ImportError) | Runtime；impl From<tokio::task::JoinError>映射Runtime
ImportResult(Result<ImportOutput, ImportTaskError>)：Clone，impl Event，crate私有结果事件
```

# types pub

## 类型

公开：
```text
WrapperChanged = Arc<dyn Fn(Vec<(String, PathBuf)>) + Send + Sync>
WrapperSelectionChanged = Arc<dyn Fn(Option<String>) + Send + Sync>
WrapperObserverFactory：core通用回调构造能力
    bind: Arc<dyn Fn(Entity) -> (WrapperChanged, WrapperSelectionChanged) + Send + Sync>
    for_owner(&self, owner: Entity) -> (WrapperChanged, WrapperSelectionChanged)
        行为：仅调用注入的构造函数，client_core及其他业务core由装配方对接。
    impl Resource + Clone
WrapperInput：本次包装器脚本材料
    script: String--UTF-8源码，trim后至少一个字符
    origin: PathBuf

WrapperReadLimits：读取预算
    script_bytes: usize
Wrappers::publish_current(&self)
    行为：克隆同一entries的完整alias/path后仅通过updates通用回调发布路径，策略由脚本管理。

```

# error

## 类型

公开：
```text
WrapperResourceError：包装器资源错误
    kind: WrapperResourceErrorKind
    path: Option<PathBuf>
    message: String
    impl Display + std::error::Error

WrapperResourceErrorKind：错误类别，公开枚举
    OwnerMissing | InvalidAlias | AliasMissing | InvalidPath | FileMissing
    TooLarge | InvalidUtf8 | InvalidDefinition | ReadFailed | Cancelled | WorkerFailed
```

# 持有关系

```text
目标Entity
├── Wrappers
│   └── BTreeMap<alias, 平台脚本路径>
└── SelectedWrapper
    └── Option<alias>

校验任务及后续ImportOutput或ImportError的事件副本
└── Arc<ImportContext>
    └── 原请求oneshot发送端

使用方操作
└── WrapperInput（本次读取的临时材料）
```
