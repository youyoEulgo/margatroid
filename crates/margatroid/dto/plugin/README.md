# dto_plugin

`dto_plugin` 为应用安装WebSocket入口、Workspace文件读取和状态同步。它连接 [protocol](../../protocol/README.md) 中的消息类型与各领域的执行能力。

## 接入应用

`AbortTurnControl` 在 `PRE_UPDATE` 触发中止控制，`DtoRequest` 在 `UPDATE` 触发路由。`ClosureSystem` 自行声明 `ClosureEvent`，装配时直接注册该系统。

完整后端通过 [compose::build_app](../../compose/README.md) 装配本插件。自定义装配时，先准备运行调度、异步运行时、World闭包、Axum服务、配置及客户端集合，通过 `add_system(RuntimePlugin::PRE_UPDATE, ClosureSystem)` 注册唯一闭包System，再安装领域插件和 `DtoPlugin::new()`。闭包API仅使用 `closure_plugin::{ClosureEvent, ClosureSystem}`；保留中止控制和业务路由System的既有顺序。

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

`DtoPlugin` 安装 `/ws` 和Workspace文件路由，将普通请求接入UPDATE调度，将回合中止控制接入PRE_UPDATE调度。WebSocket处理函数负责连接读写，路由System负责请求受理，异步执行等待领域的原回复。

| 接口 | 用途 |
| --- | --- |
| `DtoPlugin::new` | 创建HTTP与WebSocket接入插件 |
| `sync_bindings` | 为同一Clients集合创建领域同步能力 |
| `agent_sync_context` | 创建Agent状态更新上下文 |
| `workspace_sync_binding` | 关联Workspace更新与登记快照 |
| `task_sync_binding` | 为ToolTasks集合安装同步观察 |
| `resource_sync_bindings` | 创建工具集合的观察工厂 |

任务观察通过 `TaskSyncInstaller` 交给新创建的任务集合。工具、模型和沙箱观察工厂在实际集合或配置来源出现时建立对应绑定。

## 状态、记录与来源

`agent.usage.req`查询活跃Agent完整持久历史的用量快照，`agent.usage.sync`在有用量的消息成功提交后发布，可合并中间版本。二者均使用最后一条计入统计的消息序号作为revision，空统计为0。按地址、当前来源和版本接收，不能把快照累加。缓存命中率分母为`cache_reported_input_tokens`，零分母没有可用比例。刷新或翻页不改变用量；用量监控独立于历史批次编码，共用记录来源的关闭及完成等待。

工具状态投影保留alias、description、input_schema与script_path，并附带owner_task_id和binding。资源查询的driver与tool入口统一指向main.lua。

状态投递使用来源版本和当前快照，同一来源的连续更新可以合并。持久消息、MCL与日志读取Agent存储的提交水位，按实际序号交付新增记录。Driver UI和模型配置有各自的文件监控。

客户端注册身份保存在共享Clients Resource的连接槽位，字段为connection_id、client_type与name。注册成功返回name和client_type，网络MCL使用独立External来源及该连接的取消token；Workspace与Agent继续按自己的实体地址定位。

World回调通过 `RuntimeEventSender::send_event(ClosureEvent::new(...))` 投递；只发送通知的上下文也使用 `RuntimeEventSender`，入口就绪状态继续保存在共享 `Arc<OnceLock<_>>`。异步操作由外层ClosureEvent取得运行时，提交owned `Future<Output = ()>`；业务结果通过原oneshot回复，监控调用方显式等待结果并报告任务失败。没有通用兼容层或新增公开业务事件。

来源关闭会撤销投递能力，取消监控并等待在途读取完成。连接关闭从共享Clients集合移除注册身份并取消连接token。领域中已受理的任务继续沿各自的监督流程完成。

DTO单元测试覆盖磁盘来源过滤、原子替换、设置来源生命周期，以及记录/UI监控在ClosureEvent尚未执行时取消仍必须等待真实完成。`records`回归还覆盖内部压缩审计超过100000节点时，用户消息与工具完成记录仍保留真实序号并完整编码。`cargo test -p dto_plugin --lib`的9项测试通过。

[WebSocket集成测试](../../compose/tests/dto_websocket.rs)中的`large_internal_compaction_audit_keeps_later_user_and_tool_messages_live`使用临时存储与独立loopback服务，在一条大型内部压缩审计之后连续两轮写入用户/工具完成消息，确认同一连接持续收到通知且能查询完整审计，无需刷新或重连。服务端完整记录不套用客户端参数节点/深度预算；客户端入站限制仍由protocol执行。测试不连接生产服务或修改用户Agent数据。

## 查阅实现

- [插件安装与公开绑定](src/lib.rs)
- [请求受理](src/system.rs)、[网络处理](src/handler.rs)
- [状态探针](src/probes.rs)、[Workspace来源](src/workspaces.rs)
- [记录同步](src/records.rs)、[UI资源读取](src/ui.rs)
- [领域概览](../README.md)、[设计参考](../DESIGN.md)
- [请求、查询与同步测试](../../compose/tests/dto_websocket.rs)
