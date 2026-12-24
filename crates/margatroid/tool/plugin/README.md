# tool_plugin：执行工具程序

`tool_plugin` 把工具资源、Agent/Workspace 状态和包装器启动脚本组合为真实工具执行。
它提供 `ToolPlugin` 与独立 `tool_runner`，使用 [tool_core](../core/README.md) 保存运行任务，
使用 [lua_runtime_core](../../lua_runtime/core/README.md) 安装共享 Lua 宿主能力。
依赖和 runner 构建目标见 [Cargo 清单](Cargo.toml)。

Agent 和 Workspace 在创建实体时同步挂载 `ToolTasks::new()`。`tool_execute_system` 仅由 `ToolExecuteRequest` 触发。

## 接入时需要的对象

| 对象 | 作用 |
| --- | --- |
| `ToolPlugin` | 配置执行调度、runner 路径、预算和任务观察者 |
| `ToolExecuteRequest` | 通过 `Registered` 或 `Path` 提交一次调用 |
| `ToolTasks` | 调用宿主持有的活动任务集合 |
| `ToolExecutionLimits` | 配置 VM 内存与输出窗口 |
| `TaskObserverBinder` | 任务集合初始化时安装观察能力 |
| `LuaServices` | 使用执行身份转交 Agent 与任务等业务操作 |

公开安装接口见 [lib](src/lib.rs)，业务服务安装入口为 `install_lua_services`，runner 入口为 `runner_main`。

## 跑通一次路径调用

[路径执行测试](tests/path.rs) 展示如何安装 `RuntimePlugin`、`AsyncRuntimePlugin` 和 `ToolPlugin`，并给执行实体挂载 `ToolTasks::new()`。`ToolPlugin` 调用 `install_lua_services`；应用已有 `LuaServices` 时保留原服务，不重复安装。
应用把实际 runner 路径传入安装函数：

```rust
use core_plugin::App;
use std::path::PathBuf;
use tool_plugin::ToolPlugin;

fn install_tool_plugin(app: &mut App, runner: PathBuf) {
    app.add_plugin(ToolPlugin::new().with_runner_path(runner));
}
```

随后发送 `ToolExecuteRequest::Path { initiator, path, arguments, reply }`，其中path为工具的main.lua绝对路径，并推进应用调度，
从 reply 读取结果，继续等待任务集合清空；测试同时演示真实 schema 校验。
注册入口的调用、原调用 ID 和 alias 关联见 [执行测试](tests/execution.rs)。
`ToolPlugin::new()` 选择当前程序同目录的 runner；`with_schedule` 接受 UPDATE 或 POST_UPDATE。
`with_limits` 配置预算，`with_task_observer` 配置任务观察者。

## 一次执行的所有权交接

1. System 校验执行实体和可选 turn，取得工具记录、程序路径、工作目录及选中脚本的 owned 数据。
2. 注册任务后，System 从 World 取得 `AsyncRuntimeHandle`，直接 `spawn` 持有 `ToolLaunchGuard` 的 Future。启动任务把监督器的 `JoinHandle` 交给任务句柄后才放行监督器；worker 加载 Lua，调用 `configure(argument, binding)`。
3. worker 通过 Configured 协议等待宿主确认 `timeout_ms`，然后开放能力并运行 `execute(argument, binding)`。
4. Return 帧交付原调用结果；Write/Replace、输入和宿主请求继续服务活动任务。
5. 结束时监督器回收 worker、后代、管道与临时资源，再通过 core 完成移除。

`ToolRuntime` 与 `ServiceOwner` 各持有 `Arc<RuntimeEventSender>`，执行上下文和服务回调只保留对应的 `Weak`。
启动端直接处理交接错误，并将交接 panic 转为 `SubmitFailed`，无需等待下一帧。显式补偿先解除 guard，避免析构时重复回复或取消。缺少运行时、提交被拒或启动 Future 在交接前被丢弃时，由 guard 析构补偿。交接成功只表示监督器接管，执行结果和真实清理仍由监督器负责。

