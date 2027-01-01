# lua_runtime_plugin：监督独立嵌入 VM

`lua_runtime_plugin` 把 [lua_runtime_core](../core/README.md) 的独立 VM 协议接入 ECS 应用。
它组合 Workspace、地址、Agent、存储、Execution 与任务 core，持有线程监督资源并完成启动和停止回复。
工具 runner 的执行监督入口见 [tool_plugin](../../tool/plugin/README.md)。
[Cargo 清单](Cargo.toml) 展示依赖，[lib](src/lib.rs) 展示公开插件配置。

停止系统由 `StopDriverLuaVm` 或 `StopResult` 触发，启动系统由 `StartDriverLuaVm` 或 `StartResult` 触发，退出系统由 `DriverLuaVmExited` 触发，日志回合查询系统由 `LookupDriverTurn` 触发。四个系统通过 `#[sekaio::system(on(E))] f` 在同一调度中依次注册。

## 围绕这些对象接入

独立 VM 启动时从 World 克隆可选的 `execution_core::ExecutionGateway`。仅在网关存在时，[execute_lua](src/handler.rs) 通过 [message::install](src/message.rs) 注册回调。`Margatroid::enable` 在 configure 完成后统一开放这些回调。

`GatewayHost` 将表达式求值和每个管道步骤分别交给网关的 `Evaluate` 和 `Execute`。Block、历史、配置、模型、回合、就绪、唤醒和工具导入等[宿主操作](../README.md#消息与宿主操作)通过 `ExecutionGateway::host` 直接提交，独立于 `LuaServices`。来源固定为当前 owner、启动时的地址和 `Some(start_id)`，目标也是 owner。每次调用使用实例取消令牌的新子令牌，唯一请求 ID 由网关分配。

| 对象 | 接入与生命周期职责 |
| --- | --- |
| `InstalledRuntime` / `VmThreads` | 保存已验证的 VM 预算与线程监督状态 |
| `LuaRuntimeConfig` | 保存内存、源码、启动等待与 hook 配置 |
| `StartDriverLuaVm` | 传入 owner、workspace、程序、环境及启动回复端 |
| `DriverLuaVmInstance` | 用完整 owner Entity 和 start_id 标识一次启动 |
| `DriverLuaVm` | 挂在执行宿主上的 ready、wake、ended 与取消组件 |
| `StopDriverLuaVm` | 请求结束指定实例，等待实际退出与线程 join |
| `LuaServices` | 由应用安装，使用真实执行身份转交业务操作 |

## 从应用安装到启动回复

完整应用安装见 [运行测试](tests/runtime.rs) 的 `Fixture::new`：
Compose 准备运行时句柄，在组装 App 前插入资源并注册系统：

```rust
use lua_runtime_plugin as lua;

world.insert_resource(lua::VmThreads::default());
world.insert_resource(lua::InstalledRuntime::new(config)?);
update.add_system(lua::stop_driver_lua_vm_system);
update.add_system(lua::start_driver_lua_vm_system);
update.add_system(lua::driver_lua_vm_exit_system);
update.add_system(lua::lookup_driver_turn_system);
```

调用方建立实际 owner 与 Workspace，安装 `LuaServices`，再发送 `StartDriverLuaVm`。
[同一测试](tests/runtime.rs) 的 `start_request` 给出 program、environment 与 oneshot 回复端的完整构造。
宿主服务或事件适配器在初始化完成后，以本次 `DriverLuaVmInstance` 调用 `WorldLuaRuntimeExt::driver_ready`，启动请求随之收到对应实例。
随后 `margatroid:wait(target)` 通过服务等待目标唤醒，调用方可用该实例提交停止请求。

## 跟随一次 VM 生命周期

1. 启动处理校验 owner、Workspace、地址与环境，为本次执行建立唯一 start_id。
2. owner 挂载 `DriverLuaVm`，`VmThreads` 保存受监督线程，线程内建立当前线程 Tokio Runtime 和 LocalSet。
3. Lua 加载程序并调用 configure，配置确认后开放宿主方法并运行 execute。
4. ready 等待完成后交付启动实例；启动超时或失败时，取消任务并等待退出。
5. 停止处理关闭 wake 并请求取消，等待 ended、进程退出、日志提交及线程 join。
6. 清理完成后移除组件和线程记录。自然退出沿用同一流程。

启停事件与内部结果的调度入口见 [system](src/system.rs)，处理流程见 [handler](src/handler.rs)，线程监督见 [types](src/types.rs)。
多个线程等待者共享 join 结果；清理失败时组件和控制能力继续由监督者持有。

启停处理直接调用 `AsyncRuntimeHandle::spawn`。启动与 join 监督均受理后才创建线程；任一提交失败时撤销组件并回复 `Closed`。停止提交若在运行时排空期间失败，已受理的 join 监督接管停止上下文，确认 ended 和线程 join 才能回复成功。
内部 Tokio 任务返回原领域 Result，
监督者通过 `RuntimeEventSender` 发送私有 `StartResult` / `StopResult` 事件，原启停 System 读取并回复。
内部任务 panic/cancel 的 `JoinError` 转为 `CleanupFailed`，保留实例和原 reply；启动失败取消并等待停止清理，停止失败等待线程 join。
日志通过 `Reply::channel()` 创建一次回复，发送私有事件 `LookupDriverTurn`。系统核对 owner 和 start_id，再读取 Agent 当前 turn；实例已失效或 Agent 缺失 时返回 `None`。等待回复和排空运行时期间须驱动 注册这些系统的调度。

## 业务身份怎样保留

owner 表示实际执行宿主，`LuaExecutionIdentity` 固定 source、workspace、address、instance 和取消 token。
业务服务据此验证来源；`margatroid.context` 提供资源目录与任务地址。`LuaEnvironment.globals` 中的 `argument` 在安装 Lua 全局前取出，仅作为入口实参，默认值为空对象。独立 VM 直接调用两个入口，工具注册绑定参数均为 `nil`。
只有 owner 的真实任务集合中 execution_id 匹配本次执行时，plugin 才捕获任务能力，
并通过 `execution_finished` 等待其任务创建交接与子 Agent 清理。
独立 VM 自身的 ready/wake 服务于嵌入入口，业务 Agent 等待由 `LuaServices` 转交实际 AgentWakeSlot。

`cargo test -p lua_runtime_plugin --test runtime` 覆盖运行时排空时的启动提交失败和停止清理、日志回合查询、宿主 panic、重复停止、自然退出及线程和进程回收。

## 继续查接口与示例

- 两阶段参数和 context 快照：[运行测试](tests/runtime.rs) 的 `standalone_entries_receive_fresh_argument_and_no_registration_binding`。
- 自然退出、重复停止、旧实例与线程 join：[运行测试](tests/runtime.rs)。
- 文件、数据、进程与 wait_any：[运行测试](tests/runtime.rs) 的 `driver_can_use_shared_data_files_processes_and_wait_any`。
- 共享 host、HTTP 和值桥接：[core 开发入口](../core/README.md)。
