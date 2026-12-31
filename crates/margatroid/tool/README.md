# Tool：调用与任务

Tool 领域把一次工具调用组织为可回复、可交互、可清理的任务。
调用者取得 `ToolExecuteResponse`，运行中的工作由 `ToolTasks` 持有，监督器负责资源回收。
从 [tool_core](core/README.md) 阅读任务模型，从 [tool_plugin](plugin/README.md) 接入实际 Lua 工具执行。

## 先认识五个对象

| 对象 | 在一次调用中的作用 |
| --- | --- |
| `ToolExecuteRequest` | 携带调用身份、参数以及结果回复端 |
| `ToolTasks` | 保存某个执行宿主的活动任务集合 |
| `ToolTaskHandle` | 共享输出、输入通道、回复状态与清理控制 |
| `ToolConfiguration` | 保存 Lua configure 声明的任务存活时间 |
| `ToolExecuteResponse` | 把调用标识、文字、图片和失败状态交给调用者 |

任务类型及结果结构见 [公开类型](core/src/types.rs)，请求入口见 [事件定义](core/src/events.rs)。
注册工具调用使用 `Registered`，按 `main.lua` 脚本路径执行使用 `Path`。

## 跟随一次调用

1. 调用者提交请求；plugin 取得工具程序、schema、工作目录和包装器启动脚本路径。
2. 宿主登记任务，直接调用 `AsyncRuntimeHandle::spawn` 提交启动任务。监督器启动独立 runner；Lua 加载程序，调用 `configure(argument, binding)`。
3. 宿主确认配置，开放执行能力，再调用 `execute(argument, binding)`。
4. Lua 用 `return_result` 交付原调用的一次回复，随后继续处理输入与输出。
5. `finish` 或程序退出进入清理；监督器等到实际资源回收后移除任务。

自动 Lua 任务和工具 worker 通过 `LuaServices` 访问共享业务能力。插件在 `PRE_UPDATE` 处理私有 `ServiceEvent`，因此等待服务回复和任务清理期间仍需推进应用调度。

`argument` 来自调用者，`binding` 是注册时绑定到该工具的上下文参数，缺省为 nil。宿主能力和执行信息分别通过 `margatroid` 和 `margatroid.context` 取得。下面的即时工具把参数作为结果交付，并显式结束自身：

```lua
function configure(argument, binding)
    return { timeout_ms = 30000 }
end

function execute(argument, binding)
    margatroid.task:return_result(argument)
    margatroid.task:finish(margatroid.task.self)
end
```

完整请求、调度与结果读取见 [路径执行测试](plugin/tests/path.rs)。
后台交互可沿 [执行测试](plugin/tests/execution.rs) 中的 `return_keeps_vm_alive_across_turn_changes_and_supports_json_cache_replacement` 阅读。

## 回复之后的交互

`append_output` 追加结构化值，`replace_output` 用新值替换窗口并重置读取游标。
`read_output` 消费当前游标后的值并返回 `replaced/output/error`；相邻字符串在本次读取中拼接。
`task:send(target, value, source)` 的第三参必填，显式传 `nil` 或 `margatroid.task.self`。投递成功表示输入已入队。
`task:receive()` 返回值与可选的宿主来源。来源引用可直接用于回复，只指向发送时的执行代际。同名新任务拥有独立的执行代际。
`task:wait_closed(peer)` 只观察关闭，清理由 `finish` 发起。

`agent_introduce` 一次发布简介与指南。`agent_list` 按地址列出同 Workspace 的简介，指定地址后可读取指南。

`agent_delegate` 向目标的创建任务发送带来源的用户输入，入队后返回任务 ID。收到目标回执或观察到目标关闭后，它向发起方 Driver 转发来源为空的结果，然后只结束委托任务。
`task_send` 的来源为空。宿主仅按来源引用确定回执目标，消息正文和 tag 只承载内容。
`finish` 等待目标清理，自身 finish 交由外层监督器结束执行。
`task:list(margatroid.context.task_address)` 返回当前实体中已回复且仍活动的任务摘要，保留输出游标与替换标记。同 Workspace 其他实体的 `task:list(address)` 仅含 `task_id`、`tool_name`。
`send`、`read_output`、`finish` 的目标用 `{agent=address,task_id=id}` 或宿主可信引用，不能传裸 ID。只有当前来源能读取输出或结束任务；对自身可用 `margatroid.task.self`。
`task-list` 资源把该摘要作为普通工具结果交付，示例见 [资源集成测试](plugin/tests/bundled.rs)。

## 按问题继续阅读

- 任务集合、窗口与清理控制：[core 开发入口](core/README.md)。
- 安装插件、选择 runner、运行策略与诊断：[plugin 开发入口](plugin/README.md)。
- Lua 宿主对象、值转换与嵌入 VM：[Lua Runtime](../lua_runtime/README.md)。
- 工具描述和输入 schema 的来源：[Tool Resource](../tool_resource/README.md)。
- 任务预算配置的应用入口：[Config](../config/README.md)。

本文采用 [SQLite C 接口导读](https://www.sqlite.org/cintro.html) 的对象、使用过程、接口导航顺序；异步监督背景可参考 [Tokio 任务教程](https://tokio.rs/tokio/tutorial/spawning)。
