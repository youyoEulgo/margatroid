# 第十一章：用 Lua 写一个 Driver

假设你给助手发了两条消息，然后把它停掉。等它重新启动，你又发了一句「重启后继续」。它怎么知道这是你发来的第三条消息？

![重新启动 counter 后，前两次对话还在，新回复是「这是你发来的第 3 条消息。」](images/11/restart.png)

[上一章](10-mcl.md)我们已经学会了用 MCL 读取 `recent`。只要数一数里面有几条 `user` 消息，就知道你之前说过几次话了。

这次我们把这个办法写进一个叫 `counter` 的 Driver。它沿用内置助手的聊天界面，每次收到消息，都由我们写的 Lua 程序来回复。

**Driver**：决定一个 Agent 怎样工作的程序。收到消息后要读哪些记录、是否调用模型、最后把什么写回对话，都由它决定。

## 给 counter 准备一个目录

打开 `~/.margatroid/agent-drivers/`。如果安装时指定了 `MARGATROID_HOME`，就打开该目录下的 `agent-drivers/`。

这里已经有一个 `margatroid/assistant/dev/`，里面是内置 Assistant 的程序和界面。我们在旁边新建 `local/counter/dev/`，从内置助手那里复制两样东西过来：

- `ui` 文件夹：也就是前面几章一直在用的聊天界面。
- `input.schema.json`：规定工作台启动助手时可以传入哪些参数，例如节点名、别名和工作目录。

再新建 `description.md`、`setting.toml` 和 `main.lua`。现在两个 Driver 的目录应该是这样：

```text
agent-drivers/
├── margatroid/assistant/dev/
│   └── …
└── local/counter/dev/
    ├── ui/
    │   └── index.html
    ├── input.schema.json
    ├── description.md
    ├── setting.toml
    └── main.lua
```

对照一下目录名，`margatroid/assistant/dev/` 在工作台里的地址是 `driver:margatroid/assistant:dev`。照这个规则，我们刚建的 `local/counter/dev/` 就是 `driver:local/counter:dev`。

在 `description.md` 里写一句话，说明这个助手的用途：

```text
统计当前对话中的用户消息数。
```

在 `setting.toml` 里给模型设置留一个空表：

```toml
[inference]
```

剩下的代码都写在 `main.lua` 里。下面分三段写，按顺序放进同一个文件即可。

## 第一段：算出这是第几条消息

先想想收到「重启后继续」时，`recent` 里有什么。下面是发送前两条消息后，在 **Advanced → Context** 里看到的记录：

![recent 里有四条消息，其中两条是 user，另外两条是 assistant](images/11/context.png)

列表里有四条消息，但其中两条是计数器自己的回复。我们数出 `recent` 里的 `user` 消息，再加上刚收到的这一条。

```lua
local function checked(value, err)
    if err then error(err.message or tostring(err)) end
    return value
end

local function next_count(recent)
    local messages = checked(recent:eval():unwrap())
    local rows = checked(messages:to_table():unwrap())

    local count = 1  -- 先算上刚收到的这条消息
    for _, row in ipairs(rows) do
        if row.type == "user" then
            count = count + 1
        end
    end
    return count
end
```

`recent:eval()` 相当于在上一章的 **Context** 面板里点一次 **Evaluate**。得到的 `messages` 是 Margatroid 的消息序列，`to_table()` 把它转成 Lua 数组，这样就可以用 `ipairs` 逐条查看 `row.type`。

`unwrap()` 返回结果和错误，`checked` 负责检查错误。读到空列表时，`next_count` 返回 1。读取失败时，`checked` 会直接报错。

你可能已经想到一个更快的办法：一问一答占两条消息，直接把总数除以 2 再加 1，会得到什么结果？先记下这个问题，等程序跑起来就能试了。

## 第二段：收到一句，回复一句

接下来要做的，就是等你发来消息，调用刚写好的 `next_count`，再把你的话和计数器的回复放进 `recent`。

```lua
local function listen()
    local recent = margatroid.mcl:expression("recent")

    while true do
        local input = margatroid.task:receive()
        if type(input) == "table" and input.type == "user" then
            local count = next_count(recent)
            local reply = {
                type = "assistant",
                content = "这是你发来的第 " .. count .. " 条消息。",
            }
            local pair = margatroid.message:from_table({input, reply})
            checked(margatroid.block:append("recent", pair))
        end
    end
end
```

