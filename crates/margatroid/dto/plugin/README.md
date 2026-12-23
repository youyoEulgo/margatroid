# dto_plugin

`dto_plugin` 为应用安装WebSocket入口、Workspace文件读取和状态同步。它连接 [protocol](../../protocol/README.md) 中的消息类型与各领域的执行能力。

## 接入应用

`PRE_UPDATE` 依次注册 `WorkspaceRootRequest`、`ModelRoutesLoaded`、`AbortTurnControl` 的处理系统。普通 WebSocket 请求在连接处理函数里转换，`DtoPayload` 只在 Server 内部使用，不进入 ECS 队列。

完整后端通过 [compose::build_app](../../compose/README.md) 装配本插件。自定义装配和集成测试先准备运行调度、异步运行时、Axum服务、配置及客户端集合，在 `DtoPlugin::new()` 前安装 `MclPlugin`。DTO 安装时只从 World 取得 `mcl_core::MessageGateway`，不依赖业务插件实现。

领域写入使用同一批同步绑定。装配方可先创建绑定，再把各字段交给对应领域：

```rust
use client_core::Clients;
use dto_plugin::sync_bindings;

let clients = Clients::default();
let bindings = sync_bindings(clients.clone());
let agent_updates = bindings.agent;
let workspace_updates = bindings.workspace;
```

`DtoSyncBindings` 还提供Workspace绑定、任务观察绑定、工具观察工厂、模型和沙箱观察工厂。[装配代码](../../compose/src/handler.rs)展示了这些值的完整安装顺序。

## 入口与职责

`DtoPlugin` 安装 `/ws` 和 Workspace 文件路由。连接处理函数从共享 `Clients` 核验身份，用只读 `AddressIndex` 把地址解析为包含代际的实体，绑定后再异步调用网关。网络协议仍然使用地址，旧请求不会因为地址复用而重新定位到新 Agent。

消息、Block、配置、模型、运行时 wrapper 选择、回合、Driver 输入和工具导入走 `HostAction`；求值和显式工具调用走 `MessageAction`。后两者在 `spawn_blocking` 中调用 `MessageSequence::try_map_loaded` 逐批解码并按行校验编码，成功后才交付消息数组。入站和出站标准消息均不含 `sequence`，Block 读取也不例外。`agent.message.send` 一次提交整批 User，`agent.driver.send` 原样提交一个 JSON 值。配置全文读写直接转发 `ConfigRead`、`ConfigUpdate { content, revision }`，不按字段转换；`SetWrapper(alias)` 不触发配置写入。每次只派发一个动作。网关调用携带 `dto:<connection_id>:<请求id>` 用于审计；连接内的 ticket 防止在途请求重号。任务持有 `AxumWorkGuard`，断连后仍等待网关真实回复，不以取消信号代替任务完成。

`agent.block.create` 只指定块名。快照可选名称，列举快照只需 Agent 地址，回档只需地址及快照编号；三者针对全部 Block。`agent.block.read` 通过 `BlockRead` 返回网关提供的 `{messages, revision}`。`agent.block.edit` 将零基下标、读取版本和空数组（删除）或单条消息（替换）交给 `BlockEdit`，不在 DTO 中读后整块回写。成功返回 `true`，版本过期透传 `BlockConflict`。

列表、回合、任务、用量、审计、日志和 UI 查询使用生命周期探针绑定的视图和读取句柄，不借用 World。自定义装配须在安装 DTO 前配置 `ResourceRoots` 和模型文件；覆盖 World 中的资源不会替换已经捕获的句柄。工作区改名、资源扫描、记录分页及模型文件操作持有 `AxumWorkGuard`，连接断开不会提前结束已受理的工作。模型路由投影及中止操作仍需推进 World。

| 接口 | 用途 |
| --- | --- |
| `DtoPlugin::new` | 创建HTTP与WebSocket接入插件 |
| `sync_bindings` | 为同一Clients集合创建领域同步能力 |
| `agent_sync_context` | 创建Agent状态更新上下文 |
| `workspace_sync_binding` | 关联Workspace更新与登记快照 |
| `task_sync_binding` | 为ToolTasks集合安装同步观察 |
| `resource_sync_bindings` | 创建工具集合的观察工厂 |

