# Lua Runtime：margatroid 注入接口参考

Lua工具worker与独立Driver VM通过全局对象 `margatroid` 调用宿主能力。本页按接口目录列出当前实现的调用形式、参数与返回值。

## 接口目录

`-`表示分组，`*`表示属性或方法；左侧为短名，右侧为完整名称。

```text
margatroid                         - margatroid
  context                          * margatroid.context
  log                              * margatroid:log
  wait                             * margatroid:wait
  wait_any                         * margatroid:wait_any
  time                             - margatroid.time
    sleep                          * margatroid.time:sleep
  files                            - margatroid.files
    read                           * margatroid.files:read
    write                          * margatroid.files:write
    list                           * margatroid.files:list
    info                           * margatroid.files:info
    create_directory               * margatroid.files:create_directory
    matches                        * margatroid.files:matches
  data                             - margatroid.data
    null                           * margatroid.data.null
    encode                         * margatroid.data:encode
    decode                         * margatroid.data:decode
    image_prepare                  * margatroid.data:image_prepare
  text                             - margatroid.text
    search                         * margatroid.text:search
  process                          - margatroid.process
    start                          * margatroid.process:start
  http                             - margatroid.http
    request                        * margatroid.http:request
  mcl                              - margatroid.mcl
    expression                     * margatroid.mcl:expression
    effect                         * margatroid.mcl:effect
  message                          - margatroid.message
    from_table                     * margatroid.message:from_table
  block                            - margatroid.block
    create                         * margatroid.block:create
    append                         * margatroid.block:append
    set                            * margatroid.block:set
    snapshot                       * margatroid.block:snapshot
    snapshots                      * margatroid.block:snapshots
    restore                        * margatroid.block:restore
    take                           * margatroid.block:take
    insert                         * margatroid.block:insert
    clear                          * margatroid.block:clear
    move                           * margatroid.block:move
    remove                         * margatroid.block:remove
  config                           - margatroid.config
    get                            * margatroid.config:get
    set                            * margatroid.config:set
    delete                         * margatroid.config:delete
  inference                        - margatroid.inference
    set_model                      * margatroid.inference:set_model
  turn                             - margatroid.turn
    start                          * margatroid.turn:start
    finish                         * margatroid.turn:finish
  agent                            - margatroid.agent
    ready                          * margatroid.agent:ready
    set_driver_state               * margatroid.agent:set_driver_state
    notify                         * margatroid.agent:notify
    info                           * margatroid.agent:info
    create                         * margatroid.agent:create
    stop                           * margatroid.agent:stop
    data_dir                       * margatroid.agent:data_dir
    creator                        * margatroid.agent:creator
    get_data                       * margatroid.agent:get_data
    list_data                      * margatroid.agent:list_data
    set_data                       * margatroid.agent:set_data
    delete_data                    * margatroid.agent:delete_data
  workspace                        - margatroid.workspace
    agents                         * margatroid.workspace:agents
  tools                            - margatroid.tools
    import                         * margatroid.tools:import
    import_wrapper                 * margatroid.tools:import_wrapper
    set_wrapper                    * margatroid.tools:set_wrapper
    register                       * margatroid.tools:register
  task                             - margatroid.task
    return_result                  * margatroid.task:return_result
    append_output                  * margatroid.task:append_output
    replace_output                 * margatroid.task:replace_output
    read_output                    * margatroid.task:read_output
    send                           * margatroid.task:send
    receive                        * margatroid.task:receive
    self                           * margatroid.task.self
    wait_closed                    * margatroid.task:wait_closed
    list                           * margatroid.task:list
    finish                         * margatroid.task:finish
Process                            - Process
  write                            * process:write
  read                             * process:read
  read_stderr                      * process:read_stderr
  wait                             * process:wait
  close                            * process:close
```

## 程序阶段

`configure(argument, binding)` 和 `execute(argument, binding)` 的实参来源如下：

- `argument` 是调用方为**这一次调用**提交的参数。工具请求和工具调用记录使用字段 `arguments`。
- `binding` 是注册者通过 `tools:register` 为**这个工具**绑定的上下文参数。宿主原样传入注册值。省略绑定、静态路径调用和独立 VM 均传入 `nil`。工具信息查询会显示 `binding`，仅适合存放公开数据。
- `margatroid` 提供宿主能力，`margatroid.context` 只提供宿主执行信息。当前任务 ID 取 `margatroid.context.task_id`。`binding.task_id` 的含义由注册者约定。`lifetime` 单独指定注册失效时间。

宿主仅通过入口实参传递调用参数和注册绑定。`arguments` 和 `binding` 独立于 Lua 全局和宿主快照。两个阶段各自获得新的 Lua 副本，`configure` 中的修改仅作用于本阶段的副本。注册记录和 `execute` 的参数保留原值。

```lua
function configure(argument, binding)
    return {timeout_ms = 30000}
end

function execute(argument, binding)
    local content = margatroid.files:read(argument.path)
    margatroid.task:return_result(content)
    margatroid.task:finish(margatroid.context.task_id)
end
```