空闲时，程序会停在 `task:receive()` 这一行等待。你在聊天框里发送「你好」，它才会接着往下执行。此时 `input.type` 是 `"user"`，`input.content` 就是 `"你好"`。

**接收消息和保存消息是两步。** `task:receive()` 先把输入交给 Driver。

等回复写好，`from_table({input, reply})` 把两条消息按顺序组成一个序列，`block:append` 再把它们一起追加到 `recent`。下次读取时，计数器就能数到你刚说的这句话。

再看 `listen` 的第一行。我们把表达式建在循环外面，却把求值放在每次都会调用的 `next_count` 里。表达式一直是 `recent`，每次读到的内容却会随着对话增长。

## 第三段：启动助手

现在有了计数和回复的代码，还差一个入口。点击工作台的 **Start Agent** 时，Margatroid 会把你填的启动参数交给 `execute`。我们在这里创建 Agent，准备好聊天界面要读的几个 Block，最后调用 `listen()`。

```lua
function configure()
    return {timeout_ms = 0}
end

function execute(argument)
    assert(argument.node_name, "counter requires a named Agent")
    assert((argument.path or ".") == ".", "counter uses the workspace root")

    local ctx = margatroid.context
    local agent = margatroid.agent:create({
        node_name = argument.node_name,
        alias = argument.alias,
        project_root = ctx.project_root,
        config_path = ctx.resource_dir .. "/setting.toml",
        ui_path = ctx.resource_dir .. "/ui",
    })

    local config = checked(margatroid.config:get())
    if config.inference and next(config.inference) then
        checked(margatroid.inference:set_model(config.inference))
    end

    checked(margatroid.block:create({"history", "compact", "recent"}))
    checked(margatroid.agent:set_driver_state({phase = "idle"}))
    checked(margatroid.agent:ready())
    margatroid.task:return_result({address = agent.address, task_id = ctx.task_id})

    listen()
end
```

这里用到了两个目录。`ctx.project_root` 是助手工作的项目目录，也就是例子里的 `project`。`ctx.resource_dir` 是当前 `main.lua` 所在的目录，所以配置和界面都从 `local/counter/dev/` 里找。

计数器只往 `recent` 里写消息，为什么还要创建 `history` 和 `compact`？回想一下上一章，内置聊天界面读取对话时用的是：

```text
history + compact + recent
```

这条表达式要读取三个 Block。前两个为空时，拼接结果就是 `recent`。缺少其中任意一个，整条表达式就会求值失败。

最后几行也值得留意。`agent:ready()` 告诉 Margatroid 这个助手已经可以接收消息了。`task:return_result()` 把助手地址和任务编号交给启动方。它返回的是这次启动的结果，Lua 还会继续执行下一行 `listen()`。

这也是 `configure()` 里设置 `timeout_ms = 0` 的原因。我们希望程序答完一句后可以一直等你发下一句。

## 让它数两次

保存 `main.lua`，回到工作台，点击 `project` 右侧的 **＋**。在 **Driver** 里选择 `driver:local/counter:dev`，保留默认的节点名 `counter` 和工作目录 `.`，点击 **Start Agent**。

<img src="images/11/agent.png" width="520" alt="在 Add Agent 里选择 driver:local/counter:dev">

选中左侧的 `counter`，点击 **Select model**，选择之前配置好的 `deepseek`，然后依次发送「你好」和「再试一次」。

![counter 收到两条消息，分别回复第 1 条和第 2 条](images/11/chat.png)

看一下输入框下方的 **Calls**，它仍然是 **0**。借来的聊天界面要求先选模型才能发送，刚才那两句回复却都是 `listen()` 拼出来的。

这就是 **Agent Driver 的可编程性**。上一章的内置助手调用了两次模型来读文件，`counter` 则直接用 Lua 生成回复。你还可以把两种做法放进同一个 `listen()`：收到「一共聊了几次？」就交给 Lua 统计，收到「我们都聊了些什么？」才把对话发给模型做摘要。

打开 **Advanced → Context**，输入上一章学过的切片表达式：

```text
recent[len-2:len]
```

