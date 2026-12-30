# 第十章：消息、Block 与表达式

[English](../10-message-expressions.md) · 简体中文

[第二章](02-overview.md)里，我们请助手读了一次 `note.txt`。你只问了一句话，助手却调用了两次模型。

第一次，模型请求读取文件。第二次，模型已经能告诉你文件里写了什么。

**第二次调用时，助手究竟多发了什么给模型？**

这次我们把两次调用用到的消息分别取出来，对照着看。

## 在对话里找到那次文件读取

在 `project` 目录里准备一份 `note.txt`，里面只写一行 `Margatroid`。选中内置的 `assistant`，发送：

> 请用 read_file 读取 note.txt，告诉我内容是什么。

等助手回答后，打开输入框下方的 **Advanced → Context**。上方的 **Message expression** 里填着 `recent`，左侧列出了最近的对话。

**Block**：一组有名字、按顺序保存的消息。内置助手把近期对话放在名为 `recent` 的 Block 里。

图里用的是一个新助手。如果你沿用了之前的对话，从列表底部往上找，找到刚才发出的那句话。

![recent 里的四条消息，右侧显示 read_file 读到的文件内容](../images/10/recent.png)

从你的问题到助手的回答，图里一共有四条消息：

| 位置 | 类型 | 内容 |
| --- | --- | --- |
| #0 | `user` | 你问 `note.txt` 里写了什么 |
| #1 | `assistant` | 模型要求调用 `read_file`，读取 `note.txt` |
| #2 | `tool_call` | `read_file` 返回文件内容 `Margatroid` |
| #3 | `assistant` | 模型回答「文件内容是 Margatroid。」 |

点一下 **#1 · assistant**。这条消息的正文可能是空的。展开右侧的 **Raw JSON · read only**，在 `tool_calls` 里就能找到模型要求调用的工具和参数。

再点 **#2 · tool_call**。这次右侧显示的是工具读到的原文。聊天界面把这两条消息折叠在了同一个 **1 tool call** 下面。

## 从四条消息里取出一条

先取最容易认出来的那条，也就是最后的回答。把 **Message expression** 里的 `recent` 改成下面这行，点击 **Evaluate**：

```text
recent[len-1]
```

![输入 recent[len-1] 后，列表里只剩下最后一条回答](../images/10/last.png)

刚才输入的这一行就是一条 **消息表达式**。

**消息表达式**：Margatroid 用来选取和组合消息的语言。这里的 `recent` 指定从哪里读，方括号里的 `len-1` 指定读哪一条。

为什么要减 1？图里的 `recent` 有 4 条消息，所以 `len` 的值是 4。消息的位置从 0 开始编号，最后一条的位置正好是 3。

| 消息 | 你的问题 | 读取请求 | 文件内容 | 最终回答 |
| --- | --- | --- | --- | --- |
| 下标 | `0` | `1` | `2` | `3` |
| 用长度表示 | `len-4` | `len-3` | `len-2` | `len-1` |

现在试试把 `len-1` 改成 `len-2`，再点 **Evaluate**。这次看到的应该是文件原文。

留意左侧的编号。刚才的回答和现在的文件原文都显示为 **#0**，因为每次查询的结果里都只有一条消息。把输入框改回 `recent`，点 **Reload**，原来的四条消息仍在各自的位置上。

## 第二次调用时，多了哪两条消息？

第一次调用模型时，助手已经收到了你的问题。等到第二次调用，助手手上又多了一份读取请求和一份工具结果。最后那句「文件内容是 Margatroid」是第二次调用的结果。

正好是表格中间的两条。要把它们一起取出来，可以这样写：

```text
recent[len-3:len-1]
```

**切片**：从列表里取出连续的一段消息。冒号两边分别写起点和终点，从起点开始取，在终点之前停下。

图里 `len` 是 4，所以上面这行等同于 `recent[1:3]`。从 #1 开始，取了 #1 和 #2，到 #3 就停下。

![切片的结果里，第一条是助手的读取请求，第二条是工具返回的文件原文](../images/10/pair.png)

现在列表里刚好剩下这次工具调用的两条记录。分别展开它们的 **Raw JSON · read only**，对照下面这两个字段：

- 第一条 `assistant` 消息里，`tool_calls` 数组中这次调用的 `id`。
- 第二条 `tool_call` 消息里的 `tool_call_id`。

你会看到两个值相同。假如你让助手同时读 `note.txt` 和 `README.md`，模型可以在同一条 `assistant` 消息里提出两个读取请求。每个请求都有自己的 `id`。拿工具结果的 `tool_call_id` 回去找，就知道返回的是哪个文件的内容了。

这也解释了为什么有时你会看到五条甚至更多消息。**切片按位置取消息。** 先在 `recent` 里找到实际位置，再调整切片的起点和终点。

## 还原两次调用时的对话

现在换个角度。假如只想把这次问答展示给别人看，可以留下第一条和最后一条，跳过中间读文件的过程。用 `+` 就能把相隔两行的消息拼到一起：

```text
recent[len-4] + recent[len-1]
```

![拼接后的列表里只有用户的问题和助手的最终回答](../images/10/join.png)

这两条消息适合展示给人看。要还原模型当时看到的内容，我们得把最后的回答拿掉，再把中间的工具请求和结果放回来。

仍以图里的新助手为例，在 **Message expression** 里输入：

```text
@message:margatroid/assistant-soul:dev + recent[0:1]
```

这次列表里有两条消息。除了你的问题，前面还多了一条 `system`。点开它，就能读到内置助手默认的系统提示。

**消息资源**：保存在对话之外、可以按地址读取的一组消息。消息表达式用 `@` 引用它。这里用的是内置 Assistant 默认配置里的 `messages.soul`。