任务观察通过 `TaskSyncInstaller` 交给新创建的任务集合。工具、模型和沙箱观察工厂在实际集合或配置来源出现时建立对应绑定。

Agent 操作和 Driver UI 查询成功时直接交付强类型响应。Block 读取复用网关的 JSON 值，求值和工具调用逐条写入单个输出缓冲区，只有全部成功才交付完整帧。UI 查询和同步不再为试算信封大小复制整个资源包。失败响应仍保留原协议错误；连接诊断只记录关联信息、错误码和固定说明，不打印原帧或错误详情。

## 状态、记录与来源

`agent.usage.req`查询活跃Agent的累计用量快照，`agent.usage.sync`在用量成功提交后发布，可合并中间版本。二者均使用累计推理次数作为revision，空统计为0。按地址、当前来源和版本接收，不能把快照累加。缓存命中率分母为`cache_reported_input_tokens`，零分母没有可用比例。刷新或翻页不改变用量；用量监控独立于审计批次编码，共用记录来源的关闭及完成等待。

工具状态投影保留alias、description、input_schema与script_path，并附带owner_task_id和binding。资源查询的driver与tool入口统一指向main.lua。

状态投递使用来源版本和当前快照，同一来源的连续更新可以合并。`DriverState` 更新 Agent 的 `driver_state`；`Notification` 与 `MemoryChanged` 经 `send_ordered` 分别发送一次性 `agent.driver.notify` 和 `agent.block.sync`，不改状态快照。仅操作审计与日志读取Agent存储的提交水位，按实际序号交付新增记录。`agent.mcl.req/res/sync` 暂沿原审计记录名称，不执行命令。Driver UI和模型配置有各自的文件监控。

客户端注册身份保存在共享Clients Resource的连接槽位，字段为connection_id、client_type与name。注册成功返回name和client_type，网络操作使用独立External来源 `client:<connection_id>:<name>` 及该连接的取消token；Workspace与Agent继续按自己的实体地址定位。

装配时直接取得 `RuntimeEventSender`。文件请求与模型刷新通过 `Reply` 等待目录或投影确认，等待期间响应 Axum 停止信号。异步操作直接调用 `AsyncRuntimeHandle::spawn`，业务结果通过原请求回复；拒绝提交时回复错误或撤销监控登记并记录诊断。监控持有工作凭证直至实际退出。

来源关闭会撤销投递能力，取消监控并等待在途读取完成。连接关闭从共享Clients集合移除注册身份并取消连接token。领域中已受理的任务继续沿各自的监督流程完成。

`cargo test -p dto_plugin --lib` 覆盖磁盘来源过滤、原子替换、设置来源生命周期、记录/UI监控取消后无需新帧即可收口、目录与模型事件注册，以及投影待回复时停止监控。`records`回归还覆盖内部压缩审计超过100000节点时，审计仍完整编码且不重复投递。

[WebSocket集成测试](../../compose/tests/dto_websocket.rs) 使用临时存储与独立 loopback 服务。`cargo test -p compose --test dto_websocket` 覆盖 Driver 批量输入与任意 JSON、状态清除、一次性通知不重放、跨 Block 快照回档、大消息求值与工具调用，以及大型审计查询和同步。服务端完整记录不套用客户端参数节点/深度预算；客户端入站限制仍由protocol执行。测试不连接生产服务或修改用户Agent数据。

## 查阅实现

- [插件安装与公开绑定](src/lib.rs)
- [请求受理](src/system.rs)、[网络处理](src/handler.rs)
- [状态探针](src/probes.rs)、[Workspace来源](src/workspaces.rs)
- [记录同步](src/records.rs)、[UI资源读取](src/ui.rs)
- [领域概览](../README.md)、[设计参考](../DESIGN.md)
- [请求、查询与同步测试](../../compose/tests/dto_websocket.rs)