点击 **Evaluate**。你看到的正是第二次执行 `block:append` 时写入的 `pair`：第一条是「再试一次」，第二条是「这是你发来的第 2 条消息。」

![最后一次 append 写入的两条消息](images/11/pair.png)

## 重启一次，再恢复一次快照

先切换到 **Snapshots**，在 **optional name** 里填 `two`，点击 **Snapshot**。这份快照里有刚才的两次问答。

关闭面板，点击 `counter` 右侧的 **Ⅱ**。等绿点变灰，再点 **▶** 启动同一个 `counter`，发送「重启后继续」。

你会看到本章开头的那句回复：

> 这是你发来的第 3 条消息。

重启时，`main.lua` 从头执行，之前的 Lua 变量都已经消失了。`block:create` 再次遇到同名 Block 时会保留里面的消息，所以 `next_count` 依然能数出两条 `user`。

现在打开 **Advanced → Snapshots**，找到 `two.sqlite`，点 **Restore** 并确认。等对话回到第二次问答，发送「恢复后再发」。

这次它会回答第 3 条，还是第 4 条？

> 这是你发来的第 3 条消息。

这一次程序一直在运行，变的是 `recent`。快照把对话恢复到了第二次问答结束的地方，计数器读到的也就只有前两轮对话。

## 直接用消息总数除以 2 会怎样？

现在可以回到前面那个问题了。只要 `recent` 一直是你说一句、计数器答一句，我们就能把第一段里的 `next_count` 换成下面这个版本：

```lua
local function next_count(recent)
    local messages = checked(recent:eval():unwrap())
    return messages:len() // 2 + 1
end
```

`messages:len()` 只取消息条数，省去了把整段对话转成 Lua 数组、再逐条检查的过程。保存 `main.lua`，重启 `counter`，接着上面的对话发一句话，它会数到 4。

如果把这个办法用在上一章的 `assistant` 上呢？你只问了一次 `note.txt` 里写了什么，`recent` 里就有了四条消息。再问一句，按总数除以 2 来算就会得到 3，可你明明才问了第二个问题。

## 给计数器写一个工具

现在 `counter` 会数你发了几条消息。假如你想知道「你好，Lua！」这句话有多长呢？

在 `listen()` 里加一行 `utf8.len(input.content)` 就能算出答案。可要是你还想让文档助手用同样的办法检查标题长度，可以把这段计算单独写成一个工具，两个助手都能用。

我们给它取名 `text_length`。先写工具，单独试一次，再把它接到 `counter` 里。

### 工具也是一段 Lua 程序

在应用目录的 `tools` 下新建 `local/text-length/dev/`，放入三个文件：

```text
~/.margatroid/tools/local/text-length/dev/
├── description.md
├── input.schema.json
└── main.lua
```

先在 `description.md` 里写清楚什么时候用这个工具，以及它会返回什么。模型选择工具时能读到这段说明。

```text
统计一段文字的 Unicode 码点数和 UTF-8 字节数。适用于检查标题、摘要等文本的长度。空格和标点也计入长度。
```

**码点**：Unicode 给字符分配的编号。比如「你」占一个码点，用 UTF-8 保存时占三个字节。有些表情由多个码点组合而成。

接下来写 `input.schema.json`。这个工具只收一个参数 `text`，类型为字符串，至少包含一个字符。

```json
{
  "type": "object",
  "properties": {
    "text": {
      "type": "string",
      "minLength": 1,
      "description": "要统计的文字"
    }
  },
  "required": ["text"],
  "additionalProperties": false
}
```

最后是工具目录里的 `main.lua`：

```lua
function configure()
    return {timeout_ms = 5000}
end

function execute(argument)
    local text = argument.text
    local count, pos = utf8.len(text)
    if count then
        margatroid.task:return_result({
            ok = true,
            content = string.format("%d 个码点，%d 个字节", count, #text),
        })
    else
        margatroid.task:return_result({
            ok = false,
            content = "请检查第 " .. pos .. " 个字节处的 UTF-8 编码。",
        })
    end
    margatroid.task:finish(margatroid.context.task_id)
end
```