加载与configure阶段使用Lua纯计算、`margatroid.context`和`margatroid.data.null`；execute阶段使用本次宿主实际安装的全部方法。

`configure` 返回 `{timeout_ms: integer}`：正整数为执行阶段存活毫秒数，0为持续存活至显式结束或自然退出。工具worker和独立VM都在配置确认后开放执行回调，沿用同一Lua状态。

## margatroid.context

当前执行的独立上下文快照。

`context.platform` 包含编译目标的 `os`、`arch`、`family` 和路径分隔符 `separator`，Driver 和工具在 `configure` 与 `execute` 中均可读取。Windows 示例为 `windows`、`x86_64`、`windows`、`\`；Apple Silicon Mac 示例为 `macos`、`aarch64`、`unix`、`/`。修改 Lua 副本只影响该副本。

```lua
local ctx = margatroid.context
local entry = ctx.resource_dir .. ctx.platform.separator .. "main.lua"
```

读取：

```lua
local context = margatroid.context
```

返回：object

共同字段：

- `kind` : `"tool"` 或 `"driver"` · required <br>
  当前执行宿主类型

- `task_id` : `string` · required <br>
  工具任务ID或独立VM启动ID

- `resource_dir` : `string` · required <br>
  当前脚本所在资源目录

- `project_root` : `string` · optional <br>
  当前实际工作目录


工具worker补充字段：

- `call_id` : `string` · required <br>
  原始工具调用ID

- `alias` : `string` · required <br>
  实际调用的工具别名

- `agent_address` : `string` · optional <br>
  以Agent为宿主时的地址

- `agent_info` : `{name: string, address: string}` · optional <br>
  以Agent为宿主时的身份快照

- `workspace` : `Object` · optional <br>
  有Workspace能力时的工作区信息，含 `address`、`alias`、`project_root`

- `turn` : `string` · optional <br>
  本次显式关联的回合

- `owner_agent` : `string` · optional <br>
  动态工具所属任务的Agent地址

- `owner_task_id` : `string` · optional <br>
  动态工具所属任务ID


独立VM额外提供 `task_address: string`，取自实际执行来源地址；`resource_dir` 取自 `LuaProgram.origin` 的父目录。其余字段来自装配方提供的 `execution_context` 或 `agent_info`，具体能力按该VM安装的回调提供。

通过当前资源目录可以显式引用自己的脚本和定义文件：

```lua
local script = margatroid.context.resource_dir .. "/main.lua"
```

## margatroid:log

记录日志并等待提交或宿主诊断完成。

Lua -> host

调用：

```lua
margatroid:log(level, message, details)
```

参数：

- `level` : string · required <br>
  `Possible values` : debug、info、warn、error。日志级别。

- `message` : string · required <br>
  日志正文。

- `details` : object · optional <br>
  结构化详情，空 `{}` 按对象处理。

返回：

`()`。

绑定Agent的记录进入对应Agent存储和提交探针，其余来源使用tracing。来源、执行阶段和脚本位置由宿主补充。

## margatroid:wait

等待同一 Workspace内目标Agent的唤醒通知。

Lua -> host

调用：

```lua
local value = margatroid:wait(address)
```

参数：

- `address` : string · required <br>
  目标Agent绝对节点地址。

返回：

JSON null。

执行取消或目标关闭进入Lua错误路径。

## margatroid:wait_any

并发等待具名操作，返回首个完成项。

Lua -> host

调用：

```lua
local name, value = margatroid:wait_any(operations)
```

参数：

- `operations` : object<function> · required <br>
  至少一项，键为名称、值为零参数Lua函数。

返回：

- `name` : string · required <br>
  完成项的名称。

- `value` : any · required <br>
  该函数返回的单个Lua结果。


其余等待Future释放，首个完成项的错误沿Lua错误传播。

example:

```lua
local source, value = margatroid:wait_any({
    output = function() return process:read() end,
    input = function() return margatroid.task:receive() end,
})
```

## margatroid.time:sleep

Driver 和工具在 `execute` 中按毫秒异步等待，使用宿主单调时钟，不启动子进程。

```lua
margatroid.time:sleep(5000)
```

只接受一个非负 Lua 整数，成功时无返回值。参数无效或超出时钟范围时抛出错误。
执行取消或 `wait_any` 的其他操作先完成时，等待随调用一起释放。

## margatroid.files:read

读取文件完整原始内容。

Windows 文件操作支持 `/`、`\` 和混合分隔符，包括 `resolved_path` 返回的 `\\?\` 盘符与 UNC 路径。Unix 路径仍保留原始字节。

Lua -> host

调用：

```lua
local content = margatroid.files:read(path)
```

参数：

- `path` : bytes · required <br>
  文件或目录路径；相对路径基于本次project_root，绝对路径使用原路径。

返回：

bytes，文件内容。

## margatroid.files:write

创建或覆盖文件。

Lua -> host

调用：

```lua
margatroid.files:write(path, content)
```

参数：

- `path` : bytes · required <br>
  文件或目录路径；相对路径基于本次project_root，绝对路径使用原路径。

- `content` : bytes · required <br>
  完整写入内容。

返回：

`()`。

文件操作受当前执行环境和沙箱约束，父目录由create_directory准备。

## margatroid.files:list

列出目录的直接子项，按名称排序。

Lua -> host

调用：

```lua
local entries = margatroid.files:list(path)
```

参数：

- `path` : bytes · required <br>
  文件或目录路径；相对路径基于本次project_root，绝对路径使用原路径。

返回：

array<FileEntry>。字段见 [FileEntry](#fileentry)。

## margatroid.files:info

读取查询项的 metadata 与可解析真实路径。路径不存在时错误包含 `files_info: NotFound`，不依赖系统语言。

Lua -> host

调用：

```lua
local info = margatroid.files:info(path)
```

参数：

- `path` : bytes · required <br>
  文件或目录路径；相对路径基于本次project_root，绝对路径使用原路径。

返回：

object，字段见 [FileInfo](#fileinfo)。

## margatroid.files:create_directory

创建目录，已有目录视为成功。

Lua -> host

调用：

```lua
margatroid.files:create_directory(path, recursive)
```

参数：

- `path` : bytes · required <br>
  文件或目录路径；相对路径基于本次project_root，绝对路径使用原路径。

- `recursive` : boolean · required <br>
  true递归创建父目录，false创建当前一级目录。

返回：

`()`。

## margatroid.files:matches

对路径字符串执行glob匹配。

Lua -> host

调用：

```lua
local matched = margatroid.files:matches(path, pattern)
```

参数：

- `path` : bytes · required <br>
  待匹配路径。

- `pattern` : string · required <br>
  globset模式；反斜杠用于glob转义，`!`按字面字符处理。

返回：

boolean。

路径位于工作目录内时，以工作目录相对路径匹配；包含 `/` 的模式按路径匹配，其余模式按文件名匹配。

## margatroid.data.null

JSON null哨兵，可在加载、configure及execute阶段读取。

读取：

```lua
local null = margatroid.data.null
```

返回：JSON null值。

example:

```lua
local text = margatroid.data:encode("json", {
    turn = margatroid.data.null,
    tag = {token = "summary-1"},
})
```

## margatroid.data:encode

将值编码为指定格式。

Lua -> host

调用：

```lua
local content = margatroid.data:encode(format, value)
```

参数：

- `format` : string · required <br>
  `Possible values` : json、yaml、toml、base64。

- `value` : Value | bytes · required <br>
  JSON、YAML、TOML接收结构化值；base64接收原始字节。

返回：

bytes。JSON、YAML、TOML返回编码文本，base64返回标准Base64文本。

TOML根值要求对象。对象键为字符串，数组键为从1开始的连续整数，数值要求有限。

## margatroid.data:decode

解析编码内容并保留对象、数组和null身份。

Lua -> host

调用：

```lua
local value = margatroid.data:decode(format, content)
```

参数：

- `format` : string · required <br>
  `Possible values` : json、yaml、toml、base64。

- `content` : bytes · required <br>
  待解析内容。JSON、YAML、TOML按UTF-8解析。

返回：

JSON、YAML、TOML返回Value；base64返回原始bytes。

TOML日期时间转换为字符串，YAML按单文档和字符串对象键解析。普通Lua空表 `{}` 在通用值桥接中视为数组；显式空对象可用 `margatroid.data:decode("json", "{}")` 创建。日志details这类对象专用参数将普通空表视为对象。

## margatroid.data:image_prepare

生成等比缩小的图片预览，动画使用首帧。

Lua -> host

调用：

```lua
local preview = margatroid.data:image_prepare(content, options)
```

参数：

- `content` : bytes · required <br>
  PNG、JPEG、GIF或WebP原始图片。

- `options` : object · optional <br>
  预览设置，字段见 [ImageOptions](#imageoptions)。

返回：

object，字段见 [ImagePreview](#imagepreview)。

图片含透明像素时采用 WebP 的 lossless 模式，其余图片采用 JPEG。编码器按最长边和目标体积调整质量与尺寸，小图以原尺寸为上限。

## margatroid.text:search

按顺序返回全部正则匹配项。

Lua -> host

调用：

```lua
local matches = margatroid.text:search(pattern, content)
```

参数：

- `pattern` : string · required <br>
  Rust regex字节模式。

- `content` : bytes · required <br>
  待搜索内容。

返回：

array<TextMatch>，每项包含start和end，字段见 [TextMatch](#textmatch)。

偏移从0开始、以字节计，end为排他界。Lua字符串截取时转换为相应的1起始下标。

## margatroid.process:start

按实际路径启动本次执行拥有的进程，建立stdin、stdout与stderr管道。

Lua -> host

调用：

```lua
local process = margatroid.process:start(program, arguments)
```

参数：

- `program` : string · required <br>
  可执行程序的绝对路径或相对 `project_root` 的路径。Windows 支持混合分隔符，路径转换不改变 `arguments` 中的内容。

- `arguments` : array<string> · required <br>
  完整参数数组，空参数使用 `{}`。

返回：

Process userdata，句柄方法见目录的Process分组。

进程以 `project_root` 为工作目录，继承执行环境。脚本负责按 `PATH` 解析可执行文件路径。执行结束时，registry 等待所有直接子进程退出；工具监督器按各平台的管理范围处理后代。

## process:write

向进程stdin写入全部字节。

Lua -> host

调用：

```lua
process:write(content)
```

参数：

- `content` : bytes · required <br>
  待写入的完整字节。

返回：

`()`。

一次write在等待期间被抢占后，重试使用相同的完整字节，宿主从已记录偏移继续。

## process:read

读取进程stdout的下一块。

Lua -> host

调用：

```lua
local chunk = process:read()
```

参数：

零参数。

返回：

object，字段见 [ProcessChunk](#processchunk)。

每次最多读取8192字节，EOF由空data和eof=true表示。

## process:read_stderr

读取进程stderr的下一块。

Lua -> host

调用：

```lua
local chunk = process:read_stderr()
```

参数：

零参数。

返回：

object，字段见 [ProcessChunk](#processchunk)。

每次最多读取8192字节，EOF由空data和eof=true表示。

## process:wait

等待直接子进程退出。

Lua -> host

调用：

```lua
local status = process:wait()
```

参数：

零参数。

返回：

object，字段见 [ProcessStatus](#processstatus)。

退出状态由共享监督发布，可供多个等待者读取。

## process:close

请求终止直接子进程，等待退出并关闭管道。

Lua -> host

调用：

```lua
process:close()
```

参数：

零参数。

返回：

`()`。

## margatroid.http:request

执行一次HTTP请求，状态码和正文原样交给脚本。

Lua -> host

调用：

```lua
local response = margatroid.http:request(options)
```

参数：

- `options` : object · required <br>
  请求配置，字段见 [HttpOptions](#httpoptions)。

返回：

object，字段见 [HttpResponse](#httpresponse)。

每次调用直连目标并发送一次请求。脚本处理重定向，响应正文保留传输字节，压缩内容由调用方解码。

- 每次执行最多 8 个在途请求，请求正文最大 8 MiB。
- 请求头和响应头各限 128 项、64 KiB。
- 传输层管理 `Host`、`Content-Length`、`Transfer-Encoding`、`Connection`、`Upgrade`、`Proxy-Authorization`、`Proxy-Connection`、`Keep-Alive`、`TE` 和 `Trailer`。
- 超时、传输错误、容量超限和取消均抛出 Lua 错误。

example:

```lua
local response = margatroid.http:request({
    url = "https://example.com/api",
    method = "POST",
    headers = {{name = "Content-Type", value = "application/json"}},
    body = margatroid.data:encode("json", {query = "hello"}),
})
```

## 消息与宿主操作

`margatroid.message:from_table(rows)` 从消息数组构造只读 MessageSequence。显式指定 `sequence` 会报错。`margatroid.mcl:expression(text)` 构造表达式，`margatroid.mcl:effect(name, options)` 构造效果（选项可省略）。`expr:eval():unwrap()` 和 `msg:run(effect):unwrap()` 返回消息或错误。

表达式求值保留惰性消息引用。`msg:len()`、`msg:empty()`、拼接、索引和切片只操作引用。`local rows, err = msg:to_table():unwrap()` 成功返回独立的有序消息数组和 `nil`，转换失败返回 `nil, err`，错误说明见 `err.message`。修改数组时原消息保持原值。

单条消息的 `msg:kind()` 返回 `system`、`user`、`assistant` 或 `tool_call`。`msg:content()` 和 `msg:tag()` 返回正文和标签，字段缺失时返回 `nil`。多条消息先按索引取单条，首条为 `msg[0]`。这些属性、Assistant 的 `:stop_reason()`、`:usage()` 和序列的 `:has_data()`、`:has_reasoning()`、`:has_tool_calls()` 都先异步物化，读取失败直接抛出 Lua 错误。

`unwrap()` 用于上面的结果对象。以下操作直接返回 `value, nil`（仅确认成功时为 `true, nil`）或 `nil, err`。`err` 包含 `stage="host"`、`kind`、`message`、`retryable` 和可选 `details`。目标 Agent 由当前执行身份唯一确定。

```lua
local msg, err = margatroid.block:take("inbox")
if err then error(err.message) end
if not msg:empty() then
    local ok, reason = margatroid.block:append("context", msg)
    if not ok then error(reason.message) end
