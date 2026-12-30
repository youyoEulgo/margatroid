# Execution

[Lua Driver 接口](../../../doc/zh-CN/reference-driver.md) · [消息与引用](../../../doc/zh-CN/reference-messages.md) · [核心](core/README.md) · [插件](plugin/README.md) · [设计](DESIGN.md)

`margatroid.message` 构造消息值和读取表达式，`margatroid.execution` 构造命令。只有 `agent:run(command)` 把命令提交给该 Agent 的队列。创建 Agent、收取任务输入、取消和日志不通过这个入口。

```lua
local msg, exc = margatroid.message, margatroid.execution
local input = msg:expression("@message:margatroid/assistant-soul:dev + recent")
local reply = agent:run(exc.inference:call(input, {turn = turn}))
if reply:has_tool_calls() then
    local results = agent:run(exc.tools:call(reply, {turn = turn}))
    agent:run(exc.block:append("recent", reply + results))
else
    agent:run(exc.block:append("recent", reply))
end
```

## 读取与执行

- `Expression` 可复用。`exc.message:eval(expr)` 执行时固定选中的页；单条下标产生单条引用，切片始终产生序列引用。下标从零开始，切片左闭右开，Lua 负数相对末尾。
- 拼接、索引及切片引用不读正文。`exc.message:materialize(ref)` 执行后取得本地值。写 Block 可直接复用同库引用，不能使用外库页。
- `exc.inference:call` 接受表达式、引用或消息值，返回单条 Assistant；`exc.tools:call` 要求单条 Assistant，返回按调用顺序排列的消息序列。收到回复不会自动写入 Block。
- 命令失败抛出结构化错误。可用 `pcall(agent.run, agent, command)` 恢复。工具业务失败与宿主错误不同：前者可能返回 `failed=true` 的消息。不要重放已经执行过的工具调用或结果不确定的命令。

## 顺序与原子性

每个目标独立按 FIFO 受理。`HostAction::Invoke` 在串行位内固定输入并提交领域请求，交接后允许后续命令执行。等待回复期间仍跟踪取消和收尾。

`exc.block:transaction()` 只接受 Block 写入，作为一个队列项提交，事务内的表达式可读到之前的写入。工作索引整体提交或回滚，页池独立保存。快照另行提交，既不参与回滚，也不把模型请求期间的其他写入隔离掉。见 [Storage](../storage/DESIGN.md)。

网络入口 `agent.message.send` 要求非空 User 序列，`agent.driver.send` 投递单个值。成功只确认批次投递，不代表 Driver 完成处理。见 [DTO](../dto/README.md)。