前面启动 `counter` 时，Margatroid 也是先调用 `configure`，再调用 `execute`。这次的 `argument.text` 来自调用方填写的 `text` 字段。`utf8.len(text)` 数码点，`#text` 数 Lua 字符串占用的字节。

两段程序在交付结果之后走向了各自的下一步。Driver 调用 `return_result()` 交付启动信息，接着进入 `listen()` 等你说话。这里的工具交付计算结果后，调用 `task:finish()` 结束这次任务。下一次调用会启动一个新任务。

### 在工作台里试一次

使用本章的聊天界面时，选中正在运行的 `counter`，打开 **Advanced → Tools**。如果已经换成第十二章的计数卡片，可以在内置 `assistant` 上完成这次试调用。展开左侧的 **Import tool**，填入：

| 字段 | 填写内容 |
| --- | --- |
| Alias | `text_length` |
| Locator | `tool:local/text-length:dev` |

**Locator** 指向磁盘上的工具资源，**Alias** 是当前助手调用它时使用的名字。

点击 **Import tool**，在左侧选中 `text_length`。右侧会出现一个叫 `text` 的输入框，下面正是刚才写在参数定义里的「要统计的文字」。输入「你好，Lua！」，点击 **Call tool**。

```text
7 个码点，15 个字节
```

![Tools 面板列出 text 参数、调用请求和工具返回的统计结果](images/11/tool-result.png)

「你」「好」「，」「！」各占三个字节，`Lua` 的三个字母各占一个字节，合起来是 15 个字节。

切到 **Context** 看一眼，`recent` 仍然保留着试调用前的记录。刚才工具把结果交给了 **Tools** 面板。要让它在聊天框里回答，还需要 Driver 把结果写进对话。

### 让 Driver 调用工具

回到 `agent-drivers/local/counter/dev/main.lua`。上一步在面板里导入的工具只供当前运行的实例使用。为了让 `counter` 每次启动都能找到它，在 `execute()` 里创建好 Agent 之后、调用 `agent:ready()` 之前，加上这一行：

```lua
checked(margatroid.tools:import("tool:local/text-length:dev", "text_length"))
```

工具的说明和参数定义在导入时读取，Lua 脚本在调用时读取。修改 `description.md` 或 `input.schema.json` 后，重启 `counter` 就会重新导入工具。

接着在 `local function listen()` **前面**写一个函数，把一段文字交给工具，取回它的回答：

```lua
local function measure(text, count)
    local request = margatroid.message:from_table({{
        type = "assistant",
        tool_calls = {{
            id = "length-" .. count,
            tool_name = "text_length",
            arguments = margatroid.data:encode("json", {text = text}),
        }},
    }})
    local effect = margatroid.mcl:effect("toolcall")
    local results = checked(request:run(effect):unwrap())
    local rows = checked(results:to_table():unwrap())
    local result = rows[1]
    if result.failed then return "统计失败：" .. result.content end
    return result.content
end
```

还记得[第十章](10-mcl.md)里模型发出的 `read_file` 请求吗？这里的 `request` 和它结构相同，只是这次由 Lua 填好了工具名和参数。`arguments` 存的是 JSON 字符串，`encode` 会处理文字里的引号和换行。

`request:run(effect)` 才真正执行工具。`checked` 检查整次操作是否成功，`result.failed` 则对应这一个工具返回的结果。我们只发出一个请求，所以从导出的 Lua 数组中取第一项 `rows[1]`。

最后，在 `listen()` 里保留 `local count = next_count(recent)`，把紧接着的 `local reply = { ... }` 换成：

```lua
local text = input.content:match("^/len%s+(.+)$")
local reply = {
    type = "assistant",
    content = text and measure(text, count)
        or ("这是你发来的第 " .. count .. " 条消息。"),
}
```

保存并重启 `counter`，在聊天框里发送：

> /len 你好，Lua！

这次，刚才在 **Tools** 里看到的「7 个码点，15 个字节」会直接出现在对话里。再发一句「接着数」，计数器就会按原来的方式回答。刚才那条 `/len` 也算一次输入。

下面这张图用的是一个新建的 `counter`，所以「接着数」是第 2 条消息。

![用 /len 统计文本长度，再发一句话，计数器继续计数](images/11/tool-chat.png)

### 为什么这里仍然可以除以 2？

