# 伪代码格式

```text
板块使用一级标题，一行注明core与plugin文件，无内容不建空模块。
类型、函数使用二级标题，列出字段、签名及直接行为。
System区分请求事件、结果事件、任务提交与oneshot回复，使用Rust名称，空项为None。
不写独立逻辑段；持有关系使用树形图。
```

# 设计范围

core提供提示词读取与路径集合；plugin通过mecs异步运行时提交导入校验，使用私有结果事件返回ECS登记路径。

```text
-- core独立读取message.toml；现有ImportPrompt与read_prompt仍使用prompt.toml及PromptInput
消息资源：按资源地址提供只读的有序消息序列
    元数据：逐条明确宿主AgentMessage的具体变体和完整字段，不通过文件名、路径或调用场景推测类型。
    解析：宿主按地址定位资源，读取元数据和所引用的载荷，按消息类型校验必需字段、可选字段及数据限制。
        保持原顺序，媒体内容归入data，reasoning只保留一份；不产生厂商专属消息或传输字段。
        缺失、读取或校验失败时交付求值错误，不用默认角色替代，不返回部分序列。
    边界：MCL只持有引用，不解析资源文件；工具及其执行包装器不作为消息资源或表达式值。
```

# 板块格式

```text
# lib         core/src/lib.rs、core/src/message.rs；plugin/src/lib.rs  路径扩展及文件读取；Plugin安装
# components  core/src/components.rs  Prompts路径集合
# events      core/src/events.rs  ImportPrompt
# system      plugin/src/system.rs  导入请求与异步结果路由
# handler     plugin/src/handler.rs  路径校验与登记
# types       plugin/src/types.rs  导入上下文与异步载荷
# types pub   core/src/types.rs  临时读取材料及预算
# error       core/src/error.rs  PromptResourceError
```

# lib

## 类型

公开，定义于prompt_resource_core：
```text
WorldPromptResourceExt：提示词路径扩展，公开trait
    prompt_path(&self, owner: Entity, alias: &str) -> Result<&Path, PromptResourceError>
        行为：从Prompts借用路径，不读取文件。
    impl WorldPromptResourceExt for World
```

公开，定义于prompt_resource_plugin：
```text
PromptResourcePlugin：提示词路径登记插件
    schedule: String
    limits: PromptReadLimits
    impl Plugin for PromptResourcePlugin
        build(self, app: &mut App)
            行为：检查异步设施，拒绝重复安装；注册system(prompt_resource_system).on::<ImportPrompt>().on::<ImportResult>()。
```

## 函数

公开，定义于prompt_resource_core：
```text
read_prompt(path: &Path, limits: &PromptReadLimits) -> Result<PromptInput, PromptResourceError>
    行为：有界读取prompt.toml和content.md；校验role为system、user或assistant，正文为非空有界UTF-8；不按alias、scope或目标字段猜测角色。返回本次材料，不保存正文缓存。

read_message_resource(manifest: &Path, limits: &PromptReadLimits) -> Result<margatroid_message::Message, PromptResourceError>
    行为：以清单父目录为根，按manifest_bytes有界读取UTF-8 TOML；json_compatible递归排除日期时间和非有限浮点数后转JSON值。
        根表仅允许非空messages数组；逐表按原序要求type为system、user、assistant或tool_call，禁止sequence。
        共有可选tag、extension对象；system和user必需content；assistant可选request_id、reasoning、content、tool_calls、usage、stop_reason；
        tool_call必需tool_call_id、tool_name、content、failed；仅user和tool_call允许可选data数组。
        content为字符串或仅含file的表，后者读取UTF-8文本替换；data每项只含字符串media_type、file，以标准Base64编码文件字节并将file换为data。
        所有content的UTF-8字节和媒体原始字节逐次共扣content_bytes，每次文件读取上限为剩余额度。
        每条经serde_json::from_value::<margatroid_message::AgentMessage>校验，任意失败返回错误；全部成功调用Message::new(Vec<AgentMessage>)。
    私有open_relative：仅普通相对路径分量，拒绝反斜杠、冒号；Unix固定根目录句柄，逐级openat禁止跟随链接，末项打开前检查普通文件并非阻塞打开；
        非Unix逐级检查链接和文件类型，规范路径须位于规范根目录下。
    私有read_bytes：打开后复核普通文件和长度，最多读上限加一字节探测增长，超限报TooLarge；utf8解码失败报InvalidUtf8。
```

# components

## 类型

