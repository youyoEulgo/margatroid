# 伪代码格式
```text
板块使用一级标题，一行注明core与plugin文件，无内容不建空模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
System区分请求事件、结果事件、任务提交与oneshot回复，使用Rust名称，空项为None。
不写独立逻辑段；持有关系使用树形图。
方法使用下列层级；--仅承载简短说明，执行逻辑写入行为。
method(args) -> xxx
    行为：
        xxx
```

# 板块定义
```text
# lib        tool_resource/core/src/lib.rs；tool_resource/plugin/src/lib.rs  路径扩展及文件读取；Plugin安装
# components tool_resource/core/src/components.rs                         Tools统一入口集合
# events     tool_resource/core/src/events.rs                             ImportTool
# system     tool_resource/plugin/src/system.rs                           导入请求与异步结果路由
# handler    tool_resource/plugin/src/handler.rs                          导入校验及记录登记
# types      tool_resource/plugin/src/types.rs                            导入上下文与异步载荷
# types pub  tool_resource/core/src/types.rs                              临时读取材料
# error      tool_resource/core/src/error.rs                              ToolResourceError
```

# lib

## 类型

公开，定义于tool_resource_core：
```text
WorldToolResourceExt：工具入口扩展，公开trait
    tool_entry(&self, owner: Entity, alias: &str) -> Result<&ToolEntry, ToolResourceError>
        行为：
            从该Agent的Tools按alias借用记录，不跨Agent查询。
    tool_path(&self, owner: Entity, alias: &str) -> Result<&Path, ToolResourceError>
        行为：
            借用同一ToolEntry.script_path。
    impl WorldToolResourceExt for World
```

公开，定义于tool_resource_plugin：
```text
ToolResourcePlugin：工具路径登记插件
    schedule: String
    impl Plugin for ToolResourcePlugin
        build(self, app: &mut App)
            行为：
                检查异步设施，拒绝重复安装；
                注册system(tool_resource_system).on::<ImportTool>().on::<ImportResult>()。
```

## 函数

公开，定义于tool_resource_core：
```text
read_tool(path: &Path) -> Result<ToolInput, ToolResourceError>
    行为：
        path是main.lua入口；规范化脚本并核对入口目录，解析同目录description.md与input.schema.json后调用read_tool_files。
read_injected_definition(definition: &InjectedToolDefinition) -> Result<(String,Value), ToolResourceError>
    行为：校验script_path为绝对路径；description与description_path恰有一个、input_schema与schema_path恰有一个；直接值检查或读取对应文件，返回有效描述和schema；文件路径要求绝对且无父跳转。
read_tool_files(description_path: &Path, schema_path: &Path, script_path: &Path) -> Result<ToolInput, ToolResourceError>
    行为：要求三个显式路径绝对且无父目录跳转；分别规范化普通文件路径，可来自不同目录。读取描述与schema，通过read_tool_definition校验，再读取UTF-8脚本，返回完整临时材料。
read_description(path: &Path) -> Result<String, ToolResourceError>
    行为：读取完整UTF-8文本，空白描述返回InvalidDefinition。
read_input_schema(path: &Path) -> Result<Value, ToolResourceError>
    行为：读取UTF-8 JSON，校验对象schema、外部引用与schema语法，返回完整值。
read_tool_definition(description_path: &Path, schema_path: &Path) -> Result<(String,Value), ToolResourceError>
    行为：依次读取描述与schema，返回定义；调用方在blocking worker执行。

```

# components

## 类型

公开：
```text
Tools：通用工具集合，tool_resource_core公开组件
    entries: BTreeMap<String, ToolEntry>
    registrations: BTreeMap<String, BoundRegistration>--私有alias记录
    updates: Option<Arc<dyn Fn(Vec<(String, ToolEntry)>) + Send + Sync>>--通用变更回调，不绑定对象或客户端
    new() -> Self
        行为：同步创建空entries、registrations及None观察回调，不要求对象、同步探针、文件读取或组件挂载。
    observe(&mut self, changed: impl Fn(Vec<(String, ToolEntry)>) + Send + Sync + 'static)
        行为：登记通用变更回调；对象及客户端同步由plugin装配，未登记时不影响工具集合使用。
    get(&self, alias: &str) -> Option<&ToolEntry>
        行为：
            return entries.get(alias)
    insert(&mut self, alias: String, entry: ToolEntry) -> Result<(), ToolResourceError>
        行为：
            调用同一insert_batch入口，成功后publish_current。
    insert_batch(&mut self, entries: Vec<(String, ToolEntry)>) -> Result<(), ToolResourceError>
        行为：
            同一入口校验整批描述/schema/脚本路径/alias后原子提交；非空成功批次调用publish_current，失败不修改集合。
    insert_registered_batch(&mut self, entries: Vec<(String, ToolEntry)>, registrations: Vec<RegistrationBinding>) -> Result<(), ToolResourceError>
        行为：insert_batch复用此入口；整批校验alias、script_path绝对路径、描述/schema及绑定可用性，再同时提交entries与凭证并发布完整公共列表一次。
    remove(&mut self, alias: &str) -> Option<ToolEntry>
        行为：删除指定项并释放凭证，实际变化才发布，不扫描任务owner。
    revoke(&mut self, alias: &str, id: RegistrationId)
        行为：仅匹配当前实际注册id才删除，迟到撤销不能删除同alias新注册。
    iter(&self) -> impl Iterator<Item = (&String, &ToolEntry)>
        行为：
            return entries.iter()
    impl Component for Tools
```

# events

## 类型

