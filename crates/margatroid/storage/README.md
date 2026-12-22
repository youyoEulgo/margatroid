# Storage

Storage 管理单个 Agent 的消息历史、MCL 审计、运行日志、推理会话状态、消息 Block 和 TOML 设置。
首次接入可先阅读 [storage_core](core/README.md) 的同步调用示例；
使用 ECS 请求调度时，再阅读 [storage_plugin](plugin/README.md)。
结构、持有关系和函数行为见 [DESIGN](DESIGN.md)。

## 先认识数据与句柄

| 概念 | 用途 | 入口 |
| --- | --- | --- |
| AgentStorage | Agent Entity 上的共享存储句柄 | [组件](core/src/components.rs) |
| 历史 | 消息与 MCL 记录共用真实递增 sequence | [历史操作](core/src/lib.rs) |
| 推理会话 | 固定缓存身份及 opaque provider 会话扩展 | [会话读写](core/src/lib.rs) |
| Agent 日志 | 使用独立 sequence 的诊断记录 | [日志](core/src/logs.rs) |
| 消息 Block | 每个 Block 保存一条有序消息序列，支持选择、替换和快照 | [Block](core/src/blocks.rs) |
| 设置 | 逐次读取和原子替换 TOML 文件 | [配置操作](core/src/lib.rs) |
| 提交水位 | 观察消息、MCL、日志的已提交高水位 | [分页与水位](core/src/pages.rs) |

持久 Agent 使用以下布局；路径由创建 Agent 的调用方准备并传入：

```text
<Agent目录>/
  state.sqlite
  setting.toml
  state.sqlite.blocks/<Block名>/
    timeline.sqlite
    snapshot_<id>.sqlite
```

管理库保存历史、日志、推理会话状态和持久 Block 的文件及上游关系。每个 Block 文件只有一张 `messages` 表，按 `position` 排列消息。
TEMP Block 以运行 instance 与 Block 名为键，每个 Block 在内存中保存一个消息向量，快照深复制该向量。
`DropTemporaryBlocks` 负责释放指定 instance 的 TEMP 集合。

## 一次存储调用的路径

1. 创建方在 blocking worker 调用 `open_storage`，获得已连接的 `AgentStorage`。
2. Agent 装配流程把该句柄挂到 Entity；业务方选择同步 core 函数或 `StorageRequest`。
3. core 取得共享管理连接锁，执行对应数据库、Block 或设置操作并返回结果。
4. 历史或日志确认提交后更新 watch 水位，监控方按真实 sequence 分页追齐记录。
5. Agent 生命周期等待任务、记录写入和文件 worker 收口，再显式调用 `close_storage`。

`StorageRequest` 由 [plugin](plugin/README.md) 调用 `AsyncRuntimeHandle::spawn` 提交。运行时拒绝提交时，原 oneshot 收到 `WorkerFailed`。提交成功不代表写入已完成；后台任务等待 blocking worker 真实退出后直接回复原 oneshot，无需额外一帧。

Agent 的 token 用量在打开管理库时从全部持久 assistant 历史重建，不增加表或列。
两种历史追加入口都在同一连接锁内增量累计，提交成功且用量变化后才更新独立的 watch。
`token_usage` 读取当前汇总，`subscribe_usage` 订阅完整汇总；Block 回档不影响用量。

同一开放管理库的重复打开与句柄克隆共享连接、TEMP 集合和受理锁。
持久 Block 连接在该锁内按操作打开并释放；设置使用额外的文件锁协调读改写。
关闭使全部共享句柄退休；成功后再次打开文件会建立独立共享状态。

## 选择合适的接口

读取设置值用 `ReadConfig`。编辑整个文件时，用 `ReadConfigText` 取得 `ConfigText { content, revision }`，再把新原文和读取时的版本一起交给 `UpdateConfig`。版本是原文 UTF-8 字节的 SHA-256（64 位小写十六进制），仅修改注释或换行也会改变版本。提交成功返回 `Unit`，不重新排版；再次编辑前应重新读取版本。

整份更新超过 1 MiB 或 TOML 非法返回 `ConfigInvalid`；版本不符返回 `ConfigConflict`，调用方应重读并核对修改，不要直接覆盖。错误不附带文件片段。版本检查和原子替换共用进程内设置锁，不阻止外部编辑器并发写入。存储不解释任何 Driver 字段。