在 **Context** 里查询 `recent[len-4:len]`。刚才两次问答一共写入了四条消息。`measure()` 在函数内部用了一条工具请求和一条工具结果，最后只把统计结果的文字交给 `reply.content`。写进 `recent` 的仍是每轮的 `input` 和 `reply`。

内置 Assistant 还要让模型读到工具结果，所以会把工具请求和结果一起保存，再调用模型生成回答。这正是前面比较两种计数方法时，多出来的那两条消息。

同一个 `text_length` 工具也可以在内置 Assistant 的 **Advanced → Tools** 里导入。试着对它说「帮我算一下标题『你好，Lua！』占几个 UTF-8 字节」。这次由模型根据工具说明自行决定是否调用它。`/len` 是我们给 `counter` 约定的写法。

## 让计数器调用模型

前面写 `/len` 时，我们在 Lua 里决定了调用哪个工具、传入哪段文字。现在换个问法：

> /ask 标题「你好，Lua！」和「你好，世界！」哪个占用的 UTF-8 字节更多？相差几个字节？

这次让模型从问题里找出两个标题，自己决定怎样使用 `text_length`，最后用一句话告诉我们答案。

这里的 `/ask` 和 `/len` 一样，是我们给 `counter` 约定的指令。内置 Assistant 可以直接用自然语言提问。

### 选好这次要用的模型

在 `counter` 的聊天框右下角选择[第一章](01-first-assistant.md)配置的 `deepseek`，也可以选择其他支持工具调用的模型。打开 **Info → Usage**，记下 **Inferences** 现在的值。

还记得 `execute()` 里那句 `margatroid.inference:set_model(config.inference)` 吗？它在重启时恢复上次选中的模型。真正把问题发给模型的是下面这两行：

```lua
local infer = margatroid.mcl:effect("inference", {turn = turn})
local reply = checked(messages:run(infer):unwrap())
```

第一行说明要做什么，第二行把 `messages` 交给当前模型。服务会根据选中的路由取得模型名、服务地址和密钥。使用在线服务时，问题、可用工具的说明和后续工具结果会发往该服务，调用按服务商的规则计费。

本节使用只导入了 `text_length` 的练习节点。下面的循环会执行模型提出的工具调用，适合先在这个节点上验证。

### 模型想调用工具时，谁来执行？

如果模型直接给出答案，我们就把答案放进聊天框。如果它先要求统计两个标题的长度，Driver 就要多做一步：执行工具，把结果连同请求一起交回模型。

在 `counter` 的 `main.lua` 里，紧接着 `measure()` 的定义，在 `listen()` 前面加入下面这个函数。刚才那两行已经包含在里面。

```lua
local function answer(question, turn)
    local messages = margatroid.message:from_table({
        {type = "system", content = "用中文简洁回答。统计文本长度时优先使用 text_length，按原文保留标点。"},
        {type = "user", content = question},
    })
    local infer = margatroid.mcl:effect("inference", {turn = turn})
    local tools = margatroid.mcl:effect("toolcall", {turn = turn})

    for step = 1, 3 do
        local reply = checked(messages:run(infer):unwrap())
        if reply:has_tool_calls() then
            if step == 3 then error("已达到本轮推理次数上限") end
            local results = checked(reply:run(tools):unwrap())
            messages = messages + reply + results
        else
            local text = reply:content()
            if reply:stop_reason() == "completed" and text and text:find("%S") then
                return reply
            end
            error("本轮推理提前结束")
        end
    end
end
```

注意 `reply:run(tools)`。前面 `measure()` 手写了 `tool_calls`，这里直接用模型返回的 `reply`。启动时导入的 `text_length` 已经在这个 Agent 的工具列表里，宿主会按模型给出的名字和参数执行调用。

假设模型一次提出两个请求，第二次执行 `messages:run(infer)` 时，`messages` 里就有了五条消息：

```text
system       用中文简洁回答……
user         标题「你好，Lua！」和「你好，世界！」……
assistant    请求调用两次 text_length，分别传入两个标题
 tool_call   7 个码点，15 个字节
 tool_call   6 个码点，18 个字节
```

这正是第十章里我们用 MCL 还原过的过程。`messages + reply + results` 保留了原问题，也让模型能通过调用 ID 把两个结果分别对应到两个标题。