启动请求 `RunnerRequest` 版本为 2，调用参数 `arguments`、注册绑定 `binding` 与宿主元数据 `context` 分开传输。宿主与 runner 需要配套构建；后续双向消息帧仍为版本 1。
协议帧经 stdout 的双向版本化 NDJSON 传输，诊断使用 stderr；相关实现入口见 [handler](src/handler.rs)。
`return_result` 保留任务存活，自身 `finish` 通过执行控制结束 Lua，结束其他任务则等待实际清理。
配置确认后的任务 deadline 覆盖执行与后续交互，零表示持续存活；预算说明见 [配置测试](tests/configuration.rs)。

## 来源身份与业务能力

工具记录保存description与input_schema值及script_path。Registered按登记的schema快照校验，每次执行读取script_path；Path按main.lua定位同目录description.md与input.schema.json。margatroid.context.resource_dir取实际脚本父目录，source_origin为实际脚本路径。

Worker 的 `Send` 帧携带显式来源选择及可选目标代际，`Input` 帧把宿主来源和值分别传输。来源使用当前实际任务所属地址，可能是 Workspace 或父 Agent。`agent:creator` 只返回同 Workspace 运行中 Agent 的有效创建任务，不能由用户消息指定执行代际。独立 VM 的 `task_receive` 也返回值和只读引用。`wait_closed` 只观察，不发起清理。

Agent 数据服务复用执行绑定核对自身和目标，只有自身可以写入，跨 Agent 仅可读取同 Workspace 的公开键。阻塞存储操作由运行时监督，不占用 World 调度。构建测试 runner 后，`cargo test -p compose --test mcl_commands real_driver_` 覆盖真实工具批次、委托回执、目标退出、私有数据与跨 Workspace 拒绝；`cargo test -p tool_plugin --test execution task_source` 覆盖旧代际与伪造来源。

动态注册要求显式script_path。描述支持description字符串或description_path文件，schema支持input_schema值或schema_path文件，每对来源选择一项。异步worker读取并校验材料，World阶段复核执行身份、目标及lifetime，再原子发布整批值快照。
自动任务和工具 worker 转发的共享服务调用都携带 `LuaExecutionIdentity`。需要访问 World 时，`request!` 将具名 `ServiceRequest` 和对应类型的 oneshot 回复端封装为 `ServiceEvent`。`service_system` 在 `PRE_UPDATE` 按顺序取出请求，调用相应处理函数核对身份和目标。`with_schedule` 不改变服务系统的调度。

工具宿主用 `Address::validate` 校验地址格式，用 `world.entity_by_address` 定位实体，再核对组件和 Workspace。测试夹具先调用 `world.register_address(entity, path)`，再把返回的 `Address` 挂到同一实体；更换地址前先移除旧组件。

服务回复与业务完成可能是两个步骤。`agent_stop` 先用 `AsyncRuntimeHandle::spawn` 安排独立等待，再发送 `StopAgent`；Lua 得到的是提交确认。调用任务被取消不影响等待，停止失败或回复丢失由 tracing 记录。
任务控制先验证当前调用实体和执行实例，再查目标。只有目标实体或任务不存在、已清理或执行实例已替换时，才给 `TaskMissing` 加内部来源标记；Tool 回复仍是原错误。调用者失效、任务集合缺失、注册生命周期和清理错误不会由此降级。`cargo test -p tool_plugin --test bundled task_control_tools_pass` 覆盖真实 worker 往返。

动态注册项通过实际 `TaskScope` 绑定生命周期；作用域结束撤销工具定义，已受理调用继续独立收口。
Agent 创建的存储、启动回复与子 Agent 关闭由同一次任务监督，入口见 [services](src/services.rs)。
任务创建 Agent 前，普通工具日志归发起 Agent；Workspace 没有 AgentStorage，此时按实际级别输出 tracing。创建成功后，Driver 主动日志与 Lua 异常按执行绑定写入目标 Agent 的 `agent_logs`，来源为 `driver`，宿主故障保持 `host`。同任务创建多个 Agent 时，每个有效实例各收到一条，使用自己的地址与当前回合；失效绑定不会回写父 Agent。未绑定输出包含调用、任务、阶段及可用的重试次数、等待时间和请求 ID，不展开整个 details 对象。
`cargo test -p compose --test unified_lua` 覆盖真实 worker 的父子归属和共享任务多目标写入。

## worker 消息与效果

