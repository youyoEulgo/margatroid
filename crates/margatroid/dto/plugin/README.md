# dto_plugin

`dto_plugin` 为应用安装WebSocket入口、Workspace文件读取和状态同步。它连接 [protocol](../../protocol/README.md) 中的消息类型与各领域的执行能力。

Agent 迁移走 `POST /agent-package/{export,inspect,import}`。请求带 `X-Margatroid-Package: 1`，接受与工作区文件相同的来源限制。归档使用标准 GNU tar 和单帧 zstd。压缩文件上限 1 GiB，解压内容合计 4 GiB，单库 2 GiB，清单最多 8192 项。传输先用临时文件承接数据，预检和导入分别校验。预检先解析系统临时目录的真实路径（例如 macOS 的 `/private/var`），再创建隔离目录，SQLite 以 `NOFOLLOW` 只读校验包内数据库。仅导出已停止的普通节点。归档只含 `manifest.json`（格式、版本、Driver 定位符）、`checksums.json`、完整的 `state.sqlite` 和 `snapshots/*.sqlite`。支持含 v11 管理库的包，导入后须显式升级到 v12 才能启动。单独夹带 `setting.toml` 的归档不符合包格式，仍会被拒绝。历史和数据库并未脱敏。

导入使用本机具名 Driver 和新的工作区登记。**仅导入可信的 `.mga` 包。** v12 的 `state.sqlite` 携带配置补丁，可能包含凭据。内置 Assistant 在启动时自动执行 `initialization.custom`，其中的工具可能启动外部程序。每次启动时将补丁合并到本机 Driver 的 `config_path` 默认配置上，不生成或监听 Agent 目录中的 `setting.toml`。预检验证包、存储与 Driver 入口，实际工具、包装器、模型和启动项由 Driver 在启动时加载。

## 接入应用

`PRE_UPDATE` 依次注册 `WorkspaceRootRequest`、`ModelRoutesLoaded`、`AbortTurnControl` 的处理系统。连接处理函数转换普通 WebSocket 请求，`DtoPayload` 仅在 Server 内使用，ECS 队列接收领域事件。

完整后端通过 [compose::build_app](../../compose/README.md) 装配本插件。自定义装配和集成测试先准备运行调度、异步运行时、Axum 服务、配置及客户端集合，再依次安装 `ExecutionPlugin` 和 `DtoPlugin::new()`。DTO 安装时通过 World 取得 `execution_core::ExecutionGateway`，只依赖该网关接口。

领域写入使用同一批同步绑定。装配方可先创建绑定，再把各字段交给对应领域：

```rust
use client_core::Clients;
use dto_plugin::sync_bindings;

let clients = Clients::default();
let bindings = sync_bindings(clients.clone());
let agent_updates = bindings.agent;
let workspace_updates = bindings.workspace;
```

`DtoSyncBindings` 还提供Workspace绑定、任务观察绑定、工具观察工厂、模型和包装器观察工厂。[装配代码](../../compose/src/handler.rs)展示了这些值的完整安装顺序。

## 入口与职责

`DtoPlugin` 安装 `/ws` 和 Workspace 文件路由。连接处理函数从共享 `Clients` 核验身份，用只读 `AddressIndex` 把网络地址解析为包含代际的实体，绑定后异步调用网关。地址复用后，旧请求仍绑定原实体。

每个请求只派发一个动作。消息、Block、配置、模型、运行时 wrapper 选择、回合、Driver 输入和工具导入走 `HostAction`。`agent.message.send` 整批提交 User，`agent.driver.send` 原样提交一个 JSON 值。配置全文读写原样转发 `ConfigRead`、`ConfigUpdate { content, revision }`。`SetWrapper(alias)` 只更新运行时选择。

求值和显式工具调用走 `MessageAction`。两者在 `spawn_blocking` 中调用 `MessageSequence::try_map_loaded` 逐批解码，逐行校验编码，全部成功后交付消息数组。入站和出站标准消息均省略 `sequence`，包括 Block 读取结果。

网关通过 `dto:<connection_id>:<请求id>` 关联请求。连接内的 ticket 保证在途请求 ID 唯一。任务持有 `AxumWorkGuard`，断连或收到取消信号后仍等待网关回复。

`agent.block.create` 只指定块名。快照名称可选，列举快照只需 Agent 地址，回档只需地址和快照编号。三者都针对全部 Block。

`agent.block.read` 通过 `BlockRead` 返回网关提供的 `{messages, revision}`。`agent.block.edit` 将零基下标、读取版本和空数组（删除）或单条消息（替换）交给 `BlockEdit`，由网关按行编辑。成功返回 `true`，版本过期透传 `BlockConflict`。

