# MCL 接口参考

> **版本边界**：本页下方的命令目录对应当前运行版本。以下设计示例描述新版 Margatroid Control Language，不可直接替换当前 Driver 的 `mcl:execute` 调用。参见 [MCL 目标契约](DESIGN.md)、[Lua 宿主](../lua_runtime/DESIGN.md)、[Block](../storage/DESIGN.md) 和[消息资源](../prompt_resource/DESIGN.md)。

## 新版设计：先取得消息，再执行行为

`Message` 是唯一的表达式值，表示有序消息序列。`Expression` 描述如何取得它，`Effect` 描述如何使用它，`Result` 包装一次成功或失败。后三者不是额外的 MCL 值类型。

```lua
local mcl = margatroid.mcl
local ctx = mcl:expression("sys + conversation")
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

`toolcall` 只接受单条 Assistant 消息；没有调用时成功返回空序列。调用结果按输入顺序排列，工具报告的失败属于消息，基础设施失败属于执行错误。结构化错误保留阶段、步骤、类别、说明、可重试性及必要详情。`retryable` 只描述失败步骤。现行协议的 Inject 和 Error 记录不属于新版模型输入，不将其隐式降级为普通消息。

Agent 负责操作队列与关闭排空，宿主负责受理和操作审计。Web 消息入口不应假定 Driver 的内部 Block 名称。资源、调用配置及工具包装器由宿主管理，不扩展 MCL 值域。新数据契约不触发原数据库的自动转换。

## 现行命令接口

MCL为Agent提供消息操作、资源导入、设置、推理和工具调用。Driver、工具宿主与WebSocket入口提交同一条指令文本及JSON参数，由目标Agent的MCL队列执行。本页集中列出完整命令目录、参数与结果。

## 调用约定

- 每次调用提交一条指令，命令关键字使用大写，EFFECT名称使用本文列出的小写拼写。
- 文本中的每个 `?` 按出现顺序绑定arguments数组的一项；arguments长度与问号数量一致。
- `string` 为UTF-8文本，`integer`为整数，`object`为字符串键对象，`array<T>`为有序数组。
- `required`表示必填，`optional`表示可选；JSON空值使用null，Lua传参使用 `margatroid.data.null`。
- 指令作用于调用中显式指定的目标Agent。来源携带真实实体、地址与执行实例，执行入口核对Workspace归属和目标状态。
- 标识符首字符为ASCII字母或下划线，后续支持ASCII字母、数字、下划线和短横线。

Lua调用：

```lua
local result = margatroid.mcl:execute(agent.address, "CONFIG GET", {})
```

WebSocket调用：

```json
{
  "type": "mcl.execute",
  "id": "config-1",
  "message": {"address": "/demo/assistant", "command": "CONFIG GET", "arguments": []}
}
```

Rust调用使用 `MclInstruction {text, arguments}` 与 `MclCommand`。完整装配见 [MCL集成测试](../compose/tests/mcl_commands.rs)。

## 接口目录

`-`表示分组，`*`表示命令。左侧为短名，右侧为完整名称。

```text
IMPORT                            - IMPORT
  MESSAGE                         * IMPORT MESSAGE
  TOOL                            * IMPORT TOOL
  SANDBOX                         * IMPORT SANDBOX
CREATE                            - CREATE
  BLOCK                           * CREATE BLOCK
  TEMP BLOCK                      * CREATE TEMP BLOCK
GET                               * GET
INJECT                            * INJECT
CONFIG                            - CONFIG
  GET                             * CONFIG GET
  SET                             * CONFIG SET
  DELETE                          * CONFIG DELETE
EFFECT                            - EFFECT
  model_set                       * EFFECT model_set
  inference                       * EFFECT inference
  tool_call                       * EFFECT tool_call
  sandbox_use                     * EFFECT sandbox_use
  history_append                  * EFFECT history_append
  block_snapshot                  * EFFECT block_snapshot
  block_snapshots                 * EFFECT block_snapshots
  block_restore                   * EFFECT block_restore
  start_turn                      * EFFECT start_turn
  finish_turn                     * EFFECT finish_turn
  ready                           * EFFECT ready
  wake                            * EFFECT wake
