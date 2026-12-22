# mcl_plugin

`mcl_plugin` 执行 [mcl_core](../core/README.md) 的命令事件，将消息操作与领域效果连接到 Agent、Storage、Inference、Tool 和资源 core。它负责来源核对、目标 FIFO、类型转换、异步等待、审计与一次直接回复。

## 核心对象

`MessageGateway` 将宿主的 `Evaluate`、`Execute` 请求交给已有的命令 System。求值串行，推理和工具执行并发受理，仍等待领域回复再释放凭证。来源在入队和出队时各校验一次。`eval` 和每个实际执行的行为步骤各写一条摘要，记录操作名、来源、结果数量和失败类别，不重复存储完整输入。审计无法确认时返回 `CommitUnknown`，不要自动重试已发生的副作用。

`evaluate_storage` 将已授权的 `AgentStorage` 和实例身份绑定到求值器，按单序列 Block 名称读取。读取结果必须符合标准消息结构；旧命令的控制记录不会自动变成推理输入。

独立求值入口 `evaluate` 接受表达式、资源根、读取预算、取消令牌及已授权的同步 Block 读取函数。它在阻塞工作线程内按完整地址读取 `messages/<scope>/<name>/<tag>/message.toml`，每个来源只读取一次，不回退到 `prompt.toml`。去重输入限制为 65536 条且按 JSON 编码合计不超过 64 MiB。每次求值独立读取，已交付的 `Message` 不受后续文件修改影响。此入口不代替调用方的身份验证和操作监督。

`mcl_command_system` 只处理本帧 `MclCommand` 和 `QueueUnlocked` 指向的目标，同一目标去重。只有队列非空且被执行锁阻挡时，完成端才发出带完整实体标识的唤醒事件。没有后续命令时，解锁不额外推进一帧。

历史追加和 Block 快照、恢复在实际出队并验证来源后取得目标 `AgentStorage`，无需额外事件索取句柄。执行前检查命令、队列与来源的取消信号，存储操作仍在阻塞工作线程完成；审计仍通过 `StorageRequest` 提交。

`mcl_effect_system` 在同一 schedule 按具体私有事件类型注册 `.on`。异步任务通过事件传递命令身份、取消令牌、操作参数及 `async_runtime_plugin::Reply`。System 在 World 内复检身份和受理状态，直接回复结果；推理、工具和回合收尾的实际等待均在 World 外进行。

| 对象 | 职责 |
| --- | --- |
| `MclPlugin` | 安装命令 System，配置 schedule 与导入资源根目录 |
| `MclImportConfig` | prompt、tool、sandbox 三个资源根路径 |
| `PendingCommands` | 已受理的命令内容、解析结果及 Agent 操作凭证 |
| `CommandContext` | 一次命令持有的请求、操作、取消与领域调用材料 |
| 完成 guard | 直接回复、活动移除、drain 更新及执行锁释放 |
| `AgentQueue::drain` | 等待实际执行、审计及回复收口 |

公开安装 API 为 `MclPlugin::new()`、`with_schedule(...)` 和 `with_import_config(...)`；其余执行细节通过 core 命令及结果交接。

## 装配一次执行环境

下例使用公开安装方法配置运行与导入根目录。完整领域运行还需按命令类型装配 Storage、Inference、Tool 与相应资源处理者。

```rust
use app_runtime_plugin::RuntimePlugin;
use async_runtime_plugin::AsyncRuntimePlugin;
use core_plugin::App;
use mcl_plugin::{MclImportConfig, MclPlugin};

let mut app = App::new();
app.add_plugin(RuntimePlugin::default())
    .add_plugin(AsyncRuntimePlugin)
    .add_plugin(MclPlugin::new().with_import_config(MclImportConfig {
        prompt_root: "resources/prompts".into(),
        tool_root: "resources/tools".into(),
        sandbox_root: "resources/sandboxes".into(),
    }));
```

