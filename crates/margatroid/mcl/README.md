# MCL 接口参考

> **接口边界**：装配 `MclPlugin` 后，独立 VM 和工具 worker 可调用类型化消息接口。内置 Assistant 使用同一入口。宿主操作和消息求值由目标 Agent 的队列受理。参见 [MCL 设计](DESIGN.md)、[Lua 宿主](../lua_runtime/DESIGN.md)、[Block](../storage/DESIGN.md) 和[消息资源](../prompt_resource/DESIGN.md)。

## 先取得消息，再执行行为

`Message` 是唯一的表达式值，表示有序消息序列。`Expression` 描述如何取得它，`Effect` 描述如何使用它，`Result` 包装一次成功或失败。后三者不是额外的 MCL 值类型。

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

`ctx` 可以跨回合复用。每次 `eval()` 重新读取来源；同一个 `message` 则固定了当次内容。再次调用 `message:run(infer)` 使用原快照，但会发起新的推理。`infer >> tools` 只把推理输出交给工具，最终返回工具输出；如果还要保存模型回复，应分两次执行，在中间显式保存它。后一步失败不会撤销已经发生的操作，不能据此自动重试整条链。

| 对象 | 允许的操作 | 边界 |
| --- | --- | --- |
| `Expression` | 同类 `+`、索引、切片、`eval()` | 不与 `Message` 相加，不提供 `run()` |
| `Effect` | 同类 `>>` | 只组合行为；`eval` 不是行为名 |
| `Message` | 同类 `+`、索引、切片、`run(effect)`、`len()`、`empty()`、`to_table()` | 只接受一个显式 Effect；无默认行为，不隐式转表 |
| `Result` | `unwrap()` | 成功得到 `message, nil`，失败得到 `nil, err` |

不要把 `ctx:eval():unwrap():run(pipe)` 写成一行。Lua 会丢弃中间解包的第二个返回值；求值失败时，后续对 `nil` 的调用会掩盖原错误。空消息则是成功值，可以调用 `message:empty()`，不是 `nil`。

**目标边界**：宿主按真实来源和完整代际绑定目标 Agent，不允许跨目标拼接表达式。索引从零开始，负数从尾部计数，越界失败。切片左闭右开，开放端点取序列边界，越界截断，反向范围为空。资源引用使用 `@` 加完整消息资源地址。Block 写入只接收已求值消息。

`toolcall` 只接受单条 Assistant 消息；没有调用时成功返回空序列。调用结果按输入顺序排列，工具报告的失败属于消息，基础设施失败属于执行错误。结构化错误保留阶段、步骤、类别、说明、可重试性及必要详情。`retryable` 只描述失败步骤。历史中的 tag 和 error 不是模型输入。推理的宿主请求 ID 在错误顶层 request_id，上游详情留在 details。

Agent 负责操作队列与关闭排空，宿主负责受理和操作审计。Web 消息入口不应假定 Driver 的内部 Block 名称。资源、调用配置及工具包装器由宿主管理，不扩展 MCL 值域。新数据契约不触发原数据库的自动转换。

## 宿主调用

以下名称均相对 `margatroid`。普通操作直接返回 `value, nil` 或 `nil, err`；无数据时成功值是 true。它们不是表达式节点，也不是 Effect。传入消息使用 Message，不接受表达式或隐式数组转换。

| 对象 | 方法 | 结果或用途 |
| --- | --- | --- |
| message | from_table(rows) | 显式构造消息，不允许传入历史序号 |
| block | create(name, {temporary = true}) | 创建指定生命周期的 Block，持久使用 false |
| block | set(name, msg)、append(name, msg)、insert(name, index, msg) | 替换、追加、插入 |
| block | take(name)、move(from, to) | 原子取首条，空时得到空 Message；move 按原顺序追加后清空源 |
| block | clear(name)、remove(name, start, end) | 清空或删除范围 |
| block | snapshot(name)、snapshots(name)、restore(name, id) | 保存、查看或恢复快照 |
| history | append(msg)、record(row) | 返回带真实 sequence 的 Message；record 只写 tag 或 error |
| config | get()、set(path, value)、delete(path) | 访问持久配置，修改不会直接切换当前模型 |
| inference | set_model(parameters) | 校验模型路由并激活当前 Agent 的参数 |
| tools | import(address, alias)、import_wrapper(address, alias)、set_wrapper(alias) | 注册工具和包装器，传 nil 取消选择 |
| turn | start()、finish(turn) | 取得回合 ID；结束时等待所关联推理完成清理 |
| agent | ready()、wake() | 就绪或唤醒 |

`Message` 的 kind、content、tag、stop_reason、usage 和 has_tool_calls、has_reasoning、has_data 支持检查结果，不必为分支判断调用 to_table。只有明确需要普通 Lua 数据时才导出。

`agent.message.send` 提交非空 user 序列；宿主追加到 pending 后唤醒 Agent，回执不代表推理已结束。内置 Driver 初始化时创建这个 TEMP Block，逐条 take；会话和模型响应另写历史与 conversation。自定义 Driver 使用此入口也必须提供 pending。网络操作及响应见 [DTO](../dto/README.md)。

## 持久化示例

```lua
local input = margatroid.message:from_table({{type = "user", content = "hello"}})
local saved, err = margatroid.history:append(input)
if err then return nil, err end
return margatroid.block:append("conversation", saved)
```

两次写入各自确认，不组成一个事务。收到 CommitUnknown 时不能假定未写入。TEMP 的内容、映射及快照只在实例内存中；持久快照复制 timeline，恢复时先将当前 timeline 改名归档。程序不转换旧数据库或旧初始化配置。
