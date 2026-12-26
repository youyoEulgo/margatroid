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
`settings_path()` 返回实际设置路径，`data_dir()` 返回设置文件所在目录。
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

各规范路径的数据库可并行打开；同一路径在独立槽内初始化及复用，共享状态物理关闭后才能重开。设置文件另按路径互斥。`cargo test -p storage_core --lib close_tests` 覆盖同路径共享、多路径并行、关闭失败重试和初始化失败重试。

## 按任务查接口

- Block 创建、读取和替换：向 `execute_storage` 传入 `StorageOperation::CreateBlock { name }` 创建 Block。读取和替换使用 `MessageSelector { block, selection }`，`MessageSelection::All`、`Index` 和 `Range` 直接作用于该 Block 的唯一消息序列，见 [选择器测试](tests/selectors.rs)。
- 原子取首条：`take_block_message::<T>(&storage, name)` 返回 `Option<T>`。空序列返回 `None`，首条解码为 `T` 失败时保留原序列。`T` 需实现 `DeserializeOwned`，解码在锁内执行，存储访问限于外层调用。
- 单条原地编辑：`read_block_versioned` 返回全块消息和内容摘要；`edit_block_message` 用该摘要校验后按零基位置删除（`None`）或完整替换（`Some`，携带 sequence 时报错，替换仅使用新消息字段）。`BlockConflict` 时重读确认位置，越界返回 `InvalidRange`。见[选择器测试](tests/selectors.rs)。
- 整段移动：`move_block_messages::<T>(&storage, from, to, None)` 要求两端均已存在且名称相异，校验两端消息均能解码为 `T`，把源消息按原顺序追加到目标并清空源。只移动指针，正文保持原样。并发操作和提交失败回滚见 [选择器测试](tests/selectors.rs)。
- Agent 包存储校验：`validate_package_storage(dir)` 同步只读检查已停止或私有隔离且校验期间保持不变的目录。存储部分只归档 `state.sqlite`（v11）、`snapshots/@.sqlite` 和 `block_snapshots` 登记的其余 `snapshots/<name>.sqlite`。检查 SQLite 完整性、结构、会话与用量、消息页、时间线和页引用；拒绝未完成的快照、缺失或多余的快照目录项及符号链接，不初始化、不恢复。忽略根目录其他文件，包括 `setting.toml`。校验不脱敏：消息页（含已无引用的页）、日志、私有 Agent 数据及会话扩展可能含敏感信息。
- 快照与回档：`snapshot_block(&storage, name)`、`read_block_snapshots(&storage)`、`restore_block(&storage, id)` 作用于全部 Block 的指针库，见 [快照测试](tests/snapshots.rs)。
- Agent 数据：直接调用 [core 同步函数](src/lib.rs)，见 [约束、回滚与回档测试](tests/schema.rs)。键按原文精确匹配，去掉首尾空白后长度须大于零，限可打印字符，最多 128 个 UTF-8 字节。
  - `set_agent_data(&storage, entries)` 一次原子写入最多 64 个 `(String, serde_json::Value, bool)`，同名已有键同时替换值与可见性。`true` 表示 `workspace`，`false` 表示 `private`。单值按紧凑 JSON 编码计入引号与转义，最多 64 KiB。键校验失败、批内重复或超限时整批返回 `InvalidRequest`，保留原数据。
  - `get_agent_data(&storage, key, public_only)` 返回 `Option<serde_json::Value>`，键缺失时为 `None`，JSON `null` 为 `Some(Value::Null)`。`list_agent_data(&storage, public_only)` 按键升序返回 `Vec<String>`。两者传 `true` 时仅可见 `workspace`，传 `false` 时包含私有键。
  - `delete_agent_data(&storage, key)` 删除单键，键缺失时也返回成功。写删时同步状态、记录水位和用量保持原值；数据独立于 Block 快照和回档。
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
设置操作按点分路径更新 TOML，具体错误与结构校验入口见 [lib](src/lib.rs)。

管理库 schema 为 v11，新建时在唯一 `agent_session` 行生成 256-bit 随机缓存身份，
默认 extension 为 `None`。重开校验该行，缺行或损坏明确失败；v10 等旧版本直接报错，保留原库。
`extension` 是序列化的 source/value 信封，仅推理插件解释；存储逐字保存可空文本，
JSON 解析由推理插件负责，扩展独立于消息页和 Block。Agent 维护内存当前状态，持久写入确认后更新其内存值。
仅在扩展值变化时执行 UPDATE，identity 和记录水位保持原值。
Block 快照及恢复只影响 Block，Agent 会话状态保持原值。

写页时，`PageStore::save` 在事务前校验整批已物化消息；`save_values` 在同一事务中对每条 JSON 先反序列化并调用同一 `AgentMessage::validate_for_page`，再分列插入，任一条校验失败则整批回滚。Assistant 须含有效正文或工具调用，只有思考的中止片段校验失败。读取旧页、复用页引用和恢复索引时保留原页数据。`cargo test -p storage_core --test message_layout` 覆盖两条入口。
