# 消息与 MCL 参考

## Execution 消息值

`margatroid.message` 的 `user`、`system`、`assistant` 接受文本或对应字段表，`tool_call` 接受工具回执字段表。类型由构造器确定，不传 `type`。`sequence` 接受由单条消息组成的 Lua 数组。构造、组合和字段读取都在本地完成。

```lua
local msg = margatroid.message
local question = msg:user({content = "你好", tag = {source = "desktop"}})
local input = msg:system("简短回答。") + question
local last = input[-1]             -- Message
local tail = input:slice(-1, nil)  -- MessageSequence，长度为 1
agent:run(margatroid.execution.block:append("recent", last))
```

单条消息提供 `kind()`、`content()` 等字段方法；序列提供 `len()`、`empty()`、零基索引和半开切片。任意两个消息值或序列相加都得到序列。`to_table()` 直接返回单个对象或数组，不需要 `unwrap()`。下文的 `from_table` 和旧求值接口在迁移期间仍沿用原来的序列类型。

## 消息引用

`agent:run(exc.message:eval(expr))` 在执行时固定选中的消息。最外层是单条索引时返回 `MessageRef`，否则返回 `MessageSequenceRef`，不按结果条数猜测类型。引用可以直接写入 Block，不必读取正文。

```lua
local exc = margatroid.execution
local select = exc.message:eval(margatroid.message:expression("recent"))
local refs = agent:run(select)
if not refs:empty() then
    local last = agent:run(exc.message:materialize(refs[-1]))
    local tail = agent:run(exc.message:materialize(refs:slice(-1, nil)))
    assert(tail:len() == 1 and tail[0]:kind() == last:kind())
end
```

序列引用的 `len`、`empty`、索引和切片都在本地完成。`materialize` 将单条引用读成 `Message`，将序列引用读成 `MessageSequence`。修改 Block 不会改变已取得的引用；重新执行同一条 `select` 才会观察到新内容。存储关闭后，旧页引用可能无法再物化。

## 接口目录

```text
AgentMessage                    - AgentMessage
  消息对象                      * 消息对象
  system                        * AgentMessage.system
  user                          * AgentMessage.user
  assistant                     * AgentMessage.assistant
  tool_call                     * AgentMessage.tool_call
MCL                             - MCL
  文本语法                      * 文本语法
  下标                          * value[index]
  切片                          * value[start:end]
  拼接                          * left + right
  求值限制                      * 求值限制
margatroid                      - margatroid
  message                       - margatroid.message
    from_table                  * margatroid.message:from_table
  mcl                           - margatroid.mcl
    expression                  * margatroid.mcl:expression
    effect                      * margatroid.mcl:effect
Expression                      - Expression
  eval                          * Expression:eval
  slice                         * Expression:slice
MessageSequence                 - MessageSequence
  slice                         * MessageSequence:slice
  len                           * MessageSequence:len
  empty                         * MessageSequence:empty
  kind                          * MessageSequence:kind
  content                       * MessageSequence:content
  tag                           * MessageSequence:tag
  stop_reason                   * MessageSequence:stop_reason
  usage                         * MessageSequence:usage
  has_data                      * MessageSequence:has_data
  has_reasoning                 * MessageSequence:has_reasoning
  has_tool_calls                * MessageSequence:has_tool_calls
  to_table                      * MessageSequence:to_table
  run                           * MessageSequence:run
Effect                          - Effect
  >>                            * first >> next
Result                          - Result
  unwrap                        * Result:unwrap
```

## 消息对象