这就是第一次调用时的消息列表。现在只改一个数字，把终点从 `1` 改成 `3`：

```text
@message:margatroid/assistant-soul:dev + recent[0:3]
```

这次模型能看到四条消息。把两次的结果放在一起，差别就很清楚了：

| 第一次调用时 | 第二次调用时 |
| --- | --- |
| 系统提示 | 系统提示 |
| 你的问题 | 你的问题 |
| | 模型刚才发出的读取请求 |
| | 工具返回的文件原文 |

第二次调用保留了原来的问题，也带上了模型自己提出的请求和对应的结果。模型这才有了回答问题所需的内容。

如果 `recent` 前面还有旧对话，想把它们也算进去，可以从末尾往前数。假设这轮恰好有四条消息，对话还处在首次压缩之前：

- 第一次用 `recent[0:len-3]`，保留到你的问题为止。
- 第二次用 `recent[0:len-1]`，保留到工具返回文件原文为止。

## 聊天界面和模型各自读取哪些 Block？

上面两次都从 `recent` 里取对话。还记得[第七章](07-memory.md)压缩记忆后发生了什么吗？你依然能在聊天界面翻到第一句话，而助手接下来参考的是摘要和最近的原文。

现在我们已经会用 `+` 了，可以直接看看内置助手是怎样把这两份内容拼出来的。先看聊天界面里的对话：

```text
history + compact + recent
```

再看助手按默认配置为下一次推理准备的消息：

```text
@message:margatroid/assistant-soul:dev + compact + compact_saved + recent
```

![首次压缩前，系统提示加上刚才的四条消息，一共五条](../images/10/full.png)

如果你用的是刚才那个新助手，第二个结果里只有五条消息：系统提示和完整的一轮问答。此时 `history`、`compact` 和 `compact_saved` 都是空的。

假设再聊一段时间，助手第一次压缩了对话。拿最开始那句「请用 read_file 读取 note.txt」来说，它会去哪里？

- 打开 `history`，可以找到压缩前的对话原文，聊天界面靠它让你翻回去看。
- 打开 `compact`，可以读到模型写的摘要。里面可能只提到「项目名是 Margatroid」。
- 打开 `compact_saved`，可以看到压缩时特意保留下来的最近几条原文。更早的原文可以从 `history` 里找。
- 再发一条消息，它和新的回复会出现在 `recent` 里。

`compact_saved` 里保留的那几条原文，在 `history` 里也能找到。所以给模型准备消息时要加上 `compact_saved`，而在聊天界面里再加一次，就会看到重复的对话。

同一句话出现在两个 Block 里，磁盘上也要存两份吗？这里两个 Block 记下的都是同一个消息页的编号，正文只存一份。如果你在其中一个 Block 里改了这句话，Margatroid 会把新内容写到新页，只替换这个 Block 里对应的编号。另一个 Block 读到的仍是原文。

这里就能看出 消息表达式的一个特点：**消息怎么存，和每次拿哪些消息来用，可以分开考虑。** 比如想看看助手只读摘要和最近两条消息时会得到什么，试一下 `compact + recent[len-2:len]` 就行。这次查询只改变面板里的显示内容，原来的对话和助手的推理设置都保持原样。

### 只读最近一页

假设刚压缩完，你又问了一句，助手直接给出了回答。`recent` 里只有这两条消息。现在要给聊天界面取最近 50 条，该从哪里读？

把前面展示对话的表达式用括号括起来，再取最后 50 条：

```text
(history + compact + recent)[len-50:len]
```

这里的 `len` 是三个 Block 拼起来以后的总长度。即使 `recent` 里只有两条，也能从前面的摘要和历史里接着往前取。总数少于 50 条时，切片会把已有的消息全部返回。

试着去掉括号：

```text
history + compact + recent[len-50:len]
```

这次只有 `recent` 被切片，前面的 `history` 和 `compact` 会完整返回。历史越长，两种写法的差别就越明显。

要再往前翻一页，把刚才的起点当成这一页的终点：

```text
(history + compact + recent)[len-100:len-50]
```

如果两次读取之间又多了一条消息，`len` 也会跟着增加 1。上一页的末尾就会和刚才那一页的开头重叠一条。遇到这种情况，可以用 `[len-100:len]` 一次重读这两页，按新的结果更新列表。

## 让 Driver 来读消息

到这里，我们一直在 **Context** 里手动点击 **Evaluate**。在 Lua 里，Driver 也能使用相同的表达式。比如，要在每次收到新输入时查看 `recent` 里上一条消息的类型，可以这样写：

```lua
local exc = margatroid.execution
local tail = margatroid.message:expression("recent[len-1:len]")

local function last_kind(agent)
    local refs = agent:run(exc.message:eval(tail))
    if refs:empty() then return nil end
    return agent:run(exc.message:materialize(refs[0])):kind()
end
```

这里有个小区别。前面取最后一条用的是 `recent[len-1]`，这次却用了切片 `recent[len-1:len]`。新助手的 `recent` 是空的。按下标读取会越界，切片则返回空列表，函数可以用 `empty()` 识别这种情况。

`tail` 只需要创建一次。每次调用 `agent:run(exc.message:eval(tail))`，就相当于再点一次 **Evaluate**，读取那一刻的 `recent`。启动时取得的那份结果只包含当时的消息。

下一章我们会用这个办法写一个计数器。每当你发来一句话，它就读一次 `recent`，数一数你之前发过几条，再把这次的问题和回复一起保存下来。

---

[上一章：Skill 与 MCP](09-extensions.md) · [返回目录](README.md) · [消息与表达式参考](reference-messages.md) · [下一章：用 Lua 写一个 Driver](11-lua-driver.md)