```lua
local m = margatroid.mcl
local ctx = m:expression('ctx')
local history, err = ctx:slice(-8, nil):eval():unwrap()
if not history then error(err.message) end
local prompt = margatroid.message:from_table({{type='user', content='继续'}})
local infer = m:effect('inference', {turn='turn-1'})
local tools = m:effect('toolcall')
local result, failure = (history + prompt):run(infer >> tools):unwrap()
if not result then error(failure.message) end
if not result:empty() then
    local last, err = result[-1]:to_table():unwrap()
    if err then error(err.message) end
end
```

表达式和消息支持 `+`、从 0 开始的整数索引、负索引及左闭右开的 `slice(start, end)`，`nil` 表示开放端。`from_table` 同步校验并冻结输入，禁止显式 `sequence`，首次使用时异步上传。消息还可查询 `len`、`empty`、`has_data`、`has_reasoning`、`has_tool_calls`，单条 assistant 可读 `stop_reason` 和 `usage`。`unwrap()` 可重复调用；失败返回 `nil, error`，含 `stage`、`kind`、`message`、`retryable` 和可选 `details`；效果失败另有从 1 开始的 `step`，后续步骤不执行。

[消息桥](src/message.rs) 使用现有 `RunnerFrame::Host`。每次执行独占宿主表，最多 1024 个随机 128 位句柄，每条序列最多 65536 项，合计最多 1048576 项。最后一个 Lua 引用回收后随下次消息请求批量释放，退出时取消并等待在途调用、清空整表。仅 `from_table` 和 `to_table` 传输完整消息，效果中间值留在宿主。[宿主操作](../../lua_runtime/README.md#消息与宿主操作)、`eval` 和 `run` 的每一步都通过已有宿主请求复核任务、来源及 Workspace，选择执行实例唯一绑定的存活 Agent；无绑定才用任务所属 Agent，多绑定或绑定失效均拒绝。目标不由 worker 指定。需要 World 中的 `mcl_core::MessageGateway`，调用由宿主携带真实执行实例和取消令牌。

同一 worker 执行会话首次求值或执行时固定目标实体及 Agent 实例，之后的调用不得切换到另一个目标，地址复用也不例外。

首次路由后固定目标实体及会话。`take` 在提交前预留结果额度；消息入参、结果只传句柄，单条 `kind`、`content`、`tag` 只传所查属性。

验证：`cargo test -p tool_plugin --lib message_` 和 `cargo test -p tool_plugin --test execution worker_message`。后者启动真实 worker，通过测试网关检查来源、表达式、消息操作和效果短路；Linux 监督器需要读取 `/proc/*/stat` 才能证明后代回收完成。
[诊断测试](tests/diagnostics.rs) 展示来源关联、原始 traceback 保存与调用方错误结果。

## 平台与后续导航

Linux监督器使用subreaper回收收养的后代。选中包装器时通过 `/bin/sh main.sh <worker命令及参数>` 启动，未选中时直接运行worker；资源脚本自行选择隔离后端与策略。内置脚本显式export应用bin到PATH后使用Landstrip 0.22.5，Linux选择container。嵌入方安装ToolPlugin时为需要应用私有依赖的脚本提供MARGATROID_HOME；插件保持调用环境的PATH。
macOS监督器为worker建立独立进程组，通过kqueue的fork/exit通知与libproc身份快照持续跟踪后代；清理时按进程唯一身份暂停、补扫、终止并确认退出。macOS清理保证覆盖已观察身份与可枚举的worker组成员，快速fork、退出和重归属之间存在系统跟踪竞态。直接worker、协议管道和监督任务均等待实际结束。

MECS be55e7e 适配验证中，tool core 的 47 个测试与 plugin 的 16 个单元测试通过，包括排队启动在应用释放时收口、监督器 panic 和取消等待后保留清理监督。
当前环境运行 bundled 与直接 runner configuration 集成测试时，后代扫描报告 `Permission denied (os error 13)`，随后返回 `CleanupFailed` / `supervisor cleanup pending`；这些真实进程清理测试尚未通过，需在允许后代扫描的环境完成验证。

- 完整 Return、Send、Read、Finish 交互：[执行测试](tests/execution.rs)。
- 包装器启动及安全诊断：[runner 测试](tests/runner.rs)。
- 实际文件、终端与 task-list 工具：[资源集成测试](tests/bundled.rs)。
- worker 内 HTTP 请求：[HTTP 测试](tests/http.rs)。
- VM 分配器与外部进程生命周期：[内存测试](tests/memory.rs)。
