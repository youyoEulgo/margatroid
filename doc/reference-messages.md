# 消息与表达式参考

[English](en/reference-messages.md) · 简体中文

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

单条消息提供 `kind()`、`content()` 等字段方法；序列提供 `len()`、`empty()`、零基索引和半开切片。任意两个消息值或序列相加都得到序列。`to_table()` 直接返回单个对象或数组，不需要 `unwrap()`。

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
Expression                      - message:expression / + / [index] / slice
MessageRef / MessageSequenceRef - exc.message:eval，引用拼接与切片
Message / MessageSequence       - 消息构造器或 exc.message:materialize
Message                         - kind / content / tag / usage / stop_reason
                                  has_data / has_reasoning / has_tool_calls / to_table
MessageSequence                 - len / empty / [index] / slice / to_table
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

[agent.evaluate](reference-websocket.md#agentevaluate) 的 `message.expression` 和 Lua 的 `margatroid.message:expression(text)` 使用同一语法。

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

Lua 中以单条下标结尾的表达式求值得到 `MessageRef`，WebSocket 查询仍返回数组。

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

Lua 求值返回 `MessageSequenceRef`。端点分别截到 `[0,len]`，`end ≤ start` 时返回空序列。

example:

```text
a[len-3:len-1]
```

结果：B、C。`a[1:3][len-1]` 取切片的末项 C。`a[len-6:len+1]` 返回整个序列，`b[len-1:len]` 返回空序列。

## left + right

表达式与表达式相加得到新表达式。引用与引用相加得到序列引用，消息值与消息值相加得到序列。引用拼接最多保留 256 个区间。三种形态不能混合相加；需要时先求值或物化。保持顺序和重复项，索引、切片优先于拼接。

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

## Lua 方法

`msg:expression(text)` 解析上面的语法，语法错误立即抛出。`expr:slice(start, finish)`、序列及序列引用的同名方法都要求两个参数，允许 `nil` 表示相应边界。负数从末尾计数。Lua 消息索引从 0 开始，导出表的数组从 1 开始。

`msg:system`、`msg:user`、`msg:assistant`、`msg:tool_call` 的字段见上面的四种消息对象。`msg:sequence({})` 创建空序列。`kind()` 返回类型，`content()` 和 `tag()` 返回正文和标签，`has_data()`、`has_reasoning()`、`has_tool_calls()` 返回布尔值。`usage()` 和 `stop_reason()` 仅用于 Assistant。缺少可选字段时返回 `nil`。

`agent:run(exc.inference:call(input))` 返回单条 Assistant。`agent:run(exc.tools:call(reply))` 返回按调用顺序排列的工具消息序列，空调用列表得到空序列。检查 `results[i]:to_table().failed` 区分工具业务失败；宿主失败通过 `pcall` 捕获。见[推理与工具调用](reference-driver.md#推理与工具调用)和 [HostError](reference-driver.md#hosterror)。
