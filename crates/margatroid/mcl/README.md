# MCL 接口参考

> **接口边界**：装配 `MclPlugin` 后，独立 VM 和工具 worker 可调用类型化消息接口。内置 Assistant 使用同一入口。宿主操作和消息求值由目标 Agent 的队列受理。参见 [MCL 设计](DESIGN.md)、[Lua 宿主](../lua_runtime/DESIGN.md)、[Block](../storage/DESIGN.md) 和[消息资源](../prompt_resource/DESIGN.md)。

## 先取得消息，再执行行为

MCL 的表达式值只有 `MessageSequence`，即有序消息序列。`Expression` 描述如何取得序列，`Effect` 描述如何使用序列，`Result` 包装成功值或错误。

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

`ctx` 可以跨回合复用。每次 `eval()` 按来源去重，先在锁外读取消息资源，再在同一把存储锁内取得 Block 长度和命中区间的有序页指针。重叠区间合并读取，结果保留重复位置。

已取得的序列保留求值时的内容。修改 Block 或资源后，重新求值即可读取新内容。序列可以只持有页引用；存储关闭后读取这些页会失败。

`message:run(infer)` 每次都发起新的推理。每步成功后，宿主保存通过准入的输出消息页。输出为空的中止回执只驻内存。Driver 负责将消息加入 Block。

`infer >> tools` 只返回工具输出。要把模型回复也加入会话，分别运行推理与工具效果并保留中间回复。内置主、子 Driver 在取得完整结果后，用一次 `append(message + results)` 提交调用组。

Effect 失败时整组跳过追加，已执行的操作保留。Block 索引事务失败时整体回滚。独立保存的消息页经索引提交后才属于 Block。提交结果待确认时，宿主跳过自动重放。

| 对象 | 允许的操作 | 边界 |
| --- | --- | --- |
| `Expression` | 同类 `+`、索引、切片、`eval()` | 只与同类相加；求值后在 `MessageSequence` 上调用 `run()` |
| `Effect` | 同类 `>>` | 只组合行为；`eval` 属于表达式操作 |
| `MessageSequence` | 同类 `+`、索引、切片、`run(effect)`、`len()`、`empty()`、`to_table()` | `run` 要求显式传入一个 Effect；转表须显式调用 `to_table()` |
| `Result` | `unwrap()` | 成功得到 `value, nil`，失败得到 `nil, err` |

分两步解包求值结果和执行结果。连写 `ctx:eval():unwrap():run(pipe)` 时，Lua 会丢弃中间解包的第二个返回值。求值失败时，对 `nil` 的调用会掩盖原错误。空序列是成功值，可用 `message:empty()` 判断。

**目标边界**：宿主按真实来源和完整代际绑定目标 Agent。表达式只能在同一目标内拼接。资源引用使用 `@` 加完整消息资源地址。Block 写入只接收已求值消息。

**索引与切片**：MCL 文本里的下标和切片端点可写作零或正整数、`len`、`len-N` 或 `len+N`（N 为零或正整数）。`len` 是当前序列长度，最后一条为 `recent[len-1]`。下标从零开始，越界失败。切片两端必填，左闭右开，越界截断，反向范围为空。Lua `:slice` 方法接受可空整数参数。

**读取限制**：按切片前的完整长度统计去重来源，合计最多 65,536 条。求值时已物化来源共用 64 MiB JSON 序列化预算，页引用延迟读取正文。每次 `MessageSequence.materialize()` 另有 64 MiB 预算，内联消息与各来源的所有批次共同累计。拼接、索引、切片、`len()` 和 `empty()` 直接操作序列结构。

`toolcall` 只接受单条 Assistant 消息，调用列表为空时成功返回空序列。调用 ID 在本批内唯一，ID 和工具名去除首尾空白后都须至少保留一个字符。参数 JSON 解析失败时，对应位置返回失败的工具消息。宿主等齐所有已提交调用的回复，按输入顺序排列结果。

对于 `TaskMissing`，只有任务控制操作明确标记的目标缺失才生成 `failed=true` 消息。消息保留原错误文本、`tool_call_id` 和 `tool_name`，同批其他结果照常返回。调用者缺失、任务集合缺失和基础设施失败均为执行错误。

`retryable` 只描述失败步骤。推理领域返回错误时，`request_id` 存放宿主请求 ID，`details` 保留上游详情。

## 宿主调用

以下名称均相对 `margatroid`。消息参数只接受 `MessageSequence`。表达式先求值，数组通过 `message:from_table` 直接构造绑定当前目标的序列。其余操作返回 `value, nil` 或 `nil, err`；只确认操作成功时返回 `true, nil`。

| 对象 | 方法 | 结果或用途 |
| --- | --- | --- |
| message | from_table(rows) | 从最多 65,536 条通用消息构造序列；`sequence` 属于历史记录，`AgentMessage` 只含消息字段 |
| block | create(name)、create(names) | 接受单个名称或从 1 开始连续的字符串数组。整批一次提交，已有块和重复名称保留原内容，空数组跳过写入，失败整批回滚 |
| block | set(name, msg)、append(name, msg)、insert(name, index, msg) | 替换、追加、插入 |
| block | take(name)、move(from, to) | 原子取首条，空时得到空 MessageSequence；move 按原顺序追加后清空源 |
| block | clear(name)、remove(name, start, end) | 清空或删除范围 |
| block | snapshot()、snapshot(name)、snapshots()、restore(id) | 对整个 Agent 的全部 Block 创建快照、查看目录或按 ID 恢复；`name` 为可选快照名 |
| config | get()、set(path, value)、delete(path) | 访问持久配置，修改后当前模型保持原值 |
| inference | set_model(parameters) | 校验模型路由并激活当前 Agent 的参数 |
| tools | import(address, alias)、import_wrapper(address, alias)、set_wrapper(alias) | 注册工具和包装器，传 nil 取消选择 |
| turn | start()、finish(turn) | 取得回合 ID；结束时等待所关联推理完成清理 |
| agent | ready() | 报告就绪 |
| agent | set_driver_state(state)、notify(object) | 仅创建该 Agent 的 Driver 可发布状态或通知；传 `nil` 清除状态 |

`kind()`、`content()`、`tag()` 要求单条消息，`stop_reason()` 和 `usage()` 还要求它是 Assistant。`has_tool_calls()`、`has_reasoning()`、`has_data()` 检查整个序列。这些方法会物化消息；需要普通 Lua 数据时用 `msg:to_table():unwrap()`。

网络入口 `agent.message.send` 要求序列至少含一条消息且全为 User，逐条转为 JSON。`agent.driver.send` 投递单个值。两者都要求目标处于 Running。宿主核对创建任务的执行身份后调用 `send_batch`。成功只确认批次投递，Driver 处理与推理完成属于后续阶段。见 [DTO](../dto/README.md)。

## 持久化示例

```lua
local input = margatroid.message:from_table({{type = "user", content = "hello"}})
local block = margatroid.block
local ok, err = block:create("conversation")
if err then return nil, err end
return block:append("conversation", input)
```

写入时直接复用同库页引用，跨库页引用触发错误。内联消息按对象身份去重保存，再按原顺序写入引用。创建与追加各自确认。`CommitUnknown` 表示写入结果待确认，数据可能已写入。

快照复制整个 timeline，恢复时先将当前 timeline 改名归档。`snapshots()` 返回 `timeline` 和 `snapshots`。
