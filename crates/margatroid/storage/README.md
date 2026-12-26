# Storage

Storage 管理单个 Agent 的 JSON 键值数据、消息页、累计推理用量、运行日志、推理会话状态、消息 Block 和 TOML 设置。
首次接入可先阅读 [storage_core](core/README.md) 的同步调用示例；
使用 ECS 请求调度时，再阅读 [storage_plugin](plugin/README.md)。
结构、持有关系和函数行为见 [DESIGN](DESIGN.md)。

[PageStore](core/src/page_store.rs) 分开存放消息正文和 Block 索引。`with_pages` 持锁执行闭包，闭包通过传入的 `PageStore` 访问数据。

- `save` 追加消息页，返回 `MessageSequence<PageRef>`。
- `read`、`set`、`append`、`edit` 处理页引用。`materialize` 按引用读取正文。
- 页池和索引分别提交。删除最后一个引用后，页池仍保留原文。完整备份包含索引和页池。

## 先认识数据与句柄

| 概念 | 用途 | 入口 |
| --- | --- | --- |
| AgentStorage | Agent Entity 上的共享存储句柄 | [组件](core/src/components.rs) |
| Agent 数据 | 按键保存 JSON 值及 `private` 或 `workspace` 可见性 | [同步读写](core/README.md#按任务查接口) |
| 推理会话 | 固定缓存身份及 opaque provider 会话扩展 | [会话读写](core/src/lib.rs) |
| Agent 日志 | 使用独立 sequence 的诊断记录 | [日志](core/src/logs.rs) |
| 消息 Block | 每个 Block 保存一条有序消息序列，支持选择、替换和快照 | [Block](core/src/blocks.rs) |
| 设置 | 逐次读取和原子替换 TOML 文件 | [配置操作](core/src/lib.rs) |
| 提交水位 | 观察日志的已提交高水位 | [分页与水位](core/src/pages.rs) |

持久 Agent 使用以下布局；路径由创建 Agent 的调用方准备并传入：

```text
<Agent目录>/
  state.sqlite
  setting.toml
  snapshots/
    @.sqlite
    <快照名>.sqlite
```

管理库 `state.sqlite` 为 schema v11，包含 `agent_data`、 `page_pool`、`pages`、快照映射及意图、日志、累计用量和会话状态。v10 等旧版本或结构有差异时直接报错，保留原库。每个 Agent 独占目录。`@.sqlite` 是全部 Block 共用的指针工作库；每份快照保存一份完整的指针库，引用同一页池。

`agent_data` 只保存在所属 Agent 的管理库，独立于 Block 快照，回档时保持原值。读取其他 Agent 对工作区开放的数据时，调用方须传 `public_only=true`；查询和键列表仅返回 `workspace` 数据。写入只更新管理库，同步状态和记录水位保持原值，写入结果仅通过返回值交付。

## 一次存储调用的路径

1. 创建方在 blocking worker 调用 `open_storage`，获得已连接的 `AgentStorage`。
2. Agent 装配流程把该句柄挂到 Entity；业务方选择同步 core 函数或 `StorageRequest`。
3. core 取得共享管理连接锁，执行对应数据库、Block 或设置操作并返回结果。
4. 日志确认提交后更新 watch 水位，监控方按真实 sequence 分页追齐记录。
5. Agent 生命周期等待任务、记录写入和文件 worker 退出，再显式调用 `close_storage`。

`StorageRequest` 由 [plugin](plugin/README.md) 调用 `AsyncRuntimeHandle::spawn` 提交。运行时提交失败时，原 oneshot 收到 `WorkerFailed`。提交成功表示任务已受理。后台任务等 blocking worker 退出后立即回复原 oneshot。

推理用量和结果页通过 `save_with_usage` 一次提交；只有用量时调用 `record_usage`，每次推理只选一个入口计量。管理库按推理更新一行累计值。`token_usage` 读取当前汇总，`subscribe_usage` 订阅确认提交后的完整汇总。回档时用量保持原值。

同一开放管理库的重复打开与句柄克隆共享连接、页池、当前指针库和受理锁。设置使用额外的文件锁协调读改写。关闭使全部共享句柄退休，等待持锁操作结束并关闭 PageStore 及管理连接；成功后重开建立独立共享状态。

## 选择合适的接口

读取设置值用 `ReadConfig`。编辑整个文件时，用 `ReadConfigText` 取得 `ConfigText { content, revision }`，再把新原文和读取时的版本一起交给 `UpdateConfig`。版本是原文 UTF-8 字节的 SHA-256（64 位小写十六进制），仅修改注释或换行也会改变版本。提交成功保留原文格式并返回 `Unit`；再次编辑前应重新读取版本。

整份更新超过 1 MiB 或 TOML 解析失败返回 `ConfigInvalid`；版本冲突返回 `ConfigConflict`，调用方重读并核对修改后再提交。错误信息省略文件片段。版本检查和原子替换共用进程内设置锁，外部编辑器仍可并发写入。Driver 字段由 Driver 解释。

按键修改用 `SetConfig`、`DeleteConfig`，通过 `toml_edit` 局部编辑，保留其余项的注释、顺序和格式。有效路径的键或父表缺失时，删除返回成功，文件保持原样；中间值须为表，路径格式或中间值类型错误时报错。见[设置测试](core/tests/storage.rs)。

`read_agent_log_page` 使用排他 before/after 边界和正数 limit，结果按 sequence 升序返回。

页池只接受 system、user、assistant、tool_call，消息携带 sequence 时报错。可选 `tag`、`extension` 是对象，作为元数据各在 payload 保存一次。assistant 的可选 `stop_reason` 限定为 completed、tool_calls、length、content_filter。见[消息布局测试](core/tests/message_layout.rs)。

`save` 借用元数据编码，读取直接从 SQLite 文本解析 payload；`materialize` 将 `tag` 和 `extension` 对象移入消息，保留扩展内部字段原值。单次读取按每条消息的紧凑 JSON 字节数累计，重复引用也计费，恰好 64 MiB 可读。计数器按字节流累计大小。重复页在 `materialize` 中共享 `Arc`；返回独立 JSON 值的读取只为重复位置复制正文。
`MessageSelector` 用 `block` 定位 Block，`selection` 选择整条序列、单个位置或范围。

单条编辑先用 `read_block_versioned` 取得有序消息和 `revision`，再调用 `edit_block_message(storage, name, &revision, index, replacement)`。`revision` 是完整消息数组紧凑 JSON 的 SHA-256 小写十六进制摘要，内容和顺序恢复后版本也恢复。持锁核对全块，任一位置变化引起版本冲突时返回 `BlockConflict`，应重读并重新确认目标。`index` 从 0 开始，越界返回 `InvalidRange`。

编辑核对只保留全块指针和当前页正文，重复位置重新读页。数组括号和逗号参与摘要，正文预算只统计各条消息。与整数组序列化的字节对照和预算边界见[页池测试](core/src/page_store.rs)。

`None` 删除指针，`Some` 保存新页后替换指针。取首条用 `take_block_message`，整段追加并清空源用 `move_block_messages`；移动在同一指针库事务中完成。见[编辑与回滚测试](core/tests/selectors.rs)。

`snapshot_block(&storage, name)` 复制全部 Block 的指针库；`name` 仅指定快照名，可省略。`read_block_snapshots(&storage)` 列出工作库与快照映射。`restore_block(&storage, id)` 将当前工作库改名归档，再复制目标快照恢复工作路径。快照 ID 表达分配顺序，`upstream_id` 表达分支关系。[快照实现](core/src/blocks/snapshots.rs) 通过管理库中的持久意图处理发布中断。

`read_session_state` 返回 `AgentSessionState { identity, extension }`；`write_session_extension`
只持久更新可空扩展。identity 在新管理库创建时生成，重开保持固定；extension 是由推理插件
独占解释的序列化 source/value 信封，存储仅原样保存。Agent 维护当前内存值。
该状态独立于消息扩展和 Block；快照及回档时保持原值，写入时记录水位保持原值。
版本过旧、会话行缺失或损坏时直接报错，保留原库。

设置路径、schema 和消息形状按 core 契约校验，调用方通过 `StorageError.kind` 选择处理方式。

四类消息的可选顶层字段 `created_at_ms` 表示**当前只读消息页的写入时间**（Unix 毫秒）。宿主为新页统一赋值，同批可用相同时间。编辑写入新页，以新时间覆盖传入值。移动或复用引用、快照及恢复时保留原时间。

时间仅取自页的时间列，独立于 `tag`。旧页该列为 NULL 时省略此字段。向推理厂商发送请求时也省略此字段。
