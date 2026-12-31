# storage_core

`storage_core` 提供 Agent 存储的同步 API，以及 ECS 使用的组件和请求类型。
项目内依赖为 mecs 的 `core_plugin` 和 `margatroid_message`；SQLite、JSON、TOML 与 watch 由通用库提供。
领域概念与目录布局见 [Storage](../README.md)，精确行为见 [DESIGN](../DESIGN.md)。

## 核心对象

| 对象 | 接入时的作用 |
| --- | --- |
| `AgentSessionState` | 固定缓存 identity 和可空 opaque 推理会话 extension |
| `AgentStorage` | `open_storage` 返回的组件句柄，克隆共享数据库状态 |
| `StorageOperation` / `StorageValue` | Block 和配置操作及其结果 |
| `MessageSelector` / `MessageSource` | 选择 Block 消息序列的范围，指定存储或字面量来源 |
| `RecordRange` / `RecordPage<T>` | 描述排他序号范围、升序记录和双向续读游标 |
| `RecordChanges` / `RecordWatermarks` | watch 接收器与日志的已提交水位 |
| `AgentTokenUsage` | 已确认记录的 token 用量与推理次数 |
| `StorageError` / `StorageErrorKind` | 结构化错误及调用方分支依据 |

对象定义见 [types](src/types.rs)，句柄访问方法见 [components](src/components.rs)。
`settings_path()` 返回仅用于 v11 迁移的旧设置路径，`data_dir()` 返回其父目录。`open_storage` 的第三个参数提供本次打开的默认 TOML。
`same_database()` 判断共享来源，`is_open()` 读取当前开放状态。

## 从打开到关闭

以下示例使用本 crate 的测试依赖 `tempfile` 和 `serde_json`：

```rust
use serde_json::json;
use storage_core::{close_storage, open_storage, with_pages};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let storage = open_storage(
        &directory.path().join("state.sqlite"),
        &directory.path().join("setting.toml"),
        "temperature = 0.5\n",
    )?;
    let messages = serde_json::from_value(json!([{"type":"user", "content":"hello"}]))?;
    with_pages(&storage, |pages| {
        pages.create_block("session")?;
        let refs = pages.save(&messages)?;
        pages.append("session", &refs)?;
        let stored = pages.materialize(&refs)?;
        assert!(stored.items()[0].created_at_ms().is_some());
        assert_eq!(serde_json::to_value(stored).unwrap()[0]["content"], "hello");
        Ok(())
    })?;
    close_storage(&storage)?;
    Ok(())
}
```

全部文件和数据库 API 均为同步操作。异步调用方把句柄克隆移入 `spawn_blocking`，
等待 JoinHandle 和业务结果后继续生命周期；ECS 调度接入见 [storage_plugin](../plugin/README.md)。
关闭先取得共享管理锁，使全部克隆退休，再依次关闭 PageStore 和管理连接。
管理连接 `CloseFailed` 时保留该连接供显式关闭重试；退休句柄访问返回 `Closed`。
完整生命周期案例见 [close 测试](tests/close.rs)。

各规范路径的数据库可并行打开；同一路径在独立槽内初始化及复用，共享状态物理关闭后才能重开。`cargo test -p storage_core --lib close_tests` 覆盖同路径共享、多路径并行、关闭失败重试和初始化失败重试。

## 按任务查接口

