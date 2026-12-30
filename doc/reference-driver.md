# Lua Driver 参考

## 接口目录

```text
Driver                          - Driver
  资源                          * Driver 资源
  configure                     * configure
  execute                       * execute
margatroid                      - margatroid
  context                       * margatroid.context
  create_agent                  * margatroid:create_agent
  execution                     * Agent:run 与 Block 事务
  agent                         - margatroid.agent
    create                      * margatroid.agent:create
    set_driver_state            * margatroid.agent:set_driver_state
    ready                       * margatroid.agent:ready
    notify                      * margatroid.agent:notify
  task                          - margatroid.task
    return_result               * margatroid.task:return_result
    receive                     * margatroid.task:receive
    send                        * margatroid.task:send
  config                        - margatroid.config
    get                         * margatroid.config:get
    set                         * margatroid.config:set
    delete                      * margatroid.config:delete
  inference                     - margatroid.inference
    set_model                   * margatroid.inference:set_model
  tools                         - margatroid.tools
    import                      * margatroid.tools:import
  block                         - margatroid.block
    create                      * margatroid.block:create
    append                      * margatroid.block:append
    set                         * margatroid.block:set
    insert                      * margatroid.block:insert
    remove                      * margatroid.block:remove
    clear                       * margatroid.block:clear
    take                        * margatroid.block:take
    move                        * margatroid.block:move
    snapshot                    * margatroid.block:snapshot
    snapshots                   * margatroid.block:snapshots
    restore                     * margatroid.block:restore
  turn                          - margatroid.turn
    start                       * margatroid.turn:start
    finish                      * margatroid.turn:finish
HostError                       * HostError
```