默认 schedule 为 `UPDATE`，支持 `UPDATE` 与 `POST_UPDATE`；两者均在 `PRE_UPDATE` 中止控制之后。安装时检查 Runtime、AsyncRuntime、目标 schedule 与单次安装条件。三个默认资源根路径与示例一致。

## 完整调用路径

[集成测试](../../compose/tests/mcl_commands.rs) 的 `Fixture` 展示了运行设施、Storage、目标 Agent、来源 Address、消息资源和回复驱动，可作为完整 Rust 接入样例。

1. 准备真实来源 Entity、来源绝对节点地址与目标 Agent，构造 `MclInstruction`，分配 id、取消令牌及 oneshot。
2. 发送 `MclCommand`；处理者校验来源 Address、可选宿主实例和目标 Starting/Running 状态，随后解析指令并加入目标队列。
3. 对 `CREATE TEMP BLOCK context` 执行创建，再以 `INJECT ? TO context` 绑定用户消息数组，最后提交 `GET context`。
4. Storage 回复后，执行方完成审计并通过原 oneshot 返回 `MclValue::Array(MessageArray::Message(...))`。
5. 应用关闭时由 Agent 关闭队列，在 World 外等待 `queue.drain().await`。

文本与 JSON 参数的写法见 [领域示例](../README.md)，完整语法见 [上级 base.lua](../../../../../base.lua)。

## 领域交接

| 命令 | 交接内容与回复 |
| --- | --- |
| IMPORT | 校验 alias 和资源定位符，向对应资源 core 登记路径及元数据 |
| Block / CONFIG | Storage 执行文件、事务、设置与快照操作后回复 |
| inference | 转换消息，读取 Agent 参数，发送 `InferenceRequest` 并等待 oneshot |
| tool_call | 投影结构化调用，整批发送独立回复请求，按输入顺序收齐工具消息 |
| history_append | 显式存储完整内部消息，返回真实历史 sequence |
| ready / start_turn / finish_turn | 调用 Agent core 生命周期方法，finish_turn 等待本轮推理收口 |
| wake / sandbox_use | 操作 Agent wake_slot 或通过沙箱 core 选择已导入 alias |

Tools 中保存导入时的 alias、description、input_schema 与 path；推理使用当前完整定义，工具执行读取登记路径并按登记 schema 校验。Prompt alias 在消息读取时按路径加载。

省略 turn 为自由调用；显式 turn 交由领域实际受理入口校验。inference 的第三个参数为 tag，带 tag 时第二参数支持 `null`；tag接受Driver自定义对象或null，随本次流和最终assistant/error消息传递。推理输入展开inject容器、跳过纯tag/error并剥离基础消息的标签。

## 回复与并发

解析、权限和执行错误转换为 `MclValue::Error`，消息携带原命令 request_id；推理领域错误转换为 `MclValue::Inference` 中的 error 消息及 `stop_reason=error`。工具批次逐项保留调用 ID，失败对应 failed 工具消息。

CONFIG、Block、IMPORT 与普通状态操作持队列锁至实际执行和审计完成；推理、工具及 finish_turn 等待期间继续分派后续命令。完成 guard 负责一次回复、活动记录移除及实际解锁唤醒。关闭收口覆盖排队操作、领域任务、文件 worker 和回执。

`AsyncRuntimeHandle::spawn` 拒绝提交时，未启动的 Future 被释放，完成 guard 直接回复错误并向 drain 记录 `CleanupFailed`。队列继续处理剩余命令，不重试已拒绝的命令。

## 源码与测试导航

- [公开安装与 schedule 检查](src/lib.rs)、[命令 System](src/system.rs)。
- [受理、解析、领域执行与回复](src/handler.rs)、[执行上下文及完成 guard](src/types.rs)。
- [core 语法测试](../core/tests/syntax.rs)：参数、选择器、快照与 turn/tag。
- [集成测试](../../compose/tests/mcl_commands.rs)：导入、配置顺序、消息历史、快照、工具批次、自由调用与 drain。