`AgentMessage` 表示一条消息。`MessageSequence` 表示按顺序排列的消息集合。完整 JSON 字段见 [AgentMessage](reference-websocket.md#agentmessage)。

四类消息共用以下字段：

- `type` : string · required <br>
  `Possible values` : system、user、assistant、tool_call <br>
  消息类型。

- `created_at_ms` : integer · optional · nullable <br>
  宿主写入消息页的时间，单位为 Unix 毫秒。同批消息可以共享时间戳。

- `tag` : object · optional <br>
  Driver 定义的标签。

- `extension` : object · optional <br>
  消息扩展数据，随消息页保存。

## AgentMessage.system

提供系统提示。

- `content` : string · required <br>
  系统提示正文。

example:

```json
{"type":"system","content":"请用中文回答。"}
```

## AgentMessage.user

提供用户输入。

- `content` : string · required <br>
  用户输入的文本。

- `data` : array · optional <br>
  媒体列表，默认值为 `[]`。

  - object

    - `media_type` : string · required <br>
      媒体 MIME 类型。

    - `data` : string · required <br>
      原始字节的标准 Base64 编码。

example:

```json
{"type":"user","content":"读取 note.txt","data":[]}
```

## AgentMessage.assistant

保存模型或 Driver 生成的回复。写入消息页时至少提供有效正文或一项工具调用。

- `content` : string · optional · nullable <br>
  回复正文。有效正文去除首尾空白后至少保留一个字符。

- `reasoning` : string · optional · nullable <br>
  累计思考文本。

- `request_id` : string · optional · nullable <br>
  关联的推理请求 ID。

- `tool_calls` : array · optional <br>
  工具请求列表，默认值为 `[]`。单条消息最多保存 256 项。

  - object

    - `id` : string · required <br>
      调用 ID，在本批内唯一，长度为 1 至 256 字节。

    - `tool_name` : string · required <br>
      工具名，长度为 1 至 64 字节。

    - `arguments` : string · required <br>
      编码为字符串的 JSON 参数对象。

- `stop_reason` : string · optional <br>
  `Possible values` : completed、tool_calls、length、content_filter <br>
  生成结束原因。`tool_calls` 对应至少一项调用。

- `usage` : object · optional · nullable <br>
  本次推理的 token 用量，字段见 [AgentMessage](reference-websocket.md#agentmessage)。

example:

```json
{
  "type": "assistant",
  "tool_calls": [
    {"id":"c1","tool_name":"read_file","arguments":"{\"path\":\"note.txt\"}"}
  ],
  "stop_reason": "tool_calls"
}
```

## AgentMessage.tool_call

保存一次工具调用的结果。

- `tool_call_id` : string · required <br>
  对应 `assistant.tool_calls` 中的 `id`。

- `tool_name` : string · required <br>
  执行调用的工具名。

- `content` : string · required <br>
  工具输出或错误说明。

- `data` : array · optional <br>
  媒体列表，结构同 [AgentMessage.user](#agentmessageuser) 的 `data`。

- `failed` : boolean · required <br>
  `true` 表示执行失败，`false` 表示执行成功。

example:

```json
{"type":"tool_call","tool_call_id":"c1","tool_name":"read_file","content":"Margatroid","failed":false}
```

## 文本语法

[agent.evaluate](reference-websocket.md#agentevaluate) 的 `message.expression` 和 Lua 的 `margatroid.mcl:expression(text)` 使用同一语法。

```text
expr     = term { "+" term }
term     = primary { "[" position [ ":" position ] "]" }
primary  = "[]" | block | resource | "(" expr ")"
position = uint | "len" [ ("+" | "-") uint ]
block    = [A-Za-z_][A-Za-z0-9_-]*
resource = "@message:" scope "/" name ":" tag
uint     = [0-9]+
```

`block` 和 `uint` 使用正则记法。其余规则中，`{ }` 表示重复零次或多次，`[ ]` 表示可选项，`|` 分隔候选项，双引号标记字面量。

- `[]` : MessageSequence <br>
  空序列。

- `block` : string <br>
  当前 Agent 的 Block 名。空块返回空序列，来源缺失时求值失败。

- `resource` : string <br>
  消息资源地址。`scope`、`name`、`tag` 各占一个路径段，长度至少为一个字符。`.`、`..` 为保留段名。空白、控制字符、路径分隔符、冒号及表达式分隔符会触发段名解析错误。

- `position` : integer expression <br>
  `Possible values` : N、len、len-N、len+N <br>
  `N` 为零或正整数，`len` 取当前子表达式的序列长度。

example:

```text
@message:margatroid/assistant-soul:dev + compact + compact_saved + recent
```

以下示例设 `a` 依次包含 A、B、C、D，`b` 为空块。

## value[index]

选取单条消息。

- `index` : position · required <br>
  从 0 开始，范围为 `0 ≤ index < len`。越界时求值失败。

返回：长度为 1 的 `MessageSequence`。

example:

```text
a[len-1]
```

结果：D。`a[len]` 和 `b[0]` 均越界。

## value[start:end]

选取连续消息，区间左闭右开。

- `start` : position · required <br>
  起始下标，包含该位置。

- `end` : position · required <br>
  终止下标，在该位置之前停止。

返回：`MessageSequence`。端点分别截到 `[0,len]`，`end ≤ start` 时返回空序列。

example:

```text
a[len-3:len-1]
```

结果：B、C。`a[1:3][len-1]` 取切片的末项 C。`a[len-6:len+1]` 返回整个序列，`b[len-1:len]` 返回空序列。

## left + right

按顺序拼接同一目标的两个表达式或两段已求值的序列。

- `left` : Expression | MessageSequence · required <br>
  前一段消息。

- `right` : Expression | MessageSequence · required <br>
  后一段消息，类型与 `left` 相同。

返回：与操作数同类型，保留重复位置。索引和切片优先于拼接。

example:

```text
(a + a)[len-5:len]
```

结果：D、A、B、C、D。

## 求值限制

- 表达式：最多 16 KiB，深度上限 64，节点上限 1,024。
- 来源：同一来源每次求值只读一次。按切片前的长度统计，去重后合计最多 65,536 条。
- 工作量：读取按来源长度、拼接按结果长度、索引按 1、切片按输入长度计数。单步上限 65,536，累计上限为单步的 16 倍。
- 正文：求值时已加载的消息共用 64 MiB 预算。分页引用可延迟读取，导出 Lua 表另有 64 MiB 预算。

## margatroid.message:from_table

将 Lua 数组转换为绑定当前 Agent 的序列。

Lua -> host

- `rows` : array · required <br>
  从 1 开始的连续 [AgentMessage](#消息对象) 数组，最多 65,536 条。

返回：`MessageSequence`。格式错误时抛出 Lua 错误。

example:

```lua
local rows = margatroid.message:from_table({{type = "user", content = "你好"}})
```

## margatroid.mcl:expression

解析 MCL 文本，创建可复用的读取计划。

Lua -> host

- `text` : string · required <br>
  [MCL 表达式](#文本语法)。

返回：`Expression`。语法错误时抛出 Lua 错误。

example:

```lua
local expr = margatroid.mcl:expression("recent[len-2:len]")
```

## margatroid.mcl:effect

创建推理或工具执行计划。

Lua -> host

- `name` : string · required <br>
  `Possible values` : inference、toolcall <br>
  效果类型。

- `options` : object · optional <br>
  效果参数。

  - `turn` : string · optional <br>
    关联回合 ID，最长 512 字节。省略时独立执行。

  - `tag` : object · optional for inference <br>
    Driver 提供的推理标签。

返回：`Effect`。名称或参数校验失败时抛出 Lua 错误。

example:

```lua
local infer = margatroid.mcl:effect("inference", {tag = {compact = true}})
local tools = margatroid.mcl:effect("toolcall")
```

## Expression:eval

读取当前来源并计算表达式。已取得的序列保留求值时的内容。

Lua -> host

参数：零参数。

返回：`Result<MessageSequence>`。空序列属于成功结果。

example:

```lua
local expr = margatroid.mcl:expression("recent[len-2:len]")
local messages, err = expr:eval():unwrap()
if err then return nil, err end
```

## Expression:slice

给表达式增加切片步骤。

Lua -> host

- `start` : integer · required · nullable <br>
  起点，`nil` 表示序列开头。

- `finish` : integer · required · nullable <br>
  终点，`nil` 表示序列末尾之后的位置。

返回：`Expression`。Lua 方法显式传入两个参数，MCL 文本切片两端填写位置表达式。

example:

```lua
local expr = margatroid.mcl:expression("recent")
local firstTwo = expr:slice(0, 2)
```

## MessageSequence:slice

从已求值的消息序列取左闭右开区间。

Lua -> host

- `start` : integer · required · nullable <br>
  起点，`nil` 取 0。

- `finish` : integer · required · nullable <br>
  终点，`nil` 取序列长度。

返回：`MessageSequence`，与原序列共享消息引用。

example:

```lua
local firstTwo = messages:slice(0, 2)
```

## MessageSequence:len

统计序列中的消息条数。

Lua -> host

参数：零参数。

返回：integer，空序列返回 `0`。

example:

```lua
local count = messages:len()
```

## MessageSequence:empty

检查序列是否为空。

Lua -> host

参数：零参数。

返回：boolean，空序列返回 `true`。

example:

```lua
local empty = messages:empty()
```

## MessageSequence:kind

读取单条消息的类型。示例读取序列首项。

Lua -> host

参数：零参数。

返回：string，取值为 `system`、`user`、`assistant` 或 `tool_call`。

example:

```lua
local kind = messages[0]:kind()
```

## MessageSequence:content

读取单条消息的正文。示例读取序列首项。

Lua -> host

参数：零参数。

返回：string，字段缺失时返回 `nil`。

example:

```lua
local content = messages[0]:content()
```

## MessageSequence:tag

读取单条消息的 Driver 标签。示例读取序列首项。

Lua -> host

参数：零参数。

返回：object，字段缺失时返回 `nil`。

example:

```lua
local tag = messages[0]:tag()
```

## MessageSequence:stop_reason

读取单条 `assistant` 消息的结束原因。

Lua -> host

参数：零参数。

返回：string，取值见 [AgentMessage.assistant](#agentmessageassistant)。字段缺失时返回 `nil`。

example:

```lua
local stop_reason = reply:stop_reason()
```

## MessageSequence:usage

读取单条 `assistant` 消息的用量。

Lua -> host

参数：零参数。

返回：object，字段见 [AgentMessage](reference-websocket.md#agentmessage) 的 `usage`。字段缺失时返回 `nil`。

example:

```lua
local usage = reply:usage()
```

## MessageSequence:has_data

检查整组消息的媒体列表。

Lua -> host

参数：零参数。

返回：boolean，至少一条消息含媒体时返回 `true`。

example:

```lua
local has_data = messages:has_data()
```

## MessageSequence:has_reasoning

检查整组消息的思考文本。

Lua -> host

参数：零参数。

返回：boolean，至少一条消息含思考文本时返回 `true`。

example:

```lua
local has_reasoning = messages:has_reasoning()
```

## MessageSequence:has_tool_calls

检查整组消息的工具请求。

Lua -> host

参数：零参数。

返回：boolean，至少一条助手消息含工具调用时返回 `true`。

example:

```lua
local has_tool_calls = messages:has_tool_calls()
```

## MessageSequence:to_table

按顺序读取消息正文，将序列导出为独立的 Lua 数组。

Lua -> host

参数：零参数。

返回：`Result<table>`。成功值为从 1 开始的数组。导出失败时 `err.kind` 为 `MaterializationFailed`。

example:

```lua
local rows, err = messages:to_table():unwrap()
```

## MessageSequence:run

以当前序列作为输入，执行一个效果或一条效果链。

Lua -> host

- `effect` : Effect · required <br>
  由 `margatroid.mcl:effect` 创建，或由 `>>` 组合。

返回：`Result<MessageSequence>`。

- `inference`：每次执行发起一次推理，返回助手消息。
- `toolcall`：输入为一条 `assistant` 消息。按 `tool_calls` 的顺序返回工具结果，空调用列表返回空序列。

example:

```lua
local infer = margatroid.mcl:effect("inference")
local reply, err = messages:run(infer):unwrap()
if err then return nil, err end
local tools = margatroid.mcl:effect("toolcall")
local results, failure = reply:run(tools):unwrap()
if failure then return nil, failure end
return margatroid.block:append("recent", reply + results)
```

单项工具失败由结果消息的 `failed` 字段表示。执行失败由 `unwrap()` 的第二个返回值报告。已完成的工具操作保留其效果。

## first >> next

按顺序组合效果。前一步的输出作为后一步的输入，最多 256 步。

- `first` : Effect · required <br>
  先执行的效果。

- `next` : Effect · required <br>
  接收前一步输出的效果。

返回：`Effect`。执行时返回最后一步的结果。需要保存中间消息时，分步调用 [MessageSequence:run](#messagesequencerun)。

example:

```lua
local pipe = infer >> tools
local results, err = messages:run(pipe):unwrap()
```

## Result:unwrap

取出求值、执行或导出的结果。

Lua -> host

参数：零参数。

返回：成功时为 `value, nil`，失败时为 `nil, err`。

- `value` : MessageSequence | table · required on success <br>
  `eval()` 和 `run()` 返回消息序列，`to_table()` 返回 Lua 数组。

- `err` : object · required on failure <br>
  失败信息。

  - `stage` : string · required <br>
    `Possible values` : eval、inference、toolcall、to_table <br>
    失败阶段。

  - `kind` : string · required <br>
    错误类别，例如 `InvalidRange`。

  - `message` : string · required <br>
    错误说明。

  - `retryable` : boolean · required <br>
    当前失败步骤的重试建议。

  - `step` : integer · optional <br>
    执行失败的效果序号，从 1 开始。

  - `request_id` : string · optional <br>
    宿主推理请求 ID。

  - `details` : JSON · optional <br>
    对应阶段的错误详情。

example:

```lua
local messages, err = expr:eval():unwrap()
if err then return nil, err end
local rows, export_err = messages:to_table():unwrap()
if export_err then return nil, export_err end
return rows, nil
```