列表、回合、任务、用量、日志和 UI 查询直接使用生命周期探针绑定的视图和读取句柄。自定义装配须在安装 DTO 前配置 `ResourceRoots` 和模型文件。覆盖 World 中的资源后，DTO 仍使用安装时捕获的句柄。

工作区改名、资源扫描、记录分页及模型文件操作持有 `AxumWorkGuard`，断连后继续完成已受理的工作。模型路由投影及中止操作需要推进 World。

| 接口 | 用途 |
| --- | --- |
| `DtoPlugin::new` | 创建HTTP与WebSocket接入插件 |
| `sync_bindings` | 为同一Clients集合创建领域同步能力 |
| `agent_sync_context` | 创建Agent状态更新上下文 |
| `workspace_sync_binding` | 关联Workspace更新与登记快照 |
| `task_sync_binding` | 为ToolTasks集合安装同步观察 |
| `resource_sync_bindings` | 创建工具集合的观察工厂 |

任务观察通过 `TaskSyncInstaller` 交给新创建的任务集合。工具、模型和包装器观察工厂在实际集合或配置来源出现时建立对应绑定。

Agent 操作和 Driver UI 查询成功时直接交付强类型响应。Block 读取复用网关的 JSON 值。求值和工具调用逐条写入单个输出缓冲区，全部成功后交付完整帧。UI 查询和同步直接使用原资源包。失败响应保留原协议错误；连接诊断只记录关联信息、错误码和固定说明。

## 状态、记录与来源

`agent.usage.req` 查询活跃 Agent 的累计用量快照。`agent.usage.sync` 在用量提交成功后发布，可合并中间版本。二者均以累计推理次数作为 revision，空统计为 0。按地址、当前来源和版本用新快照覆盖旧值。

缓存命中率以 `cache_reported_input_tokens` 为分母，只在分母大于 0 时计算。刷新或翻页时用量保持原值。用量监控独立于日志批次编码，与记录来源共用关闭及完成等待机制。

工具状态投影保留alias、description、input_schema与script_path，并附带owner_task_id和binding。资源查询的driver与tool入口统一指向main.lua。

状态按来源版本和当前快照投递，同一来源的连续更新可以合并。`SyncPayload` 更新 Agent 的 `sync_payload`。`Notification` 与 `MemoryChanged` 独立于状态快照，经 `send_ordered` 分别发送一次性 `agent.driver.notify` 和 `agent.block.sync`。

仅日志读取 Agent 存储的提交水位，按实际序号交付新增记录。Driver UI 和模型配置各自监控文件。

客户端注册身份保存在共享Clients Resource的连接槽位，字段为connection_id、client_type与name。注册成功返回name和client_type，网络操作使用独立External来源 `client:<connection_id>:<name>` 及该连接的取消token；Workspace与Agent继续按自己的实体地址定位。

装配时取得 `RuntimeEventSender`。文件请求与模型刷新通过 `Reply` 等待目录或投影确认，等待期间响应 Axum 停止信号。异步操作调用 `AsyncRuntimeHandle::spawn`，通过原请求回复业务结果。提交失败时回复错误或撤销监控登记并记录诊断。监控持有工作凭证直至退出。

来源关闭会撤销投递能力，取消监控并等待在途读取完成。连接关闭从共享Clients集合移除注册身份并取消连接token。领域中已受理的任务继续沿各自的监督流程完成。

`cargo test -p dto_plugin --lib` 覆盖记录监控重复安装、记录/UI 监控取消后独立于 World 帧完成清理、目录与模型事件注册，以及投影待回复时停止监控。

[WebSocket集成测试](../../compose/tests/dto_websocket.rs) 只使用临时存储与独立 loopback 服务。`cargo test -p compose --test dto_websocket` 覆盖 Driver 批量输入与任意 JSON、状态清除、通知只交付一次、跨 Block 快照回档、大消息求值与工具调用、日志查询和增量同步。protocol 只对客户端入站参数执行节点和深度预算校验，服务端交付完整记录。

## 查阅实现

- [插件安装与公开绑定](src/lib.rs)
- [请求受理](src/system.rs)、[网络处理](src/handler.rs)
- [状态探针](src/probes.rs)、[Workspace来源](src/workspaces.rs)
- [记录同步](src/records.rs)、[UI资源读取](src/ui.rs)
- [领域概览](../README.md)、[设计参考](../DESIGN.md)
- [请求、查询与同步测试](../../compose/tests/dto_websocket.rs)