模型也可能分两次调用工具。示例给每个问题留了三次推理机会：前两次可以请求工具，第三次用来收尾。

### 给这次问答划一个回合

上面两个效果都传了同一个 `turn`。这样，用户在工作台点击停止时，宿主就知道要中止哪一轮的推理和工具调用。

在 `answer()` 后面再加一个函数：

```lua
local function ask(question)
    local turn = checked(margatroid.turn:start())
    local ok, reply = pcall(answer, question, turn)
    checked(margatroid.turn:finish(turn))
    if ok then return reply end

    margatroid:log("error", tostring(reply))
    return nil
end
```

这里用 `pcall` 接住 `answer()` 抛出的错误。即使请求超时，程序也能执行到 `turn:finish()`，把这一回合结束掉。推理失败时，打开右上角的 **Activity → Errors** 查看原因。`counter` 仍然可以接收下一条消息。

### 把 `/ask` 接进聊天框

最后，用下面这段替换原来的整个 `listen()`。保留前面的 `next_count()`、`measure()`、`answer()`、`ask()` 和后面的 `execute()`。

```lua
local function listen()
    local recent = margatroid.mcl:expression("recent")
    while true do
        local input = margatroid.task:receive()
        if type(input) == "table" and input.type == "user" then
            local question = input.content:match("^/ask%s+(.+)$")
            local reply
            if question then
                reply = ask(question)
            else
                local count = next_count(recent)
                local text = input.content:match("^/len%s+(.+)$")
                local content = text and measure(text, count)
                    or ("这是你发来的第 " .. count .. " 条消息。")
                reply = margatroid.message:from_table({
                    {type = "assistant", content = content},
                })
            end
            if reply then
                local user = margatroid.message:from_table({input})
                checked(margatroid.block:append("recent", user + reply))
            end
        end
    end
end
```

这次 `ask()` 返回的 `reply` 已经是一条助手消息组成的序列。直接用 `user + reply` 拼接，就能把模型给出的正文、结束原因和用量一起保存下来。

保存并重启 `counter`，确认右下角选中了模型。先发 `/len 你好，Lua！`，再发本节开头的 `/ask` 问题。你可以用下面的答案核对计算结果：

> 「你好，世界！」占 18 个字节，「你好，Lua！」占 15 个字节，前者多 3 个字节。

打开 **Info → Usage**，对比刚才记下的 **Inferences**。`/len` 直接执行工具，计数保持原值。`/ask` 如果一次请求调用两次 `text_length`，再用一次推理作答，计数就会增加 2。实际增量取决于模型选择的步骤。

再看看 **Context**。按上面两个标题一起统计的例子，模型第二次推理时看到了五条消息，`recent` 里却只多了你发来的问题和最终回复。中间的工具请求和结果留在 `answer()` 的局部变量 `messages` 里。下一次 `/ask` 会从系统提示和新问题开始。

如果希望模型能接着上一轮聊，可以在 `answer()` 里把 `messages` 的初始化改成下面这样。每次 `/ask` 都会把最近两轮问答一并发给模型，包括你发给计数器的普通消息：

```lua
local system = margatroid.message:from_table({
    {type = "system", content = "用中文简洁回答。统计文本长度时优先使用 text_length。"},
})
local history = checked(margatroid.mcl:expression("recent[len-4:len]"):eval():unwrap())
local user = margatroid.message:from_table({{type = "user", content = question}})
local messages = system + history + user
```

保存并重启后，紧接着刚才的回答发一句「/ask 把刚才那两个标题按字节数从小到大排列」。这次模型能从 `history` 里读到你说的「那两个标题」指什么。

同一个 `counter` 现在有三种回答方式：普通消息交给 Lua 计数，`/len` 直接调用工具，`/ask` 交给模型决定怎样作答。**什么时候调用模型、给模型看哪些消息、把哪些结果留给下一轮，都由 Driver 决定。**

下一章，我们就利用 `counter` 每次写入一问一答这个特点，给它做一张只展示最近两条消息的卡片。

---

[上一章：消息、Block 与 MCL](10-mcl.md) · [返回目录](README.md) · [Driver 接口参考](reference-driver.md) · [下一章：WebSocket API 与自定义 UI](12-driver-ui.md)
