# 伪代码格式

```text
板块使用一级标题，一行注明文件；仅为已有定义列出模块。
类型、函数使用二级标题；列出字段、签名和直接行为。
逻辑写入对应函数行为；持有关系使用树形图。
```

# 板块格式

```text
# lib         core/src/lib.rs；core/src/ui.rs  Driver读取及UI资源观察入口
# types pub   core/src/types.rs；core/src/ui.rs  清单、预算、UI资源及本次启动材料
# error       core/src/error.rs；core/src/ui.rs  Driver读取错误、DriverUiError
```

# lib

## 函数

公开：
```text
read_driver(manifest_path: &Path, limits: &AgentDriverReadLimits) -> Result<AgentDriverInput, AgentDriverError>
    行为：只对给定Lua入口进行有界读取和UTF-8校验，返回program/origin；配置和UI各用独立入口与显式路径。

read_initial_settings(path: &Path, limit: usize) -> Result<String, AgentDriverError>
    行为：有界读取明确传入的配置文件并校验TOML，保留原始文本；文件缺失、类型错误、UTF-8或TOML校验错误均返回失败，路径仅取传入值。

read_driver_ui(ui_path: &Path, limits: DriverUiReadLimits) -> Result<Option<Arc<DriverUiBundle>>, DriverUiError>
    行为：
        直接读取ui_path指定目录；目录缺失返回None，存在时要求index.html。
        在blocking worker内递归读取普通文件，以规范化相对路径排序；UI目录根为符号链接时返回PathInvalid，所有最终文件路径限制在所指定的UI根内；UI目录可独立于程序或配置目录。
        读取前后复核文件集合及内容；变化时返回Unstable，由监控继续合并重读。
        raw_bytes为原始数据及路径和媒体类型的累计读取预算，上限32MiB，超出返回TooLarge；媒体类型由路径确定，路径缺少匹配类型时使用application/octet-stream。
        对规范排序的路径、媒体类型和原始字节计算SHA-256，返回完整owned集合。

open_driver_ui_watch(ui_path: PathBuf, on_change: Arc<dyn Fn(DriverUiState) + Send + Sync>) -> (DriverUiWatch, DriverUiMonitor)
    行为：Agent创建参数中的UI来源安装时构造独立取消能力及Initializing状态；注入的UI同步上下文绑定该次来源，Agent异步启动流程负责启动DriverUiMonitor。

run_driver_ui_monitor(context: DriverUiMonitor) -> Future<Output = Result<(), DriverUiError>>
    行为：
        在blocking worker初始化notify监控，观察传入UI目录及其父目录以识别创建、删除和替换；过滤该UI目录之外的变化，各Agent独立持有watch。
        初始化立即读取一次；后续新增、修改、删除使用100ms安静窗口合并，再调用read_driver_ui；完整读取及新状态publish同在blocking worker内执行。
        Unstable保留待处理状态并重读；其他读取错误发布Failed并保持后续观察，路径恢复后重新发布Ready。
        读取或监控初始化错误进入有间隔的恢复尝试，取消后等待正在执行的blocking worker真实返回。
        更新core状态时只持短锁，释放锁后调用on_change；初次稳定结果及后续内容或错误状态变化才通知，相同Ready内容或相同错误保持等待。
        on_change由DTO在实际来源安装时绑定，更新DTO版本化UiDelivery后经SyncContext直接选择当前Clients投递StateKey，编码资源在对应来源的稳定缓存中只生成一次；队列仅保留StateKey。
        UI读取结果仅发布到原Agent仍有效的source；退出等待真实读取及notify收口。
        取消后释放notify句柄并返回，完整监控Future退出才算清理结束。

DriverUiWatch::state(&self) -> DriverUiState
    行为：短锁克隆当前状态，供纯查询读取。
DriverUiWatch::cancel(&self)
    行为：触发本监控取消能力。
DriverUiWatch::is_cancelled(&self) -> bool
    行为：读取取消状态，供DTO在异常终结后重新建立观察。
DriverUiWatch::publish(&self, state: DriverUiState)
    行为：发布稳定读取结果，锁外交付on_change，供DTO安装的typed回调构造网络投影并通过同一Clients共享槽位直接投递，全程独立于ECS事件、World和RuntimeHandle。
```

# types pub

## 类型

公开：
```text

Agent初始化资源材料
    行为：Lua入口、默认配置文件与UI目录独立。每次创建Agent时读取指定路径的默认配置，由存储层合并Agent私有覆盖；UI只读取创建时传入的目录。

AgentDriverInput：本次启动材料
    program: String
    origin: PathBuf

DriverUiReadLimits
    raw_bytes: usize
DriverUiBundle
    revision: String
    entry: String
    files: Vec<DriverUiFile>
    impl Clone + Debug + PartialEq + Eq
DriverUiFile
    path: String
    media_type: String
    data: Vec<u8>
    impl Clone + Debug + PartialEq + Eq
DriverUiState
    Initializing
    Ready(Option<Arc<DriverUiBundle>>)
    Failed(DriverUiError)
    impl Clone + Debug + PartialEq + Eq
DriverUiWatch
    shared: Arc<DriverUiShared>
    impl Clone
    state(&self) -> DriverUiState
    cancel(&self)
    is_cancelled(&self) -> bool
    publish(&self, state: DriverUiState)
DriverUiShared
    state: RwLock<DriverUiState>
    cancel: CancellationToken
    on_change: Arc<dyn Fn(DriverUiState) + Send + Sync>
DriverUiMonitor
    ui_path: PathBuf
    limits: DriverUiReadLimits
    watch: DriverUiWatch

AgentDriverReadLimits：读取预算
    program_bytes: usize
    settings_bytes: usize
```

# error

## 类型

公开：
```text
AgentDriverError：读取错误，公开枚举
    InvalidPath | FileMissing | TooLarge | InvalidUtf8
    InvalidManifest | InvalidDefaultSettings | ReadFailed(String)
    impl Display + std::error::Error

DriverUiError
    Initializing | EntryMissing | ReadFailed(String) | PathInvalid | TooLarge | Unstable
    impl Clone + Debug + PartialEq + Eq + Display + std::error::Error
```

# 持有关系

```text
创建Agent的注入方法
├── Driver显式传入的config_path与ui_path
├── 每次打开存储时传入config_path所指的Driver默认TOML
└── 文件准备并连接后发送StartAgent<AgentStorage>

SourcesInstalled通知携带实际ui_path，由DTO绑定通用UI观察回调
├── DriverUiWatch
│   └── Arc<DriverUiShared>
│       ├── 稳定完整资源集合或错误
│       ├── CancellationToken
│       └── DTO的on_change回调
└── run_driver_ui_monitor
    ├── notify文件监控
    └── blocking读取任务
```