[消息构造、MCL 求值与效果](reference-mcl.md#接口目录) · [工具、进程及文件操作](../crates/margatroid/lua_runtime/README.md#接口目录) · [完整 Driver 示例](11-lua-driver.md)

## Agent:run 与 Block 事务

`margatroid:create_agent(options)` 使用与 `margatroid.agent:create` 相同的创建参数，返回带有只读 `address` 和 `run` 的 Agent 句柄。宿主仍核对实际任务、目标和执行实例；句柄不能用来指定任意地址。当前一个任务有多个候选目标时拒绝执行。

独立 Lua VM 和已有 Agent 中的工具可用 `margatroid:current_agent()` 取得当前执行来源的句柄。它不接受地址，不创建 Agent，也不改变宿主绑定；在 Workspace 启动的 Driver 中，请使用 `create_agent` 的返回值。

`margatroid.execution` 下的方法只构造命令。`agent:run(command)` 才向目标队列提交一次，等待并直接返回结果。宿主失败抛出结构化错误，按需使用 `pcall(agent.run, agent, command)` 捕获。参数错误可能在构造时就抛出。

```lua
local agent = margatroid:create_agent(options)
local msg, exc = margatroid.message, margatroid.execution
agent:run(exc.block:create({"recent", "history"}))
local archive = exc.block:transaction()
    :append("history", msg:expression("recent"))
    :clear("recent")

agent:run(exc.snapshot:create())
agent:run(archive)
```

`exc.block:transaction()` 返回可链式添加语句的构造器。`create`、`set`、`append`、`insert`、`remove`、`clear`、`move` 既可单独构造，也可用于事务。消息参数接受已取得的序列，或只引用 Block 的表达式。表达式在执行到该步时求值，可以读到之前的写入。每次提交 1 至 256 条语句，消息参数按序列长度累计不超过 65,536 条。

事务只覆盖当前 Block 索引，失败整体回滚，不返回中间结果。快照独立提交，不随事务撤销。快照与事务之间可以有其他命令；事务也不保护此前生成摘要期间的输入。遇到 `CommitUnknown` 不要自动重放。

其他已支持的命令：`exc.block:take`、`exc.snapshot:create/list/restore`、`exc.driver:ready/set_state/notify`、`exc.config:get/set/delete`、`exc.turn:start/finish`、`exc.inference:set_model`、`exc.tools:import/import_wrapper/set_wrapper`。这些操作不能加入 Block 事务。

迁移期间，下文的旧入口仍可用；旧方法可能直接入队。新求值与物化入口见[消息引用](reference-mcl.md#消息引用)。

## 推理与工具调用

```lua
local exc, msg = margatroid.execution, margatroid.message
local input = msg:expression("compact + compact_saved + recent")
local reply = agent:run(exc.inference:call(input, {turn = turn}))
if reply:has_tool_calls() then
    local results = agent:run(exc.tools:call(reply, {turn = turn}))
    agent:run(exc.block:transaction()
        :append("recent", reply)
        :append("recent", results))
else
    agent:run(exc.block:append("recent", reply))
end
```

`inference:call` 接受消息值、固定引用或表达式，返回单条 Assistant 消息。`tools:call` 要求单条 Assistant 消息、单条引用或单条索引表达式，返回按调用顺序排列的序列。选项表可省略；两者均接受 `turn`，推理还接受 `tag`。

表达式在同一次提交内求值，输入固定并提交请求后即放行队列。调用不会自动将结果追加到 Block。工具业务失败可返回 `failed=true` 的消息；宿主失败抛出错误。不要自动重放工具调用。

## Driver 资源

资源标识 `driver:scope/name:tag` 对应 `$MARGATROID_HOME/agent-drivers/scope/name/tag/`。应用根目录默认为 `~/.margatroid`。

- `main.lua` : Lua <br>
  启动时加载的入口脚本。重启节点后使用新脚本。

- `description.md` : Markdown <br>
  启动工具的用途说明。

- `input.schema.json` : JSON Schema <br>
  定义 `configure` 和 `execute` 接收的启动参数。

- `setting.toml` : TOML <br>
  示例 Driver 用作 `config_path` 的初始配置。后续启动使用节点保存的配置。

- `ui/index.html` : HTML <br>
  示例 Driver 的页面入口。工作台随 `ui_path` 目录内容变化重新加载界面。

example:

```text
driver:local/counter:dev
~/.margatroid/agent-drivers/local/counter/dev/main.lua
```

## configure

配置本次任务的执行时限。

host -> Lua

- `argument` : object · required <br>
  通过 Driver 参数校验的启动参数。

- `binding` : JSON · nullable <br>
  注册工具绑定的数据。通过脚本路径启动时取 `nil`。

返回：object

- `timeout_ms` : integer · required <br>
  执行时限，单位为毫秒。`0` 表示任务运行至主动结束或宿主关闭。

example:

```lua
function configure(argument, binding)
    return {timeout_ms = 0}
end
```

## execute

执行 Driver 主程序。宿主为本阶段重新提供启动参数和绑定数据。

host -> Lua

- `argument` : object · required <br>
  字段由当前 Driver 的 `input.schema.json` 定义。以下为内置 Assistant 的启动参数。

  - `node_name` : string · optional · nullable <br>
    普通节点名。省略或传 `null` 时创建临时节点。

  - `alias` : string · optional · nullable <br>
    工作台显示的别名。

  - `path` : string · optional <br>
    相对于创建者工作目录的已有子目录，默认值为 `.`。

- `binding` : JSON · nullable <br>
  含义同 [configure](#configure) 的 `binding`。

返回：用 [task:return_result](#margatroidtaskreturn_result) 交付启动结果。`execute` 结束时，宿主清理创建任务绑定的 Agent。

example:

```lua
function execute(argument, binding)
    local ctx = margatroid.context
    local agent = margatroid.agent:create({
        node_name = argument.node_name,
        alias = argument.alias,
        project_root = ctx.project_root,
        config_path = ctx.resource_dir .. "/setting.toml",
        ui_path = ctx.resource_dir .. "/ui",
    })
    local ok, err = margatroid.agent:ready()
    if err then error(err.message) end
    margatroid.task:return_result({address = agent.address, task_id = ctx.task_id})
    while true do
        local value = margatroid.task:receive()
        if type(value) == "table" and value.type == "ping" then
            margatroid.agent:notify({type = "pong"})
        end
    end
end
```

该示例使用工作区根目录。通过 [agent.driver.send](reference-websocket.md#agentdriversend) 投递 `{"type":"ping"}`，从 [agent.driver.notify](reference-websocket.md#agentdrivernotify) 接收 `pong`。

## margatroid.context

读取当前执行的上下文快照。

host -> Lua

- `kind` : string · required <br>
  `Possible values` : tool、driver <br>
  执行宿主类型。

- `task_id` : string · required <br>
  当前任务 ID。

- `resource_dir` : string · required <br>
  入口脚本所在目录。

- `project_root` : string · optional <br>
  创建者的工作目录，使用绝对路径。

example:

```lua
local ctx = margatroid.context
local settings = ctx.resource_dir .. "/setting.toml"
```

其他宿主字段见 [margatroid.context](../crates/margatroid/lua_runtime/README.md#margatroidcontext)。

## margatroid.agent:create

创建 Agent 或打开已有普通节点。复用时匹配节点、父节点和 Driver 脚本来源。

Lua -> host

- `options` : object · required <br>
  节点和资源路径。

  - `node_name` : string · optional <br>
    当前工作区内的普通节点名，省略时创建临时节点。

  - `alias` : string · optional <br>
    展示别名。

  - `project_root` : string · required <br>
    创建者工作范围内的绝对目录。Driver 将相对的 `argument.path` 解析成此路径。

  - `config_path` : string · required <br>
    初始 TOML 文件的绝对路径。

  - `ui_path` : string · required <br>
    Driver UI 目录的绝对路径。

返回：object。创建失败时抛出 Lua 错误。

- `address` : string · required <br>
  Agent 的完整节点地址，例如 `/project/counter`。

example:

```lua
local ctx = margatroid.context
local agent = margatroid.agent:create({
    node_name = "counter",
    project_root = ctx.project_root,
    config_path = ctx.resource_dir .. "/setting.toml",
    ui_path = ctx.resource_dir .. "/ui",
})
```

## margatroid.agent:set_driver_state

创建任务发布当前 Agent 的 Driver 状态。客户端从 [agent.res](reference-websocket.md#agentres) 和 [agent.sync](reference-websocket.md#agentsync) 读取 `driver_state`。

Lua -> host

- `state` : table · required · nullable <br>
  整体替换已有状态，传 `nil` 清空。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.agent:set_driver_state({phase = "idle"})
if err then return nil, err end
```

## margatroid.agent:ready

报告初始化完成。Agent 进入 `running` 后开始接受输入。

Lua -> host

参数：零参数。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.agent:ready()
if err then return nil, err end
```

## margatroid.agent:notify

创建任务向界面发送一次性 [agent.driver.notify](reference-websocket.md#agentdrivernotify)。

Lua -> host

- `value` : object · required <br>
  Driver 自定义通知。客户端从 `value` 字段读取内容。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.agent:notify({type = "pong"})
if err then return nil, err end
```

## margatroid.task:return_result

向启动方交付一次调用结果。交付后任务可继续接收输入。

Lua -> host

- `value` : JSON · required <br>
  结果值或 [ToolResult](../crates/margatroid/lua_runtime/README.md#toolresult)。内置 Assistant 返回 `address` 和 `task_id`。

返回：结果交付后继续执行。重复交付时抛出 `AlreadyReturned` 错误。

example:

```lua
margatroid.task:return_result({address = agent.address, task_id = margatroid.context.task_id})
```

## margatroid.task:receive

等待当前任务队列中的下一项输入。

Lua -> host

参数：零参数。

返回：`value, source`。输入关闭或任务取消时抛出 Lua 错误。

- `value` : JSON · required · nullable <br>
  `agent.message.send` 每次交付一条用户消息。`agent.driver.send` 和 `task:send` 每次交付一个值。JSON `null` 映射为 `margatroid.data.null`。

- `source` : TaskReference · nullable <br>
  网络投递时为 `nil`。任务间投递可携带宿主提供的只读来源引用，用于回复原任务。

example:

```lua
local value, source = margatroid.task:receive()
```

## margatroid.task:send

向同一工作区的任务投递一个值。

Lua -> host

- `target` : string | TaskReference · required <br>
  当前来源下的任务 ID 或 [TaskReference](../crates/margatroid/lua_runtime/README.md#taskreference)。

- `value` : JSON · required · nullable <br>
  由目标任务解释的输入值。

- `source` : nil | margatroid.task.self · required <br>
  显式传 `nil` 省略来源，传 `margatroid.task.self` 由宿主附加发送任务的身份。

返回：成功时输入已入队，投递失败时抛出 Lua 错误。

example:

```lua
local value, source = margatroid.task:receive()
if source then
    margatroid.task:send(source, {received = true}, nil)
end
```

## margatroid.config:get

读取当前 Agent 保存的完整配置。

Lua -> host

参数：零参数。

返回：成功时为 `config, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

- `config` : object · required on success <br>
  `setting.toml` 解析后的配置对象。

example:

```lua
local config, err = margatroid.config:get()
if err then return nil, err end
```

## margatroid.config:set

写入持久配置中的一个键。运行时模型由 `inference:set_model` 激活。

Lua -> host

- `path` : string · required <br>
  点分隔的配置键路径，例如 `inference.model`。

- `value` : JSON · required <br>
  可转换为 TOML 的配置值。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.config:set("inference.model", "deepseek")
if err then return nil, err end
```

## margatroid.config:delete

删除指定配置项。

Lua -> host

- `path` : string · required <br>
  点分隔的配置键路径，例如 `inference.model`。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.config:delete("inference.model")
if err then return nil, err end
```

## margatroid.inference:set_model

激活当前 Agent 的模型路由和推理参数。持久配置由 `config:set` 保存。

Lua -> host

- `parameters` : object · required <br>
  推理设置。

  - `model` : string · required <br>
    已配置的路由 ID。

  - `temperature` : number · optional <br>
    采样温度，范围为 0 至 2。

  - `top_p` : number · optional <br>
    核采样概率，范围为 0 至 1。

  - `max_output_tokens` : integer · optional <br>
    输出 token 数上限，取正整数。

  - `stop` : array · optional <br>
    停止字符串列表。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.inference:set_model({model = "deepseek"})
if err then return nil, err end
```

## margatroid.tools:import

按资源地址将工具导入当前 Agent。导入时读取说明和参数定义，调用时加载脚本。Driver 在初始化时导入工具，节点重启后会再次执行该步骤。

Lua -> host

- `address` : string · required <br>
  工具资源地址，格式为 `tool:scope/name:tag`。资源目录为 `$MARGATROID_HOME/tools/scope/name/tag/`，包含 `description.md`、`input.schema.json` 和 `main.lua`。

- `alias` : string · required <br>
  调用时使用的 `tool_name`，格式为 `[A-Za-z_][A-Za-z0-9_-]*`。工具和 wrapper 共用别名空间。

返回：成功时为 `true, nil`，失败时为 `nil, err`。别名占用时返回 `AliasConflict`。

example:

```lua
local ok, err = margatroid.tools:import("tool:local/text-length:dev", "text_length")
if err then return nil, err end
```

[工具编写示例](11-lua-driver.md#给计数器写一个工具) · [执行工具调用](reference-mcl.md#messagesequencerun) · [ToolResult 字段](../crates/margatroid/lua_runtime/README.md#toolresult)

## margatroid.block:create

创建一个或多个 Block。整批一次提交，同名 Block 保留原内容。

Lua -> host

- `names` : string | string[] · required <br>
  单个名称或从 1 开始的连续名称数组。名称匹配 `[A-Za-z_][A-Za-z0-9_-]*`。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.block:create({"history", "compact", "recent"})
if err then return nil, err end
```

## margatroid.block:append

按序追加消息，整组一次提交。

Lua -> host

- `name` : string · required <br>
  当前 Agent 的 Block 名称。

- `messages` : MessageSequence · required <br>
  [求值或构造](reference-mcl.md#接口目录)得到的消息序列。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.block:append("recent", messages)
if err then return nil, err end
```

## margatroid.block:set

整体替换 Block 内容。空序列清空该块。

Lua -> host

- `name` : string · required <br>
  当前 Agent 的 Block 名称。

- `messages` : MessageSequence · required <br>
  [求值或构造](reference-mcl.md#接口目录)得到的消息序列。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.block:set("compact", summary)
if err then return nil, err end
```

## margatroid.block:insert

将消息插入指定位置。

Lua -> host

- `name` : string · required <br>
  当前 Agent 的 Block 名称。

- `index` : integer · required <br>
  从 0 开始的插入位置，等于消息条数时插入末尾。

- `messages` : MessageSequence · required <br>
  [求值或构造](reference-mcl.md#接口目录)得到的消息序列。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.block:insert("recent", 0, messages)
if err then return nil, err end
```

## margatroid.block:remove

按左闭右开区间删除消息，越界时返回 `InvalidRange`。

Lua -> host

- `name` : string · required <br>
  当前 Agent 的 Block 名称。

- `start` : integer · required <br>
  起始下标，从 0 开始。

- `finish` : integer · required <br>
  终点位置，最大值为当前消息条数。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.block:remove("recent", 0, 2)
if err then return nil, err end
```

## margatroid.block:clear

清空消息列表，保留 Block 名称。

Lua -> host

- `name` : string · required <br>
  当前 Agent 的 Block 名称。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.block:clear("recent")
if err then return nil, err end
```

## margatroid.block:take

原子取出并移除 Block 的首条消息。

Lua -> host

- `name` : string · required <br>
  当前 Agent 的 Block 名称。

返回：成功时为 `messages, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

- `messages` : MessageSequence · required on success <br>
  首条消息组成的序列。空块返回空序列。

example:

```lua
local messages, err = margatroid.block:take("recent")
if err then return nil, err end
```

## margatroid.block:move

按原顺序将源 Block 的消息追加到目标末尾，再清空源 Block。两步在同一事务内完成。

Lua -> host

- `from` : string · required <br>
  源 Block 名。

- `to` : string · required <br>
  目标 Block 名。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.block:move("recent", "history")
if err then return nil, err end
```

## margatroid.block:snapshot

为当前 Agent 的全部 Block 创建快照。编号通过 `block:snapshots()` 查询。

Lua -> host

- `name` : string · optional <br>
  快照名称，省略时自动生成。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.block:snapshot("before_compact")
if err then return nil, err end
```

## margatroid.block:snapshots

查询当前时间线和全部快照。

Lua -> host

参数：零参数。

返回：成功时为 `catalog, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

- `catalog` : object · required on success <br>
  目录结构见 [agent.block.snapshots.result](reference-websocket.md#agentblocksnapshotsresult)。

  - `timeline` : object · required <br>
    当前时间线，编号为 0。

  - `snapshots` : array · required <br>
    快照列表。每项含 `snapshot_id`、`name`、`file_name`、`upstream_id`。

example:

```lua
local catalog, err = margatroid.block:snapshots()
if err then return nil, err end
```

## margatroid.block:restore

先归档当前时间线，再把全部 Block 恢复到指定快照。

Lua -> host

- `id` : integer · required <br>
  快照目录中的正整数 `snapshot_id`。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.block:restore(1)
if err then return nil, err end
```

## margatroid.turn:start

取得当前回合，空闲时开启新回合。

Lua -> host

参数：零参数。

返回：成功时为 `turn, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

- `turn` : string · required on success <br>
  回合 ID。通过 [margatroid.mcl:effect](reference-mcl.md#margatroidmcleffect) 的 `turn` 参数关联推理和工具调用。

example:

```lua
local turn, err = margatroid.turn:start()
if err then return nil, err end
```

## margatroid.turn:finish

等待关联推理清理完成，结束指定回合。

Lua -> host

- `turn` : string · required <br>
  `turn:start()` 返回的回合 ID。

返回：成功时为 `true, nil`，失败时为 `nil, err`。`err` 见 [HostError](#hosterror)。

example:

```lua
local ok, err = margatroid.turn:finish(turn)
if err then return nil, err end
```

## HostError

宿主操作失败时返回的错误对象。

- `stage` : string · required <br>
  `Possible values` : host <br>
  宿主调用阶段。

- `kind` : string · required <br>
  错误类别。`InvalidArguments` 表示参数错误，`CommitUnknown` 表示提交结果待确认。

- `message` : string · required <br>
  错误说明。

- `retryable` : boolean · required <br>
  当前操作的重试建议。遇到 `CommitUnknown` 时先核对持久状态。

- `details` : JSON · optional <br>
  错误详情。

example:

```lua
local ok, err = margatroid.block:append("recent", messages)
if err then
    return nil, err
end
return ok, nil
```
