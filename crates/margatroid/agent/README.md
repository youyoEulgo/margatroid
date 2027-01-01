# Agent

Agent 是 Workspace 中承载 Execution、工具任务、推理和持久会话的运行实体。
Lua 任务通过创建请求得到 `AgentHandle`，等待 ready 后开展交互；
创建任务通过 child 绑定监督 Agent 的关闭。

## 核心概念

- `Agent` 保存所属 Workspace、实际父实体与任务、实例标识、稳定会话身份、按原值传递的会话扩展、项目目录、状态和 turn。
- `AgentState` 包含 `Starting`、`Running`、`Closing`；创建完成处于 Starting，ready 后进入 Running。
- turn 是 Running 状态中的回合标识，开始返回当前或新建标识，结束和中止清除关联。
- `AgentHandle` 提供实体标识、ready 等待与异步关闭能力。
- `AgentUpdateContext` 将实体变化、公共工具/模型/包装器信息和来源生命周期交给装配层观察。
- `agent.sync_payload()` 读取当前实例的自定义 JSON，`agent:info` 返回 `sync_payload`，默认值为 `null`。该同步载荷仅驻内存，重启后清空。通知仅实时投递给当前公共探针。

定位创建任务时，用 `agent.task_owner()` 取得 `(parent, task_id)`，从 `parent` 的 `ToolTasks` 调用 `get(task_id)`。发送输入前须确认 `agent.creator_execution_id() == Some(handle.execution_id())`，以区分同名任务的各次执行。

更新状态时还须在同一次 World 操作内验证来源确为该父实体上的同一次任务执行。地址、任务名或 Agent 实例 ID 只用于定位。创建时只从实际绑定子 Agent 的 handle 取得执行 ID。

## 一次创建与关闭

调用方先准备运行中的 Workspace、父实体上的实际工具任务与已打开的 Agent 存储，
再提交 `StartAgent<AgentStorage>`。请求携带父地址下的 Agent 地址、
绝对项目目录和 UI 目录，以及接收结果的 oneshot。

`start_agent_system` 在调度帧中校验这些条件并创建实体，由 Agent 持有操作队列，实体挂载工具集合、
工具任务、推理状态和存储，再把 handle 绑定到创建任务。

发布实体前从已打开存储恢复稳定会话身份和扩展；运行实例身份每次重新生成。扩展更新经统一 World 入口先提交存储，成功后才改变内存并发布，失败保持原值。
调用方获得 handle 后，通过 ready 流程进入 Running，随后使用 Execution 开始回合。

创建实体时通过 `WorldAddressExt::register_address` 同步注册地址，挂载返回的 `Address`。实体销毁时组件自动注销地址。

关闭可以从 `AgentHandle::close()` 发起，也可提交绑定完整代际 `Entity` 的 `StopAgent`。地址复用后，旧请求仍只针对原代际。
前者关闭该 Agent；后者找到其创建任务并等待任务 finish，同时等待所有绑定的 Agent 关闭。

关闭过程等待子任务、推理、来源观察、Execution 和存储清理。最终移除时先取出 `TaskChildBinding`，实体销毁及移除通知成功后才确认关闭，凭证析构时自动解除父任务的登记。

直接 `despawn` 会跳过清理确认，后续关闭返回 `CleanupFailed`。主动关闭使用 `AgentHandle::close()`。
完整创建夹具与两种关闭路径见 [生命周期测试](plugin/tests/lifecycle.rs)。

## 开发入口

| 位置 | 适用工作 |
| --- | --- |
| [agent_core](core/README.md) | 操作状态与 turn，接入 ready、handle 和更新观察 |
| [agent_plugin](plugin/README.md) | 安装生命周期系统，提交创建与关闭请求 |
| [Storage](../storage/README.md) | 准备 AgentStorage 与持久配置 |
| [LuaRuntime](../lua_runtime/README.md) | 从实际 Lua 任务创建和操作 Agent |
| [设计](DESIGN.md) | 查阅领域结构与调用关系 |

先运行 `cargo test -p agent_core -p agent_plugin`，
再阅读 [装配集成测试](../compose/tests/agent_creation_paths.rs) 中的真实创建路径。