end
```

| 对象 | 调用形式与约束 |
| --- | --- |
| `margatroid.block` | `:create(name)` 或 `:create(names)`（连续字符串数组，整批创建，已有块保留原内容）、`:append(name, msg)`、`:set(name, msg)`、`:insert(name, index, msg)`、`:remove(name, start, end)`、`:clear(name)`、`:move(from, to)`；消息类型为 MessageSequence，索引为整数。 |
| `margatroid.block` | `:take(name)` 原子取首条，空块返回空 MessageSequence；`:snapshot()` 或 `:snapshot(name)` 创建快照，名称仅指快照，独立于 Block 名称；`:snapshots()` 列出快照，`:restore(id)` 按大于等于零的整数 ID 恢复。 |
| `margatroid.config` | `:get()`、`:set(path, value)`、`:delete(path)`，路径为字符串。 |
| `margatroid.inference` | `:set_model(table)`，参数为对象。 |
| `margatroid.turn` | `:start()`、`:finish(turn)`，结束时传回合字符串。 |
| `margatroid.agent` | `:ready()`；`:set_driver_state(table)` 设置 Driver 状态，传 `nil` 清除；`:notify(object)` 只接受 JSON 对象。后两者成功返回 `true, nil`。 |
| `margatroid.tools` | `:import(address, alias)`、`:import_wrapper(address, alias)`、`:set_wrapper(alias)`；传 `nil` 清除选择。 |

## Agent 数据及创建任务

`margatroid.agent:creator(address)` 返回同 Workspace 运行中 Agent 的创建任务引用。引用中的任务所属地址指向 Workspace 或父 Agent，`address` 指向被创建的 Agent。以下方法直接返回值，错误抛出 Lua 异常。

- `agent:set_data(key, value[, options])` 或 `agent:set_data({key=value,...}[, options])` 原子写入自身，`agent:delete_data(key)` 删除自身键。成功返回 `true`。每次写入默认 `private`，显式 `{visibility="workspace"}` 才允许同 Workspace 读取。键最多 128 UTF-8 字节，至少含一个空白以外的字符。含控制字符的键会报错。批量至多 64 键，单值 JSON 至多 64 KiB。
- `agent:get_data(key[, {agent=address}])` 返回值，键缺失或访问权限受限时返回 `nil`，JSON null 为 `margatroid.data.null`。`agent:list_data([{agent=address}])` 返回可见键名数组。读取范围限于同一 Workspace，默认读取自身。数据仅保存在 v11 管理库，独立于 Block 回档和配置文件。

## margatroid.agent:info

获取目标Agent当前运行信息和实际生效的模型配置。

Lua -> host

调用：

```lua
local info = margatroid.agent:info(address)
```

参数：

- `address` : string · required <br>
  同一 Workspace内目标Agent的绝对节点地址。

返回：

object，字段见 [AgentInfo](#agentinfo)。查询取得一次World状态快照，当前推理参数来自AgentInferenceConfig，模型公共信息按对应路由读取。参数和模型通过 `inference`、`model` 分别表达；尚待选模时两项为JSON null，路由缺失时model为JSON null。

example:

```lua
local info = margatroid.agent:info(margatroid.context.agent_info.address)
if type(info.model) == "table" then
    local window = info.model.context_window_tokens
    margatroid:log("info", "active model", {
        id = info.model.id,
        context_window_tokens = window,
    })