公开：
```text
Prompts：提示词路径集合，公开组件
    entries: BTreeMap<String, PathBuf>--私有，alias到prompt.toml规范路径
    get(&self, alias: &str) -> Option<&Path>
        行为：借用路径。
    insert(&mut self, alias: String, path: PathBuf) -> Option<PathBuf>
        行为：替换单个alias路径并返回原路径，不修改其他条目。
    remove(&mut self, alias: &str) -> Option<PathBuf>
        行为：移除路径登记。
    iter(&self) -> impl Iterator<Item = (&String, &PathBuf)>
        行为：按alias顺序遍历。
    impl Component for Prompts
```

# events

## 类型

公开：
```text
ImportPrompt：路径登记请求，公开事件
    owner: Entity
    alias: String
    path: PathBuf--调用方通过address解析的真实入口文件
    cancel: CancellationToken
    reply: Arc<Mutex<Option<oneshot::Sender<Result<(), PromptResourceError>>>>>
    impl Event for ImportPrompt
```

# system

## 函数

crate公开：
```text
prompt_resource_system(world: &mut World)
    处理事件：ImportPrompt, ImportResult
    接收结果事件：ImportResult(Result<ImportOutput, ImportTaskError>)
    提交任务：handle_import直接调用AsyncRuntimeHandle::spawn
    产出事件：监督Future发送ImportResult
    oneshot回复：Result<(), PromptResourceError>
    行为：ImportPrompt -> handle_import；ImportResult(Ok(output) | Err(Validation(error))) -> handle_import_result；Err(Runtime)由ImportContext::drop处理回复。
```

# handler

## 函数

crate公开：
```text
handle_import(world: &mut World, request: ImportPrompt)
    行为：
        认领reply；校验完整owner、alias和取消状态，读取ImportConfig.limits，构造Arc<ImportContext>。
        保留上下文副本；在catch_unwind内从World取得AsyncRuntimeHandle和event_sender()，直接spawn监督Future。
        句柄缺失、提交被拒或提交panic时调用respond回复带原路径的WorkerFailed。
        Future等待tokio::spawn(validate_import(context))，校验错误包装为Validation，JoinError映射为Runtime，发送ImportResult。

handle_import_result(world: &mut World, result: Result<ImportOutput, ImportError>)
    行为：复检owner和cancel；成功时创建或更新Prompts对应alias路径，再回复Ok(())；失败保持旧路径并回复错误。
```

私有：
```text
ImportContext::drop(&mut self)
    行为：最后一个Arc释放时调用respond；若仍能取出原sender，回复带原路径的WorkerFailed。
validate_import(context: Arc<ImportContext>) -> Future<Output = Result<ImportOutput, ImportError>>
    行为：spawn_blocking验证规范路径、必要文件及读取格式，调用read_prompt后丢弃临时正文；等待真实join，保留原请求关联并返回。
```

# types

## 类型

私有：
```text
ImportConfig：impl Resource；limits: PromptReadLimits，用于拒绝重复安装
ImportContext：导入上下文--owner、alias、path、cancel、读取预算和原reply
ImportOutput：校验成功载荷--Arc<ImportContext>及规范入口路径，不包含正文
ImportError：校验失败载荷--Arc<ImportContext>及PromptResourceError
ImportTaskError：Validation(ImportError) | Runtime；impl From<tokio::task::JoinError>映射Runtime
ImportResult(Result<ImportOutput, ImportTaskError>)：Clone，impl Event，crate私有结果事件
```

# types pub

## 类型

公开：
```text
PromptInput：本次提示词材料
    role: PromptRole
    content: String

PromptRole：提示词角色，公开枚举
    System | User | Assistant

PromptReadLimits：读取预算
    manifest_bytes: usize
    content_bytes: usize
```

# error

## 类型

公开：
```text
PromptResourceError：提示词资源错误
    kind: PromptResourceErrorKind
    path: Option<PathBuf>
    message: String
    impl Display + std::error::Error

PromptResourceErrorKind：错误类别，公开枚举
    OwnerMissing | InvalidAlias | AliasMissing | InvalidPath | FileMissing
    TooLarge | InvalidUtf8 | InvalidDefinition | ReadFailed | Cancelled | WorkerFailed
```

# 持有关系

```text
目标Entity
└── Prompts
    └── BTreeMap<alias, prompt.toml路径>

校验任务及后续ImportOutput或ImportError的事件副本
└── Arc<ImportContext>
    └── 原请求oneshot发送端

使用方操作
└── PromptInput（本次读取的临时材料）
```