- Block 创建、读取和替换：向 `execute_storage` 传入 `StorageOperation::CreateBlock { name }` 创建 Block。读取和替换使用 `MessageSelector { block, selection }`，`MessageSelection::All`、`Index` 和 `Range` 直接作用于该 Block 的唯一消息序列，见 [选择器测试](tests/selectors.rs)。
- 原子取首条：`take_block_message::<T>(&storage, name)` 返回 `Option<T>`。空序列返回 `None`，首条解码为 `T` 失败时保留原序列。`T` 需实现 `DeserializeOwned`，解码在锁内执行，存储访问限于外层调用。
- 单条原地编辑：`read_block_versioned` 返回全块消息和内容摘要；`edit_block_message` 用该摘要校验后按零基位置删除（`None`）或完整替换（`Some`，携带 sequence 时报错，替换仅使用新消息字段）。`BlockConflict` 时重读确认位置，越界返回 `InvalidRange`。见[选择器测试](tests/selectors.rs)。
- 整段移动：`move_block_messages::<T>(&storage, from, to, None)` 要求两端均已存在且名称相异，校验两端消息均能解码为 `T`，把源消息按原顺序追加到目标并清空源。只移动指针，正文保持原样。并发操作和提交失败回滚见 [选择器测试](tests/selectors.rs)。
- Agent 包存储校验：`validate_package_storage(dir)` 同步只读检查已停止或私有隔离且校验期间保持不变的目录。存储部分只归档 `state.sqlite`（v12，兼容 v11）、`snapshots/@.sqlite` 和 `block_snapshots` 登记的其余 `snapshots/<name>.sqlite`。检查 SQLite 完整性、结构、会话与用量、消息页、时间线和页引用；拒绝未完成的快照、缺失或多余的快照目录项及符号链接，不初始化、不恢复。忽略根目录其他文件，包括 `setting.toml`。校验不脱敏：消息页（含已无引用的页）、日志、配置覆盖及会话扩展可能含凭据等敏感信息。仅导入可信 `.mga` 包，内置 Assistant 启动时会自动执行自定义初始化项。
- 快照与回档：`snapshot_block(&storage, name)`、`read_block_snapshots(&storage)`、`restore_block(&storage, id)` 作用于全部 Block 的指针库，见 [快照测试](tests/snapshots.rs)。
- Agent 配置：`execute_storage` 的 `ReadConfig`、`ReadConfigText` 读取有效值和生成的 TOML。`UpdateConfig` 按版本提交整份 TOML，只保存字段变化，不保留格式或注释。`SetConfig` 覆盖、`DeleteConfig` 屏蔽、`ResetConfig` 恢复继承。见[配置与迁移](../README.md#配置与-v11-迁移)。
- 推理会话：`read_session_state` 读取固定 identity 和当前 extension；`write_session_extension` 只更新 extension，见 [schema 与会话测试](tests/schema.rs)。
- 批量创建：在 `with_pages` 内调用 `pages.create_blocks(&["history", "recent"])`，一个事务创建所有缺少的 Block。保留已有内容、顺序及引用。空批只检查开放状态；名称校验失败时直接报错，SQL 失败时整批回滚。
- 页操作：`with_pages(&storage, |pages| ...)` 同步持锁，闭包内仅通过 `pages` 操作存储。`block_len` 与 `read_range` 在同一闭包内配对使用，区间按逻辑位置计算，独立于 SQLite 行号；`first` 只取一条。`save` 只写页池，Block 保持原状；`materialize` 按引用顺序加载消息。同次多页读取共享延迟读事务并复用查询语句，重复位置仍逐次计入预算。`cargo test -p storage_core --lib page_store` 覆盖批量建块回滚及读取失败清理。
- 日志：`append_agent_log`、`read_agent_logs`，见 [日志测试](tests/agent_logs.rs)。
- 分页：`read_agent_log_page`，见 [分页测试](tests/pages.rs)。
- 提交观察：先 `subscribe_record_changes`，再读取基线与增量；通知允许合并，按水位追齐实际记录。
- 用量：`token_usage(&storage)` 复制当前汇总；`subscribe_usage(&storage)` 返回 watch 接收器，当前值及后续通知均为完整汇总，每次以最新值替换旧值。

推理产生消息页时用 `save_with_usage(&storage, &messages, &usage)` 同库提交页面和用量，每次推理计量一次。仅计量时使用 `record_usage(&storage, &usage)`。校验失败时仍提交用量。写页失败后，仅在用量已更新、事务确认回滚且页池仍开放时单独补记一次。提交结果待确认时停止重试。回档时保留单行汇总，`revision` 和 `inference_count` 从零同步递增；所有 token 计数按 u64 饱和相加。
`cache_reported_input_tokens` 只累计明确报告 `cache_hit_tokens` 的输入量，报告 0 也计入，缺失或 null 时该项保持原值。
`save_with_usage`、`record_usage` 的提交、回滚与重开行为见[用量测试](tests/history_entries.rs)。

`RecordRange.limit` 要求正数，双界要求 `after_sequence < before_sequence`，
数值要求位于 SQLite 整数范围；范围错误返回 `InvalidRange`。
`CommitUnknown` 表达提交事实待确认，`CleanupFailed` 表达连接清理故障并退休共享状态。
按点分路径编辑 JSON 合并补丁的逻辑见 [config](src/config.rs)。

管理库 schema 为 v12，普通打开 v11 返回 `SchemaMismatch`。只有管理库路径不存在时才创建新库；已有零字节文件或空结构 SQLite 库不会自动初始化。新建时在唯一 `agent_session` 行生成 256-bit 随机缓存身份，
默认 extension 为 `None`。重开校验该行，缺行或损坏明确失败；v10 等旧版本直接报错，保留原库。
`extension` 是序列化的 source/value 信封，仅推理插件解释；存储逐字保存可空文本，
JSON 解析由推理插件负责，扩展独立于消息页和 Block。Agent 维护内存当前状态，持久写入确认后更新其内存值。
仅在扩展值变化时执行 UPDATE，identity 和记录水位保持原值。
Block 快照及恢复只影响 Block，Agent 会话状态保持原值。

写页时，`PageStore::save` 在事务前校验整批已物化消息；`save_values` 在同一事务中对每条 JSON 先反序列化并调用同一 `AgentMessage::validate_for_page`，再分列插入，任一条校验失败则整批回滚。Assistant 须含有效正文或工具调用，只有思考的中止片段校验失败。读取旧页、复用页引用和恢复索引时保留原页数据。`cargo test -p storage_core --test message_layout` 覆盖两条入口。


## 显式升级与临时导出

`inspect_storage(&state)` 返回 `StorageVersion { version, current, can_upgrade }`。它不新建库，也不检查消息页或快照；已知版本结构不符会报错，未知版本返回原版本号且不可升级。`can_upgrade` 表示从该版本有唯一、严格递增的完整迁移链到当前版本，不保证完整性校验会通过。各步在同一事务内执行，任一步失败则整链回滚。

升级前停止 Agent、关闭所有连接，确保操作期间没有其他进程改动目录。`backup_path` 指向已存在目录中的**新文件**，不能放入 `snapshots/`。备份是未经脱敏的旧 `state.sqlite`，不包含快照或设置，不能代替完整 Agent 备份。迁移失败后已发布的备份仍保留；重试须指定新路径。原子替换前中断只可能留下临时文件，不会发布半迁移的库。遇到 `CommitUnknown` 时先重新检查版本，不要直接覆盖或重试。

导出时仅处理已隔离的完整临时副本（包含旧 `setting.toml`，若有）。下面的 `stage` 是导出临时目录，备份放在包目录之外：

```rust
use storage_core::{close_storage, inspect_storage, open_storage, upgrade_storage, validate_package_storage};

fn prepare_export(stage: &tempfile::TempDir, defaults: &str) -> Result<(), Box<dyn std::error::Error>> {
    let dir = stage.path();
    let state = dir.join("state.sqlite");
    let settings = dir.join("setting.toml");
    validate_package_storage(dir)?;
    let backup_dir = tempfile::tempdir()?;
    if inspect_storage(&state)?.can_upgrade {
        upgrade_storage(&state, &settings, defaults, &backup_dir.path().join("state.bak"))?;
    }
    let storage = open_storage(&state, &settings, defaults)?;
    close_storage(&storage)?;
    validate_package_storage(dir)?;
    Ok(())
}
```