end
```

## margatroid.agent:create

创建或复用Agent，将关闭能力绑定到当前创建任务。

Lua -> host

调用：

```lua
local agent = margatroid.agent:create(options)
```

参数：

- `options` : object · required <br>
  创建参数，字段见 [AgentCreateOptions](#agentcreateoptions)。

返回：

- `address` : string · required <br>
  已装配Agent的绝对节点地址。


、提交Workspace登记、装配实体并将关闭能力绑定到本次创建任务。返回时已取得Agent地址，业务ready由Driver随后执行。普通节点复用要求节点、父归属与Driver脚本来源一致；临时节点每次分配独立身份。

## margatroid.agent:stop

受理目标Agent的停止请求。

Lua -> host

调用：

```lua
local result = margatroid.agent:stop(address)
```

参数：

- `address` : string · required <br>
  同一 Workspace内目标Agent的绝对节点地址。

返回：

object，空对象 `{}`。

监督任务负责关闭创建任务及其绑定的 Agent。调用方通过任务或生命周期接口确认关闭完成。

## margatroid.agent:data_dir

取得Agent实际存储目录。

Lua -> host

调用：

```lua
local path = margatroid.agent:data_dir(address)
```

参数：

- `address` : string · required <br>
  同一 Workspace内目标Agent的绝对节点地址。

返回：

string，实际存储目录的路径。

## margatroid.workspace:agents

列出本次执行Workspace中的当前 Agent实体。

Lua -> host

调用：

```lua
local agents = margatroid.workspace:agents()
```

参数：

零参数。

返回：

array<AgentSummary>，字段见 [AgentSummary](#agentsummary)。

## margatroid.tools:register

按原子批次注入工具定义。

Lua -> host

调用：

```lua
margatroid.tools:register(registration)
```

参数：

- `registration` : object · required <br>
  字段见 [ToolRegistration](#toolregistration)。

返回：

EffectResult。

脚本、描述和 Schema 文件均须使用不含 `..` 的绝对路径。Windows 在校验前统一路径分隔符。描述与Schema各选择直接值或文件来源，两组可以独立混合。文件在注册时解析，集合保存描述值、Schema对象和规范化script_path；调用时读取实际脚本，resource_dir取脚本父目录。登记失败保留原集合，同alias冲突通过错误交付。lifetime绑定的作用域结束后，定义按注册身份撤销，监督任务继续等待已受理的调用结束。

example:

```lua
margatroid.tools:register({
    agent = child.address,
    tools = {{
        alias = "example",
        description_path = margatroid.context.resource_dir .. "/description.md",
        input_schema = {type = "object", properties = {}},
        script_path = margatroid.context.resource_dir .. margatroid.context.platform.separator .. "main.lua",
    }},
})
```

## margatroid.task:return_result

向原工具调用交付结果一次。

Lua -> host

调用：

```lua
margatroid.task:return_result(value)
```

参数：

- `value` : Value · required <br>
  结果值或 [ToolResult](#toolresult) 信封。

返回：

EffectResult。

交付后任务可以继续执行和接收交互，重复回复返回AlreadyReturned。

## margatroid.task:append_output

追加一项输出缓存。

Lua -> host

调用：

```lua
margatroid.task:append_output(value)
```

参数：

- `value` : Value · required <br>
  待追加的值。

返回：

EffectResult。

输出窗口保留最近内容。

## margatroid.task:replace_output

替换输出窗口并设置replaced标记。

Lua -> host

调用：

```lua
margatroid.task:replace_output(value)
```

参数：

- `value` : Value · required <br>
  替换后的缓存值。

返回：

EffectResult。

读取方在replaced=true时先清空旧显示。

## margatroid.task:read_output

读取目标任务的增量缓存。

Lua -> host

调用：

```lua
margatroid.task:read_output(target)
```

参数：

- `target` : TaskReference | string · required <br>
  目标任务引用或当前来源的任务ID，见 [TaskReference](#taskreference)。

返回：

object，字段见 [TaskReadResult](#taskreadresult)。

读取推进共享游标并消费replaced标记；多个读取者共享同一消费位置，相邻字符串拼接。

## margatroid.task:send

将值投递到目标输入队列。

Lua -> host

调用：

```lua
margatroid.task:send(target, value, source)
```

参数：

- `target` : TaskReference | string · required <br>
  目标任务引用或当前来源的任务ID，见 [TaskReference](#taskreference)。`receive` 或 `agent:creator` 返回的可信引用只向原执行代际投递回复。同名重建的任务属于新代际。

- `value` : Value · required <br>
  由目标执行程序解释的输入值。

- `source` : nil | margatroid.task.self · required <br>
  显式传入 `nil` 或 `margatroid.task.self`。前者省略来源信息，后者由宿主附加实际任务身份。传入其他任务引用或 Lua 表会报错。

返回：

EffectResult。

返回时输入已入队。

## margatroid.task:receive

等待并取得本次任务的下一项输入。

Lua -> host

调用：

```lua
margatroid.task:receive()
```

参数：

零参数。

返回：

`value, source`。值保留 JSON null 及数组、对象身份。来源为 `nil` 或只读引用，暴露 `agent`、`task_id`，`==` 还比较隐藏的执行代际。仅接收首个返回值仍只取得原输入。

`margatroid.task:wait_closed(source)` 仅等待有效引用的作用域关闭、取消或监督退出，返回 `true`。清理触发和成功确认由监督者单独处理。定位时目标已移除或被替换会抛错。`return_result` 只交付结果，任务关闭由作用域决定。

输入关闭或执行取消进入Lua错误路径。

## margatroid.task:list

列出当前来源已return且仍存续的任务。

Lua -> host

调用：

```lua
margatroid.task:list()
```

参数：

零参数。

返回：

array<TaskListEntry>，字段见 [TaskListEntry](#tasklistentry)。

结果按任务ID排序；查询保持输出游标和替换标记。

## margatroid.task:finish

请求结束目标任务并等待实际清理。

Lua -> host

调用：

```lua
margatroid.task:finish(target)
```

参数：

- `target` : TaskReference | string · required <br>
  目标任务引用或当前来源的任务ID，见 [TaskReference](#taskreference)。

返回：

其他任务清理完成后返回EffectResult；自身任务通过执行控制结束。

finish触发取消、作用域撤销和真实清理。完成后任务从集合移除，后续定位返回TaskMissing。

## FileInfo

文件查询结果。

- `path` : bytes · required <br>
  查询项的绝对路径。

- `resolved_path` : bytes · optional <br>
  解析成功时提供规范化真实路径。

- `kind` : string · required <br>
  `Possible values` : file、directory、symlink、other。查询项自身类型。

- `size` : integer · required <br>
  metadata字节数。

- `modified_at_ns` : integer · optional <br>
  Unix epoch纳秒修改时间，可表达时提供。

## FileEntry

目录直接子项，包含FileInfo的全部字段。

- `name` : bytes · required <br>
  子项名称。

## ImageOptions

图片预览设置，省略字段采用默认值。

- `max_dimension` : integer · optional <br>
  正整数，默认1280。

- `target_bytes` : integer · optional <br>
  正整数，默认307200。

- `quality` : integer · optional <br>
  范围1至100，默认80。

## ImagePreview

编码后的图片预览。

- `data` : bytes · required <br>
  预览图片内容。

- `media_type` : string · required <br>
  `Possible values` : image/jpeg、image/webp。

- `width` : integer · required <br>
  预览宽度。

- `height` : integer · required <br>
  预览高度。

- `original_width` : integer · required <br>
  原图宽度。

- `original_height` : integer · required <br>
  原图高度。

- `original_bytes` : integer · required <br>
  原始内容长度。

## TextMatch

单个正则匹配的字节范围。

- `start` : integer · required <br>
  从0开始的起始偏移。

- `end` : integer · required <br>
  排他结束偏移。

## ProcessChunk

一次进程管道读取结果。

- `data` : bytes · required <br>
  本次读取内容，最多8192字节。

- `eof` : boolean · required <br>
  true表示已到EOF。

## ProcessStatus

直接子进程的退出状态。

- `exit_code` : integer · optional <br>
  普通退出时提供；信号终止时读取为nil。

- `signal` : integer · optional <br>
  Unix宿主在信号终止时提供信号编号。

## HttpOptions

HTTP请求参数。

- `url` : string · required <br>
  带host的HTTP或HTTPS绝对URL，认证放入headers。

- `method` : string · optional <br>
  `Possible values` : GET、HEAD、POST、PUT、PATCH、DELETE、OPTIONS。默认GET。

- `headers` : array<HttpHeader> · optional <br>
  默认空数组，重复头使用多项表达。

- `body` : bytes · optional <br>
  请求正文，适用于POST、PUT、PATCH、DELETE、OPTIONS。

- `timeout_ms` : integer · optional <br>
  范围1至120000，默认30000，并受执行剩余期限约束。

- `max_response_bytes` : integer · optional <br>
  正整数，默认8MiB，最大16MiB。

## HttpHeader

HTTP请求头或响应头。

- `name` : string · required <br>
  头名称。

- `value` : bytes · required <br>
  头值。

## HttpResponse

HTTP响应。

- `status` : integer · required <br>
  HTTP状态码，包括3xx、4xx及5xx。

- `headers` : array<HttpHeader> · required <br>
  响应头，保留多值。

- `body` : bytes · required <br>
  完整响应正文。

## AgentInfo

目标Agent的一次运行快照。

- `address` : string · required <br>
  Agent绝对节点地址。

- `workspace` : string · required <br>
  所属Workspace的绝对节点地址。

- `parent` : string · required <br>
  实际父实体的绝对节点地址。

- `task_id` : string · required <br>
  创建该Agent的任务ID。

- `project_root` : string · required <br>
  Agent实际工作目录。

- `state` : string · required <br>
  `Possible values` : starting、running、closing。

- `turn` : string · required · nullable <br>
  当前回合ID或JSON null。

- `inference` : object · required · nullable <br>
  当前生效的 [InferenceParameters](#inferenceparameters)；尚待选模时为JSON null。

- `model` : object · required · nullable <br>
  当前路由的 [ActiveModelInfo](#activemodelinfo)；尚待选模或路由缺失时为JSON null。

- `tools` : array · required <br>
  当前工具定义，每项包含alias、script_path、description、input_schema、owner_task_id和binding；后两项可为JSON null。

- `wrappers` : array · required <br>
  已导入包装器，每项为 `{alias: string, path: string}`，path为包装器main.sh启动脚本的规范绝对路径。

- `wrapper` : string · required · nullable <br>
  当前选择的包装器别名或JSON null。

- `data_dir` : string · required · nullable <br>
  已挂载存储的实际目录，存储待装配时为JSON null。

## InferenceParameters

Agent实际生效的通用推理参数。

- `model` : string · required <br>
  模型路由ID，对应models.toml的id。

- `temperature` : number · required · nullable <br>
  温度采样参数或JSON null。

- `max_output_tokens` : integer · required · nullable <br>
  最大输出token数或JSON null。

- `top_p` : number · required · nullable <br>
  核采样参数或JSON null。

- `stop` : array<string> · required <br>
  停止字符串集合，默认空数组。

`margatroid.inference:set_model(parameters)` 更新运行配置；持久设置由 `margatroid.config` 管理。推理失败的 `err.request_id` 标识宿主请求，`err.details` 保留上游详情。

## ActiveModelInfo

当前路由的安全模型元数据，认证由推理适配边界管理。

- `id` : string · required <br>
  模型路由ID。

- `model` : string · required <br>
  上游实际模型名。

- `provider` : string · required <br>
  厂商标识。

- `api_type` : string · required <br>
  API格式标识。

- `context_window_tokens` : integer · required <br>
  上下文窗口的 token 数。

- `thinking` : string · required · nullable <br>
  路由思考选项或JSON null。

- `reasoning_effort` : string · required · nullable <br>
  路由推理强度选项或JSON null。

## AgentCreateOptions

Agent创建参数。

- `node_name` : string · optional <br>
  普通Agent节点名；省略时创建临时Agent。

- `alias` : string · optional <br>
  展示别名。

- `project_root` : string · required <br>
  实际工作目录的绝对路径，位于创建来源工作范围内。Windows 下，创建参数中的工作目录、配置及 UI 路径均接受混合分隔符。

- `config_path` : string · required <br>
  初始设置TOML文件的绝对路径。

- `ui_path` : string · required <br>
  Driver UI目录绝对路径。

## AgentSummary

当前Workspace内的Agent实体摘要。

- `address` : string · required <br>
  Agent绝对节点地址。

- `state` : string · required <br>
  `Possible values` : starting、running、closing。

- `name` : string · optional <br>
  工具worker提供此附加字段，取地址末段。

独立VM的通用业务服务提供address和state。

## ToolRegistration

工具注入批次。

- `agent` : string · optional <br>
  目标Agent地址；省略时使用实际调用来源。

- `tools` : array<InjectedTool> · required <br>
  本次原子登记的定义列表。

## InjectedTool

单项工具定义。

- `alias` : string · required <br>
  工具别名。

- `script_path` : string · required <br>
  实际脚本绝对路径。

- `description` : string · optional <br>
  直接描述值，与description_path二选一。

- `description_path` : string · optional <br>
  UTF-8描述文件绝对路径，与description二选一。

- `input_schema` : object · optional <br>
  直接JSON Schema对象，与schema_path二选一。

- `schema_path` : string · optional <br>
  Schema文件绝对路径，与input_schema二选一。

- `lifetime` : TaskReference · optional <br>
  绑定的真实任务作用域，使用对象形式。

- `binding` : Value · optional <br>
  注册时绑定到工具的上下文参数。宿主将它作为 configure、execute 的第二个实参单独传入，与宿主执行上下文分开。

## TaskReference

任务定位对象；任务方法也接受当前来源的ID字符串。

- `agent` : string · optional <br>
  同一 Workspace内的显式来源地址；省略时为当前调用来源。

- `task_id` : string · required <br>
  目标任务ID。

example:

```lua
local current = "task-id"
local reference = {task_id = "task-id"}
local explicit = {agent = "/demo/assistant", task_id = "id"}
```

## ToolResult

显式工具结果信封。

- `ok` : boolean · required <br>
  true表示成功，false表示失败。

- `content` : string · required <br>
  结果正文。

- `images` : array<ToolImage> · optional <br>
  成功结果可携带图片。

普通结果值中，字符串作为正文，其余JSON值编码为正文。

## ToolImage

工具结果图片。

- `media_type` : string · required <br>
  `Possible values` : image/png、image/jpeg、image/gif、image/webp。

- `data` : string · required <br>
  标准Base64编码的图片内容。

## TaskReadResult

共享游标之后的任务输出。

- `replaced` : boolean · required <br>
  true表示先清空旧显示，再应用本次output。

- `output` : array<Value> · required <br>
  共享游标之后的保留缓存，相邻字符串拼接。

- `error` : object · nullable · required <br>
  当前ToolError，或JSON null。

## TaskListEntry

已return且仍存续任务的摘要。

- `task_id` : string · required <br>
  任务ID。

- `tool_name` : string · required <br>
  实际调用的工具别名。

- `has_unread_output` : boolean · required <br>
  缓存或替换通知的可读状态。

- `error` : object · nullable · required <br>
  当前ToolError，或JSON null。

列表查询保留共享读取游标。进程运行状态由实际生命周期决定。

## ToolError

任务输出和列表中的结构化工具错误。

- `kind` : string · required <br>
  工具领域错误分类，例如TaskMissing、ExecutionFailed、CleanupFailed。

- `message` : string · required <br>
  错误说明。

## 源码与接入

- [共享对象与完整方法表](core/src/host.rs)
- [文件方法](core/src/host/files.rs)、[数据转换](core/src/host/data.rs)、[图片](core/src/host/image.rs)、[文本](core/src/host/text.rs)
- [进程句柄](core/src/host/process.rs)、[HTTP参数及响应](core/src/host/http.rs)
- [工具worker回调](../tool/plugin/src/handler.rs)、[业务服务](../tool/plugin/src/services.rs)
- [独立VM回调](plugin/src/handler.rs)
- [Rust核心类型与接入](core/README.md)、[独立VM装配](plugin/README.md)、[实现设计](DESIGN.md)