```

## 结果表示

各命令的返回值在下文使用领域结果名，三个调用边界分别按以下方式表达。

| 领域结果 | Rust `MclValue` 序列化 | Lua注入返回值 | WebSocket成功响应的data |
| --- | --- | --- | --- |
| Unit | `"Unit"` | `{}`空对象 | 省略data |
| Turn | `{"Turn":"turn-id"}` | `{Turn="turn-id"}` | `{"kind":"turn","value":"turn-id"}` |
| 消息数组 | `{"Array":{"Message":[]}}` | `{Array={Message={...}}}` | `{"kind":"messages","value":[]}` |
| Config | `{"Config":{...}}` | `{Config={...}}` | `{"kind":"config","value":{...}}` |
| Import | `{"Import":{"kind":"Tool","alias":"read"}}` | `{Import={kind="Tool",alias="read"}}` | `{"kind":"import","value":{"kind":"Tool","alias":"read"}}` |
| Inference | `{"Inference":{"message":{},"stop_reason":"completed"}}` | `{Inference={message={...},stop_reason="completed"}}` | `{"kind":"inference","value":{"message":{},"stop_reason":"completed"}}` |
| BlockSnapshots | `{"BlockSnapshots":{...}}` | `{BlockSnapshots={...}}` | `{"kind":"block_snapshots","value":{...}}` |

MCL业务错误在Lua边界以 `{Error={type="error",message=string,request_id=string}}` 交付，Rust结果由 `MclValue::Error` 表示；网络入口转换为 `success=false` 与对应error载荷。宿主传输及执行取消可沿各入口错误通道交付。

推理领域错误使用Inference结果中的error消息，工具单项错误使用failed工具结果。调用方按结果类型处理业务成功与失败。

## 消息来源与选择器

消息表达式按逗号顺序组合提示词alias和Block字段，例如 `soul, session.conversation, entry.pending[0]`。EFFECT中的表达式使用一对圆括号：`(soul, session.conversation)`。

| 形式 | 作用 |
| --- | --- |
| `block.field` | 选择完整字段数组 |
| `block.field[index]` | 读取时选择单项，返回数组；注入时选择插入位置 |
| `block.field[start,end]` | 选择同号且有序的范围 |

读取索引从0开始，负索引从末尾计数，`-1`为最后一项。对长度为N的数组，非负范围 `[a,b]` 选择零起始位置 `[a,b)`；负范围 `[a,b]` 选择位置 `[N+1+a,N+1+b)`，对应负索引的左开右闭范围。例：五项数组的 `[1,3]` 选择第2、3项，`[-3,-1]` 选择倒数第2项和最后一项。

单索引注入把消息插到非负索引元素之前，或负索引元素之后。`[0]`插到开头，`[-1]`追加到末尾。空字段读取 `[0]` 返回空数组；超出可选范围返回InvalidRange。

完整内部消息对象包括system、user、assistant、tool_call、error、inject和tag；所有类型支持Driver自定义的可选对象tag。inject仅包装system/user/assistant/tool_call四种基础消息，推理前按顺序展开；纯tag和error保留在历史与展示侧，实际推理内容剥离标签。用户与工具图片使用 `data` 数组；工具调用参数在内部消息中使用JSON字符串。格式示例见 [协议消息定义](../protocol/README.md)。

所有消息还支持可选的extension对象。历史与Block按原值保存；推理脱壳保留基础消息自己的extension，容器扩展仅属于容器。通用转换携带该不透明对象，具体厂商请求当前保持原格式。推理结果提供extension时，MCL将其附到assistant消息；会话扩展字符串由推理层按Agent实例提交，消息结果只包含消息级扩展。

## IMPORT MESSAGE

登记提示词资源alias，供GET、INJECT和推理表达式读取。

调用：

```text
IMPORT MESSAGE prompt:scope/name:tag AS alias
```

参数：

- `locator` : string · required <br>
  完整prompt资源标识，类型、scope、name、tag均显式提供。

- `alias` : identifier · required <br>
  当前目标Agent中的提示词别名。

返回：Import，kind为Message。

资源解析取得prompt.toml入口，提示词领域校验并登记规范路径。后续表达式按实际路径读取提示词并形成消息。alias在目标Agent的提示词、工具和沙箱之间共享命名空间。

example:

```text
IMPORT MESSAGE prompt:margatroid/assistant-soul:dev AS soul
```

```json
[]
```

## IMPORT TOOL

从三文件工具资源加载定义并登记alias。

调用：

```text
IMPORT TOOL tool:scope/name:tag AS alias
```

参数：

- `locator` : string · required <br>
  完整tool资源标识，入口为main.lua。

- `alias` : identifier · required <br>
  当前目标Agent中的工具别名。

返回：Import，kind为Tool。

加载器读取同目录 `description.md`、`input.schema.json` 和 `main.lua`。集合保存描述值、Schema对象与规范脚本路径。实际工具调用按登记的Schema校验参数，并读取该脚本执行。

example:

```text
IMPORT TOOL tool:margatroid/task-list:dev AS task_list
```

```json
[]
```

## IMPORT SANDBOX

登记沙箱启动脚本alias，供sandbox_use选择。

调用：

```text
IMPORT SANDBOX sandbox:scope/name:tag AS alias
```

参数：

- `locator` : string · required <br>
  完整sandbox资源标识，入口为main.sh。

- `alias` : identifier · required <br>
  当前目标Agent中的沙箱别名。

返回：Import，kind为Sandbox。导入时校验UTF-8脚本，工具执行时通过 `/bin/sh` 调用登记入口，将原始worker命令按参数数组传入。策略文件由该脚本自行管理。

example:

```text
IMPORT SANDBOX sandbox:margatroid/workspace-write:dev AS workspace_write
```

```json
[]
```

## CREATE BLOCK

创建或打开持久消息Block。已有Block按已登记字段打开并保留内容。

调用：

```text
CREATE BLOCK block (field, other_field)
```

参数：

- `block` : identifier · required <br>
  当前Agent内的Block名称。

- `fields` : array<identifier> · required <br>
  圆括号内以逗号分隔的字段名称，至少一项且名称唯一；每个字段保存消息数组。

返回：Unit。持久timeline与快照由Agent存储管理。

example:

```text
CREATE BLOCK session (conversation)
```

```json
[]
```

## CREATE TEMP BLOCK

创建当前Agent运行实例所属的内存消息Block。

调用：

```text
CREATE TEMP BLOCK block (field, other_field)
```

参数与CREATE BLOCK相同。TEMP身份由目标Agent.instance和Block名称共同确定，正文及快照驻留内存，实例收口时释放。

返回：Unit。

example:

```text
CREATE TEMP BLOCK msg (instructions, compact_context, compact_prompt)
```

```json
[]
```

## GET

按来源顺序读取并拼接消息数组。

调用：

```text
GET source, other_source
```

参数：

- `sources` : message expression · required <br>
  提示词alias与Block选择器的有序组合。

返回：消息数组。单项选择同样返回Array.Message。

example:

```text
GET soul, session.conversation[-2,-1]
```

```json
[]
```

## INJECT

把消息来源写入目标Block字段。

调用：

```text
INJECT expression TO block.field
INJECT ? TO block.field[index]
INJECT [] TO block.field[start,end]
```

参数：

- `source` : message expression | `?` | `[]` · required <br>
  表达式读取提示词及Block，问号从arguments读取完整消息数组，空数组表示空来源。

- `target` : selector · required <br>
  无索引时替换完整字段；单索引时插入；范围选择时替换所选消息。

- `arguments[0]` : array<AgentMessage> · required for `?` <br>
  完整消息数组；arguments仅在问号形式携带这一项。

返回：Unit。空来源替换完整字段用于清空，替换范围用于删除所选消息。

example:

```text
INJECT ? TO session.conversation[-1]
```

```json
[[{"type":"user","content":"你好"}]]
```

```text
INJECT [] TO entry.pending[0,1]
```

```json
[]
```

## CONFIG GET

读取目标Agent完整setting.toml配置。

调用：

```text
CONFIG GET
```

参数：零参数。

返回：Config，包含TOML对应的对象与值。

example arguments:

```json
[]
```

## CONFIG SET

按点分键路径写入目标Agent的持久设置。

调用：

```text
CONFIG SET ? ?
```

参数：

- `arguments[0]` : string · required <br>
  点分路径，各段使用合法标识符，例如compaction.threshold。

- `arguments[1]` : TOML-compatible Value · required <br>
  标量、数组或对象；键已存在时整体替换该值，缺失时建立相应对象路径。

返回：Unit。设置文件写入成功后交付完成。

example arguments:

```json
["compaction.threshold", 0.8]
```

CONFIG设置保存配置文件内容；模型激活使用EFFECT model_set，其他运行效果通过对应EFFECT执行。

## CONFIG DELETE

删除目标Agent设置中的指定键。

调用：

```text
CONFIG DELETE ?
```

参数：

- `arguments[0]` : string · required <br>
  点分设置路径。

返回：Unit。已存在键删除后提交设置文件；具体路径与类型校验见Storage。

example arguments:

```json
["compaction.threshold"]
```

## EFFECT model_set

设置目标Agent本次运行使用的模型路由和推理参数。

调用：

```text
EFFECT model_set ?
```

参数：

- `arguments[0]` : InferenceParameters · required <br>
  完整参数对象，字段如下。

  - `model` : string · required <br>
    models.toml中的路由id，按完整字符串精确查找。

  - `temperature` : number · optional · nullable <br>
    有限数值，范围0至2。

  - `top_p` : number · optional · nullable <br>
    有限数值，范围0至1。

  - `max_output_tokens` : integer · optional · nullable <br>
    正整数输出上限。

  - `stop` : array<string> · optional <br>
    默认空数组，最多128项，每项最多4096字节。

返回：Unit。模型公共状态由领域观察绑定发布；通过 [`margatroid.agent:info(address)`](../lua_runtime/README.md#margatroidagentinfo) 取得当前激活参数及模型信息。

参数完成校验后，更新或创建AgentInferenceConfig，再发布当前模型投影。目标路由缺失返回EffectFailed，参数错误返回InvalidMessage。

example arguments:

```json
[{"model":"default","temperature":0.2,"max_output_tokens":4096,"top_p":0.9,"stop":[]}]
```

## EFFECT inference

使用目标Agent当前激活的推理配置执行一次完整模型请求。

调用：

```text
EFFECT inference (sources)
EFFECT inference (sources) ?
EFFECT inference (sources) ? ?
EFFECT inference ?
EFFECT inference ? ?
EFFECT inference ? ? ?
```

参数：

- `messages` : message expression | `?` · required <br>
  第一个effect参数。表达式用圆括号包裹；问号对应完整AgentMessage数组。

- `turn` : string · optional <br>
  第二个effect参数，通过问号显式传入。要求非空、包含可见字符、最多512字节且控制字符数为零；带第三tag参数时可传null表示自由调用。

- `tag` : object · optional · nullable <br>
  第三个effect参数，通过问号显式传入。对象字段由Driver定义；null表示本次执行省略标签，消息标签保持在本地执行与历史边界。

返回：Inference，字段为message和stop_reason。完成消息包含正文、reasoning、工具调用及可用usage；具体字段随返回消息类型提供。

省略turn表示自由调用；显式turn要求目标为Running并匹配当前有效回合。目标Agent当前Tools的完整定义固定为本次请求快照。tag由Driver定义对象内容，用于chunk/full及最终assistant/error消息关联；压缩和重试通过纯标签历史消息表达。

example:

```text
EFFECT inference (msg.instructions, session.conversation) ? ?
```

```json
["turn:example", {"token":"inference-1"}]
```

自由调用的压缩示例：

```text
EFFECT inference (msg.instructions, msg.compact_context, msg.compact_prompt) ? ?
```

```json
[null, {"token":"compact-1"}]
```

第一个参数也为问号时，arguments先提供消息数组：

```text
EFFECT inference ? ? ?
```

```json
[[{"type":"user","content":"你好"}], null, {"token":"inference-1"}]
```

## EFFECT tool_call

执行一批已登记工具调用，按输入顺序返回工具消息。

调用：

```text
EFFECT tool_call ?
EFFECT tool_call ? ?
EFFECT tool_call (block.field[index].tool_calls)
EFFECT tool_call (block.field[index].tool_calls) ?
EFFECT tool_call (sources)
```

参数：

- `calls` : array<ToolCall> | expression · required <br>
  问号携带调用数组；tool_calls投影从恰好一条选中消息读取工具调用数组；普通消息表达式交给调用提取器解释。

  - `id` : string · required <br>
    本项工具调用ID。

  - `tool_name` : string · required <br>
    目标Agent工具集合中的alias。

  - `arguments` : string · required <br>
    JSON对象编码的工具参数。

- `turn` : string · optional <br>
  第二个effect参数，通过问号传入有效回合ID，要求与目标当前Running回合匹配。省略表示自由调用。

返回：消息数组，每项为type=tool_call，保留tool_call_id、tool_name、content及failed，图片结果通过data交付。单项参数、alias或执行错误作为该项failed消息交付。

批次受理后，各项并发等待原工具回复；工具return_result完成对应回复，任务可继续提供后台交互。输入为空数组时返回空消息数组。

example:

```text
EFFECT tool_call ? ?
```

```json
[[{"id":"read-1","tool_name":"read_file","arguments":"{\"path\":\"README.md\"}"}], "turn:example"]
```

## EFFECT sandbox_use

选择目标Agent后续工具调用使用的沙箱alias。

调用：

```text
EFFECT sandbox_use ?
```

参数：

- `arguments[0]` : array<string> · required <br>
  零项或一项。单项选择已导入沙箱，空数组清空当前选择。

返回：Unit。实际工具执行调用所选启动脚本；空选择直接启动worker。

example arguments:

```json
[["workspace_write"]]
```

清空选择：

```json
[[]]
```

## EFFECT history_append

将完整消息追加到目标Agent历史并取得真实历史序号。

调用：

```text
EFFECT history_append ?
EFFECT history_append (sources)
```

参数：

- `messages` : array<AgentMessage> | message expression · required <br>
  完整消息数组或圆括号消息来源表达式。问号形式由arguments首项提供数组。

返回：消息数组，各项带实际历史sequence。消息与MCL审计共用递增历史序号，turn关联采用本条命令受理时的回合上下文。

example arguments:

```json
[[{"type":"assistant","content":"完成","stop_reason":"completed"}]]
```

上下文写入使用INJECT；历史追加与Block内容分别管理。

## EFFECT block_snapshot

为指定Block创建业务快照，后续读写继续使用原Block名称。

调用：

```text
EFFECT block_snapshot ?
```

参数：

- `arguments[0]` : string · required <br>
  合法Block名称。

返回：Unit。持久Block复制timeline文件；TEMP Block创建当前实例的内存快照。

example arguments:

```json
["session"]
```

## EFFECT block_snapshots

读取指定Block当前timeline与快照映射。

调用：

```text
EFFECT block_snapshots ?
```

参数：

- `arguments[0]` : string · required <br>
  合法Block名称。

返回：BlockSnapshots，结构如下。

- `timeline` : object · required <br>
  当前工作timeline。

  - `file_name` : string · required · nullable <br>
    持久文件名；TEMP为null。

  - `fields_json` : object · required <br>
    字段与存储映射。

  - `upstream_id` : integer · required · nullable <br>
    当前timeline的上游快照ID；根来源为null。

- `snapshots` : array<object> · required <br>
  按snapshot_id升序排列的当前Block快照。

  - `snapshot_id` : integer · required <br>
    所属Block内的正整数快照ID。

  - `file_name` : string · required · nullable <br>
    持久快照文件名；TEMP为null。

  - `fields_json` : object · required <br>
    快照字段映射。

  - `upstream_id` : integer · required · nullable <br>
    快照上游ID，根快照为null。

example arguments:

```json
["session"]
```

## EFFECT block_restore

先归档当前timeline，再恢复所选Block的目标快照。

调用：

```text
EFFECT block_restore ? ?
```

参数：

- `arguments[0]` : string · required <br>
  合法Block名称。

- `arguments[1]` : integer · required <br>
  所属Block内的正整数snapshot_id。

返回：Unit。恢复范围为该Block的正文与字段，Driver执行状态、设置、消息历史和工具资源继续沿各自生命周期管理。

example arguments:

```json
["session", 1]
```

## EFFECT start_turn

在Running Agent上取得或创建当前回合。

调用：

```text
EFFECT start_turn
```

参数：零参数。

返回：Turn，包含实际回合ID。已有有效turn时返回相同ID；新回合分配唯一ID。推理与工具通过显式turn参数关联该回合。

example arguments:

```json
[]
```

## EFFECT finish_turn

完成当前回合，并等待关联推理的真实收口。

调用：

```text
EFFECT finish_turn
```

参数：零参数。

返回：Unit。调用先取得本条命令关联的当前推理句柄，等待该句柄wait_finished，再完成回合状态转换并释放匹配的已结束推理句柄。中止后已清空的回合可完成收口。

example arguments:

```json
[]
```

## EFFECT ready

将目标Agent从Starting切换为Running，并完成其ready通知。

调用：

```text
EFFECT ready
```

参数：零参数。

返回：Unit。Driver在初始化所需资源与配置完成后调用，Agent状态变化沿领域观察入口发布。

example arguments:

```json
[]
```

## EFFECT wake

唤醒目标Agent的业务wake槽位。

调用：

```text
EFFECT wake
```

参数：零参数。

返回：Unit。等待该槽位的 `margatroid:wait(address)` 随后恢复。独立Driver VM的实例通知由LuaRuntime的对应宿主接口管理。

example arguments:

```json
[]
```

## 执行与错误处理

目标队列按FIFO受理命令。CONFIG、Block、IMPORT及普通状态效果持有执行锁至操作与审计结束；inference、tool_call和finish_turn在异步等待期间允许后续命令分派。Agent关闭时，队列停止受理并请求取消，调用方通过AgentQueue::drain等待已受理执行与回复完成。

常见错误类别：

- `ParseFailed`：命令语法、标识符或参数形状错误。
- `ArgumentMismatch`：问号数量或显式效果参数错误。
- `InvalidRange`：消息索引或范围超出字段边界。
- `ConfigPathInvalid`、`ConfigTypeMismatch`：设置路径或TOML值错误。
- `AliasConflict`、`AliasMissing`：别名登记冲突或读取目标缺失。
- `EffectFailed`：对应领域效果受理失败。
- `StorageFailed`、`CommitUnknown`、`CleanupFailed`：存储、提交确认或资源收口故障。

## 源码与接入

- [解析器及World队列接口](core/src/lib.rs)、[类型与结果](core/src/types.rs)、[事件](core/src/events.rs)
- [效果与领域调用](plugin/src/handler.rs)、[安装和调度](plugin/src/lib.rs)
- [消息选择器与边界](../storage/core/src/lib.rs)、[Block快照](../storage/core/src/blocks.rs)
- [语法测试](core/tests/syntax.rs)、[完整调用测试](../compose/tests/mcl_commands.rs)
- [Rust核心接入](core/README.md)、[插件接入](plugin/README.md)、[实现设计](DESIGN.md)