按键修改用 `SetConfig`、`DeleteConfig`，通过 `toml_edit` 保留未修改项的注释、顺序和格式，不再把整张表重新序列化。有效路径的键或父表已不存在时，删除仍成功且不重写文件；路径非法或穿过非表值仍报错。见[设置测试](core/tests/storage.rs)。

历史追加使用 `append_message_history`，返回带真实 sequence 的内部消息。
支持system、user、assistant、tool_call、error、inject和tag七种消息。每种消息的tag为可选JSON对象；纯tag消息要求提供该对象，字段语义由Driver解释。inject.messages仅包含system、user、assistant和tool_call，并沿用各自的tag字段。标签作为元数据保存在payload中，历史、Block和快照读取时原样恢复。assistant的可选stop_reason限定为completed、tool_calls、length、content_filter，Driver过程状态由tag表达。消息映射与边界见 [消息存储实现](core/src/messages.rs) 和 [消息布局测试](core/tests/message_layout.rs)。
`MessageSelector` 用 `block` 和 `instance` 定位 Block，`selection` 直接选择整条序列、单个位置或范围。历史关联使用消息自身的 sequence，不使用 Block 位置。

单条编辑先用 `read_block_versioned` 取得有序消息和 `revision`，再调用 `edit_block_message(storage, name, instance, &revision, index, replacement)`。`revision` 是完整消息数组（含已有 sequence）紧凑 JSON 的 SHA-256 小写十六进制摘要，内容和顺序恢复后版本也恢复。持锁核对全块，任何位置变化导致版本不符时返回 `BlockConflict`，应重读并重新确认目标。`index` 从 0 开始，越界返回 `InvalidRange`。

`None` 删除，`Some` 整条替换，不继承旧 sequence；替换消息及 inject 子消息不得携带 sequence，即使是 null。TEMP 只改内存，持久 Block 在同一写事务内校验并更新或删除目标行，删除后只平移后续位置。其他消息、历史和快照不变。见[单条编辑与回滚测试](core/tests/selectors.rs)。

取首条用 `take_block_message`，整段追加并清空源用 `move_block_messages`，不要用多次读写拼接。这两个入口与普通编辑、快照及回档共用受理锁。持久 Block 之间的移动用 SQLite `ATTACH` 事务；涉及 TEMP 时只在内存中管理 TEMP 端，目标写入失败不消费源。不同存储介质或多个文件间不保证崩溃原子性。
消息与 MCL 共用时间线，Agent 日志水位按其独立序列解释。
分页使用排他 before/after 边界和正数 limit，结果按 sequence 升序返回。

对持久 Block，`snapshot_block` 完整复制工作 timeline，不切换工作文件；`restore_block` 先将当前 timeline 改名归档，再把目标快照复制回原工作路径。
快照上游表达分支关系，快照 ID 表达分配顺序；恢复范围为所选 Block。
恢复意图与发布记录负责跨文件操作的中断恢复，详见 [快照实现](core/src/blocks.rs)。

`read_session_state` 返回 `AgentSessionState { identity, extension }`；`write_session_extension`
只持久更新可空扩展。identity 在新管理库创建时生成，重开保持固定；extension 是由推理插件
独占解释的序列化 source/value 信封，存储仅原样保存。Agent 维护当前内存值。
该状态独立于消息扩展、历史和 Block；快照及回档不改变它，写入不推进记录水位。
旧版本或会话行缺失、损坏明确失败，不自动迁移或重建。

设置路径、schema 和消息形状按 core 契约校验，调用方通过 `StorageError.kind` 选择处理方式。
管理库要求 schema v7，持久 Block 的工作库和快照要求 schema v3。旧版本或结构不匹配返回 `SchemaMismatch`，不自动迁移。
完整接入与边界案例可从 [core 测试](core/tests/storage.rs)、
[快照测试](core/tests/snapshots.rs) 和 [插件请求测试](plugin/tests/plugin.rs) 进入。

每类AgentMessage支持可选的extension JSON对象，字段内容在存储边界保持不透明，与Driver标签tag独立。extension复用payload保存一份，历史、Block、重开和快照恢复均原样保留；纯tag及inject容器也可携带自己的extension，内部基础消息分别保留各自extension。该能力只提供保存与传递，实际厂商解释由推理插件承担，Agent 维护会话当前值并通过独立的会话状态接口持久化。