公开：
```text
ImportTool：路径登记请求，公开事件
    owner: Entity
    alias: String
    path: PathBuf--调用方通过address解析的真实入口文件
    cancel: CancellationToken
    reply: Arc<Mutex<Option<oneshot::Sender<Result<(), ToolResourceError>>>>>
    impl Event for ImportTool
```

# system

## 函数

crate公开：
```text
tool_resource_system(world: &mut World)
    处理事件：ImportTool, ImportResult
    接收结果事件：ImportResult(Result<ImportOutput, ImportTaskError>)
    提交任务：handle_import直接调用AsyncRuntimeHandle::spawn
    产出事件：监督Future发送ImportResult
    oneshot回复：Result<(), ToolResourceError>
    行为：
        ImportTool -> handle_import
        ImportResult(Ok(output) | Err(Validation(error))) -> handle_import_result；Err(Runtime)由ImportContext::drop处理回复
```

# handler

## 函数

crate公开：
```text
handle_import(world: &mut World, request: ImportTool)
    行为：
        认领reply
        validate owner、alias、cancel
        保留Arc<ImportContext>副本；在catch_unwind内从World取得AsyncRuntimeHandle和event_sender()，直接spawn监督Future。
        句柄缺失、提交被拒或提交panic时调用respond回复带原路径的WorkerFailed。
        Future等待tokio::spawn(validate_import(context))，校验错误包装为Validation，JoinError映射为Runtime，发送ImportResult。

handle_import_result(world: &mut World, result: Result<ImportOutput, ImportError>)
    行为：
        require owner有效且未cancel
        success: Tools.insert(alias, ToolEntry{description, input_schema, script_path, owner_task_id=None, owner_agent=None, binding=None})
        reply 登记结果
```

私有：
```text
ImportContext::drop(&mut self)
    行为：最后一个Arc释放时调用respond；若仍能取出原sender，回复带原路径的WorkerFailed。
validate_import(context: Arc<ImportContext>) -> Future<Output = Result<ImportOutput, ImportError>>
    行为：
        await spawn_blocking(验证规范路径和文件; read_tool)
        丢弃此次程序正文
        return ImportOutput(context, description, input_schema, script_path)
```

# types

## 类型

私有：
```text
ImportConfig：impl Resource；空安装标记，用于拒绝重复安装
ImportContext：导入上下文--owner、alias、path、cancel和原reply
ImportOutput：校验成功载荷--Arc<ImportContext>、规范化script_path、description和input_schema；脚本正文在校验后释放
ImportError：校验失败载荷--Arc<ImportContext>及ToolResourceError
ImportTaskError：Validation(ImportError) | Runtime；impl From<tokio::task::JoinError>映射Runtime
ImportResult(Result<ImportOutput, ImportTaskError>)：Clone，impl Event，crate私有结果事件
```

# types pub

## 类型

公开：
```text
ToolEntry：工具记录
    description: String
    input_schema: serde_json::Value
    script_path: PathBuf
    owner_task_id: Option<String>--生命周期任务id，来自已解析实际任务
    owner_agent: Option<String>--生命周期Agent的规范公开地址
    binding: Option<serde_json::Value>--工具自己的不透明路由数据，例如远端工具名

InjectedToolDefinition：注入项
    alias: String
    description: Option<String>
    description_path: Option<PathBuf>
    input_schema: Option<Value>
    schema_path: Option<PathBuf>
    script_path: PathBuf
    lifetime: Option<TaskReference>--省略不绑定发起者，指定实际任务作用域
    binding: Option<serde_json::Value>
    行为：
        script_path必填；描述与schema分别在直接值及文件路径中选择一个来源，注册时物化定义；owner_task_id/owner_agent由lifetime实际解析得到

ToolInput：本次工具材料
    description: String
    input_schema: serde_json::Value
    program: String
    origin: PathBuf--本次script_path副本
    description_path: PathBuf
    schema_path: PathBuf
    script_path: PathBuf
Tools::publish_current(&self)
    行为：从同一entries克隆完整公开记录后调用已登记的updates回调；None时不发布，不影响集合操作。core不依赖client_core、不发事件或借用World。

RegisterToolsRequest：Serialize + Deserialize，deny_unknown_fields
    agent: Option<String>
    tools: Vec<InjectedToolDefinition>
TaskReference：Serialize + Deserialize，deny_unknown_fields
    agent: Option<String>
    task_id: String
RegistrationId(u64)：Copy + PartialEq
    fresh() -> Self--进程内单调唯一
RegistrationBinding = (String, RegistrationId, Box<dyn Send + Sync>, Box<dyn Fn() -> bool + Send + Sync>)
BoundRegistration
    id: RegistrationId
    _guard: Box<dyn Send + Sync>
    available: Box<dyn Fn() -> bool + Send + Sync>
    行为：Tools销毁/移除释放guard解除任务登记；get/iter检查available拒绝已关闭作用域，物理删除由任务主动撤销。


```

# error

## 类型

公开：
```text
ToolResourceError：工具资源错误
    kind: ToolResourceErrorKind
    path: Option<PathBuf>
    message: String
    impl Display + std::error::Error

ToolResourceErrorKind：错误类别，公开枚举
    OwnerMissing | InvalidAlias | AliasMissing | AliasConflict | InvalidPath | FileMissing
    InvalidUtf8 | InvalidDefinition | ReadFailed | Cancelled | WorkerFailed

```

# 持有关系
```text
Agent Entity
└── Tools
    └── BTreeMap<alias, ToolEntry>
        ├── description、input_schema、script_path
        └── owner_task_id、binding

校验任务及后续ImportOutput或ImportError的事件副本
└── Arc<ImportContext>
    └── 原请求oneshot发送端
```
