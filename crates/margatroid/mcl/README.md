# MCL 接口参考

> **接口边界**：装配 `MclPlugin` 后，独立 VM 和工具 worker 可调用类型化消息接口。内置 Assistant 使用同一入口。宿主操作和消息求值由目标 Agent 的队列受理。参见 [MCL 设计](DESIGN.md)、[Lua 宿主](../lua_runtime/DESIGN.md)、[Block](../storage/DESIGN.md) 和[消息资源](../prompt_resource/DESIGN.md)。

## 先取得消息，再执行行为

`MessageSequence` 是唯一的表达式值，表示有序消息序列。`Expression` 描述如何取得它，`Effect` 描述如何使用它，`Result` 包装一次成功或失败。后三者不是额外的 MCL 值类型。

```lua
local mcl = margatroid.mcl
local ctx = mcl:expression("@message:margatroid/assistant-soul:dev + conversation")
local infer = mcl:effect("inference", { turn = turn, tag = tag })
local tools = mcl:effect("toolcall", { turn = turn })
local pipe = infer >> tools

local message, err = ctx:eval():unwrap()
if err then
    return nil, err
end

local output, run_err = message:run(pipe):unwrap()
if run_err then
    return nil, run_err
end
return output, nil
```

`ctx` 可以跨回合复用。每次 `eval()` 按来源去重，先在锁外读取消息资源，再在同一把存储锁内取得 Block 长度和命中区间的有序页指针。重叠区间合并读取，结果仍保留重复位置。修改 Block 或资源不会改变已取得的序列；重新求值才会看到新内容。序列可以只持有页引用，存储关闭后再读取这些页会失败。

`message:run(infer)` 每次都发起新的推理。每步成功后宿主保存通过准入的输出消息页（无可用输出的中止回执只驻内存），但不会替 Driver 把它们加入某个 Block。`infer >> tools` 最终只返回工具输出；要把模型回复也加入会话，应分别运行推理与工具效果，保留中间回复。内置主、子 Driver 等完整结果返回后，用一次 `append(message + results)` 提交调用组。Effect 失败不追加半组；Block 索引事务失败整体回滚。提交状态不明时不自动重放，独立保存的消息页不等于已加入 Block。后一步失败不会撤销已发生的操作。

| 对象 | 允许的操作 | 边界 |
| --- | --- | --- |
| `Expression` | 同类 `+`、索引、切片、`eval()` | 不与 `MessageSequence` 相加，不提供 `run()` |
| `Effect` | 同类 `>>` | 只组合行为；`eval` 不是行为名 |
| `MessageSequence` | 同类 `+`、索引、切片、`run(effect)`、`len()`、`empty()`、`to_table()` | 只接受一个显式 Effect；无默认行为，不隐式转表 |
| `Result` | `unwrap()` | 成功得到 `value, nil`，失败得到 `nil, err` |

不要把 `ctx:eval():unwrap():run(pipe)` 写成一行。Lua 会丢弃中间解包的第二个返回值；求值失败时，后续对 `nil` 的调用会掩盖原错误。空消息则是成功值，可以调用 `message:empty()`，不是 `nil`。

**目标边界**：宿主按真实来源和完整代际绑定目标 Agent，不允许跨目标拼接表达式。索引从零开始，负数从尾部计数，越界失败。切片左闭右开，开放端点取序列边界，越界截断，反向范围为空。资源引用使用 `@` 加完整消息资源地址。Block 写入只接收已求值消息。

**读取限制**：去重来源合计最多 65,536 条，切片不会降低来源计数。求值时已物化来源共用 64 MiB JSON 序列化预算，页引用不在此时读取正文。每次 `MessageSequence.materialize()` 另有累计 64 MiB 预算，内联消息与不同来源的各批次共用，不能按批次重置。拼接、索引、切片、`len()` 和 `empty()` 不需要物化。

`toolcall` 只接受单条 Assistant 消息；没有调用时成功返回空序列。调用 ID 必须唯一，ID 和工具名都不能是空白。参数不是合法 JSON 时，对应位置返回失败的工具消息。所有已提交的调用都等到回复，结果按输入顺序排列。仅任务控制操作明确标记的目标缺失 `TaskMissing` 生成含原错误文本的 `failed=true` 消息，保留 `tool_call_id`、`tool_name` 和同批其他结果。调用者或任务集合缺失仍是执行错误。基础设施失败属于执行错误，`retryable` 只描述失败步骤。推理领域返回错误时，宿主请求 ID 放在 `request_id`，上游详情留在 `details`。

## 宿主调用

以下名称均相对 `margatroid`。`message:from_table` 直接构造绑定当前目标的序列。其余操作返回 `value, nil` 或 `nil, err`；无数据时成功值是 `true`。传入消息使用 `MessageSequence`，不接受表达式或隐式数组转换。

| 对象 | 方法 | 结果或用途 |
| --- | --- | --- |
| message | from_table(rows) | 从最多 65,536 条通用消息构造序列；`AgentMessage` 没有 `sequence` 字段 |
| block | create(name)、create(names) | 一个名称或从 1 开始连续的字符串数组。整批一次提交，已有块和重复名称不清空，空数组不写入，失败整批回滚 |
| block | set(name, msg)、append(name, msg)、insert(name, index, msg) | 替换、追加、插入 |
| block | take(name)、move(from, to) | 原子取首条，空时得到空 MessageSequence；move 按原顺序追加后清空源 |
| block | clear(name)、remove(name, start, end) | 清空或删除范围 |
| block | snapshot()、snapshot(name)、snapshots()、restore(id) | 对整个 Agent 的全部 Block 创建快照、查看目录或按 ID 恢复；`name` 为可选快照名 |
| config | get()、set(path, value)、delete(path) | 访问持久配置，修改不会直接切换当前模型 |
| inference | set_model(parameters) | 校验模型路由并激活当前 Agent 的参数 |
| tools | import(address, alias)、import_wrapper(address, alias)、set_wrapper(alias) | 注册工具和包装器，传 nil 取消选择 |
| turn | start()、finish(turn) | 取得回合 ID；结束时等待所关联推理完成清理 |
| agent | ready() | 报告就绪 |
| agent | set_driver_state(state)、notify(object) | 仅创建该 Agent 的 Driver 可发布状态或通知；传 `nil` 清除状态 |

`kind()`、`content()`、`tag()` 要求单条消息，`stop_reason()` 和 `usage()` 还要求它是 Assistant。`has_tool_calls()`、`has_reasoning()`、`has_data()` 检查整个序列。这些方法会物化消息；需要普通 Lua 数据时用 `msg:to_table():unwrap()`。

网络入口 `agent.message.send` 把非空 User 序列逐条转为 JSON，`agent.driver.send` 则投递单个值。两者都要求目标处于 Running，宿主核对创建任务的执行身份后调用 `send_batch`。成功只确认批次投递，不代表 Driver 已处理或推理已结束。见 [DTO](../dto/README.md)。

## 持久化示例

```lua
local input = margatroid.message:from_table({{type = "user", content = "hello"}})
local block = margatroid.block
local ok, err = block:create("conversation")
if err then return nil, err end
return block:append("conversation", input)
```

写入时，同一存储的页引用直接复用；内联消息按对象身份去重保存，再按原顺序写入引用。跨库页引用会被拒绝。创建与追加各自确认，收到 `CommitUnknown` 时不能假定未写入。快照复制整个 timeline，恢复时先将当前 timeline 改名归档。`snapshots()` 返回 `timeline` 和 `snapshots`。
