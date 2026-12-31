# Chapter 11: Writing a Driver in Lua

[简体中文](zh-CN/11-lua-driver.md)

Suppose you send the assistant two messages and then stop it. Once it's running again, you send “Let's pick up where we left off.” How does it know this is your third message?

![After counter restarts, the first two exchanges are still there, and the new reply says “This is message number 3 from you.”](images/11/restart.png)

In the [previous chapter](10-message-expressions.md), we learned how to read `recent` with a message expression. Count the `user` messages in that Block and you'll know how many times you've spoken so far.

In this chapter, we'll put that idea into a Driver called `counter`. It uses the built-in assistant's chat interface, but a Lua program we write will reply to each message you send.

A **Driver** is the program that determines how an Agent works. When a message arrives, the Driver decides which records to read, whether to call a model, and what to write back to the conversation.

## Set up a directory for counter

Open `~/.margatroid/agent-drivers/`. If you set `MARGATROID_HOME` during installation, open `agent-drivers/` under that directory instead.

You'll find `margatroid/assistant/dev/` here already. It contains the built-in Assistant's program and UI. Create `local/counter/dev/` alongside it and copy two items from the built-in assistant into the new directory:

- The `ui` folder contains the chat interface you've been using throughout the previous chapters.
- `input.schema.json` defines the arguments the workbench can pass when starting the assistant, such as the node name, alias, and working directory.

Create three more files: `description.md`, `setting.toml`, and `main.lua`. Here's how the two Driver directories should look now:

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

Compare the directory names with the addresses in the workbench. `margatroid/assistant/dev/` has the address `driver:margatroid/assistant:dev`. By the same rule, the address of our new `local/counter/dev/` is `driver:local/counter:dev`.

In `description.md`, write one sentence explaining what the assistant does. The example below says “Count the user messages in the current conversation.”

```text
统计当前对话中的用户消息数。
```

In `setting.toml`, leave an empty table for the model settings:

```toml
[inference]
```

All the remaining code goes in `main.lua`. Add the following three sections to that file in order.

## Part 1: Work out the message number

Think about what's in `recent` when “Let's pick up where we left off” arrives. Here's what **Advanced → Context** shows after the first two messages you sent:

![Four messages in recent: two user messages and two assistant messages](images/11/context.png)

The list contains four messages, but two of them are the counter's own replies. We'll count the `user` messages in `recent` and add one for the message that just arrived.

```lua
local msg, exc = margatroid.message, margatroid.execution

local function next_count(agent, recent)
    local refs = agent:run(exc.message:eval(recent))
    local rows = agent:run(exc.message:materialize(refs)):to_table()

    local count = 1  -- 先算上刚收到的这条消息
    for _, row in ipairs(rows) do
        if row.type == "user" then
            count = count + 1
        end
    end
    return count
end
```

Calling `agent:run(exc.message:eval(recent))` is like clicking **Evaluate** in the **Context** panel. It captures a set of message references at that moment. `materialize` reads the message bodies, and `to_table()` converts the message values into a Lua array. A failed read raises an exception. An empty list gives us a starting count of 1.

You may already have thought of a shortcut. If each exchange takes up two messages, what happens if we divide the total by 2 and add 1? Keep that question in mind. We'll try it once the program is running.

## Part 2: Reply to each message

Next, we need to wait for a message, call the `next_count` function we just wrote, and put both your message and the counter's reply in `recent`.

```lua
local function listen(agent)
    local recent = msg:expression("recent")

    while true do
        local input = margatroid.task:receive()
        if type(input) == "table" and input.type == "user" then
            local count = next_count(agent, recent)
            local reply = msg:assistant("这是你发来的第 " .. count .. " 条消息。")
            local pair = msg:user(input.content) + reply
            agent:run(exc.block:append("recent", pair))
        end
    end
end
```

While idle, the program waits at `task:receive()`. Send “你好” (“Hello”) in chat and execution resumes. At this point, `input.type` is `"user"` and `input.content` is `"你好"`.

**Receiving a message and saving it are separate steps.** First, `task:receive()` passes the input to the Driver.

Once the reply is ready, `msg:user(input.content) + reply` combines the two messages into a sequence in that order. Then `block:append` appends them together to `recent`. The next time the counter reads the Block, it can count the message you just sent.

Look back at the first line of `listen`. We create the expression outside the loop but evaluate it inside `next_count`, which runs on every user message. The expression is always `recent`, but the messages it returns grow with the conversation.

## Part 3: Start the assistant

We have the code to count messages and reply. All we need now is an entry point. When you click **Start Agent** in the workbench, Margatroid passes the startup arguments you entered to `execute`. Here we'll create the Agent, set up the Blocks the chat interface reads, and finally call `listen(agent)`.

```lua
function configure()
    return {api_version = 1, timeout_ms = 0}
end

function execute(argument)
    assert(argument.node_name, "counter requires a named Agent")
    assert((argument.path or ".") == ".", "counter uses the workspace root")

    local ctx = margatroid.context
    local agent = margatroid:create_agent({
        node_name = argument.node_name,
        alias = argument.alias,
        project_root = ctx.project_root,
        config_path = ctx.resource_dir .. "/setting.toml",
        ui_path = ctx.resource_dir .. "/ui",
    })

    local config = agent:run(exc.config:get())
    if config.inference and next(config.inference) then
        agent:run(exc.inference:set_model(config.inference))
    end

    agent:run(exc.block:create({"history", "compact", "recent"}))
    agent:run(exc.driver:set_sync_payload({phase = "idle"}))
    agent:run(exc.driver:ready())
    margatroid.task:return_result({address = agent.address, task_id = ctx.task_id})

    listen(agent)
end
```

This code uses two directories. `ctx.project_root` is the project directory where the assistant works, `project` in our example. `ctx.resource_dir` is the directory containing the current `main.lua`, so the program looks for both the configuration and the UI in `local/counter/dev/`.

The counter writes messages only to `recent`. Why create `history` and `compact` too? Recall the expression the built-in chat interface uses to read the conversation:

```text
history + compact + recent
```

This expression reads three Blocks. If the first two are empty, the combined result is simply `recent`. If any of the three is missing, the whole expression fails to evaluate.

Take a closer look at the last few lines. `agent:run(exc.driver:ready())` tells Margatroid that the assistant is ready to receive messages. `task:return_result()` sends the assistant's address and task ID back to the caller that started it. That's the result of starting the assistant. Lua continues to the next line, `listen(agent)`.

That's also why `configure()` sets `timeout_ms = 0`. After each reply, we want the program to wait as long as it takes for your next message.

## Try counting two messages

Save `main.lua`, return to the workbench, and click **＋** next to `project`. Under **Driver**, select `driver:local/counter:dev`. Keep the default node name `counter` and working directory `.`, then click **Start Agent**.

<img src="images/11/agent.png" width="520" alt="Select driver:local/counter:dev in Add Agent">

Select `counter` on the left, click **Select model**, and choose the `deepseek` model you configured earlier. Send “你好” (“Hello”), then “再试一次” (“Try again”).

![counter receives two messages and identifies them as message 1 and message 2](images/11/chat.png)

Check **Calls** below the input box. It's still **0**. The chat interface we borrowed requires you to choose a model before you can send a message, but `listen(agent)` put together both replies itself.

This is what it means for **an Agent Driver to be programmable**. The built-in assistant in the previous chapter called the model twice to read a file. `counter` generates replies directly in Lua. You can even combine the two approaches in one `listen(agent)`: use Lua to answer “How many exchanges have we had?” and send the conversation to the model for a summary only when someone asks “What have we talked about?”

Open **Advanced → Context** and enter the slice expression from the previous chapter:

```text
recent[len-2:len]
```

Click **Evaluate**. You'll see exactly the `pair` written by the second call to `block:append`: first “再试一次” (“Try again”), then “这是你发来的第 2 条消息。” (“This is message number 2 from you.”).

![The two messages written by the last call to append](images/11/pair.png)

## Restart the Agent, then restore a snapshot

Switch to **Snapshots**, enter `two` in **Snapshot name (optional)**, and click **Create snapshot**. This snapshot contains both exchanges.

Close the panel and click **Ⅱ** next to `counter`. Wait for the green dot to turn gray, then click **▶** to start the same `counter` again. Send “重启后继续” (“Let's pick up where we left off”).

You'll see the reply from the start of this chapter:

> 这是你发来的第 3 条消息。 (“This is message number 3 from you.”)

On restart, `main.lua` runs from the beginning. The old Lua variables are gone. But when `block:create` encounters a Block with the same name, it keeps the messages already in it. That's why `next_count` can still find two `user` messages.

Now open **Advanced → Snapshots**, find `two.sqlite`, click **Restore**, and confirm. Once the conversation is back at the end of the second exchange, send “恢复后再发” (“Sending another message after restoring”).

Will the counter say this is message 3 or message 4?

> 这是你发来的第 3 条消息。 (“This is message number 3 from you.”)

This time the program kept running. What changed was `recent`. Restoring the snapshot took the conversation back to the end of the second exchange, so the counter saw only the first two exchanges.

## What if we divide the message count by 2?

Let's revisit that earlier question. As long as `recent` always alternates between one message from you and one reply from the counter, we can replace `next_count` from Part 1 with this version:

```lua
local function next_count(agent, recent)
    local messages = agent:run(exc.message:eval(recent))
    return messages:len() // 2 + 1
end
```

`messages:len()` gets just the number of messages. It saves us from converting the entire conversation to a Lua array and checking each entry. Save `main.lua`, restart `counter`, and send another message in the same conversation. The count will reach 4.

What if we tried this with the `assistant` from the previous chapter? You asked just one question about `note.txt`, and `recent` already had four messages. Ask another question and the shortcut would give you 3, even though it's only your second question.

## Write a tool for the counter

Now `counter` can tell you how many messages you've sent. What if you want to know how long the string “你好，Lua！” is?

You could get the answer by adding `utf8.len(input.content)` to `listen(agent)`. But if you also want a documentation assistant to check title lengths the same way, you can put the calculation in a separate tool both assistants can use.

Let's call it `text_length`. We'll write the tool, try it on its own, and then connect it to `counter`.

### A tool is a Lua program too

Under `tools` in the application directory, create `local/text-length/dev/` and add three files:

```text
~/.margatroid/tools/local/text-length/dev/
├── description.md
├── input.schema.json
└── main.lua
```

First, explain in `description.md` when to use the tool and what it returns. The model can read this description when choosing a tool. The example below says “Count the Unicode code points and UTF-8 bytes in a piece of text. Use this to check the length of titles, summaries, and similar text. Spaces and punctuation count too.”

```text
统计一段文字的 Unicode 码点数和 UTF-8 字节数。适用于检查标题、摘要等文本的长度。空格和标点也计入长度。
```

A **code point** is a number Unicode assigns to a character. For example, “你” takes one code point and three bytes in UTF-8. Some emoji consist of several code points.

Next, write `input.schema.json`. The tool takes just one argument, `text`, a string containing at least one character.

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

Finally, here's `main.lua` in the tool directory:

```lua
function configure()
    return {api_version = 1, timeout_ms = 5000}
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
    margatroid.task:finish(margatroid.task.self)
end
```

Just as it did when starting `counter`, Margatroid calls `configure` first and then `execute`. This time, `argument.text` comes from the `text` field the caller supplies. `utf8.len(text)` counts code points, while `#text` counts the bytes in the Lua string.

The two programs take different paths after returning their results. The Driver calls `return_result()` to report its startup information, then enters `listen(agent)` to wait for your message. The tool returns its calculation and calls `task:finish(margatroid.task.self)` to end the task. The next call starts a new task.

### Try the tool in the workbench

If you're using this chapter's chat interface, select the running `counter` and open **Advanced → Tools**. If you've already switched to the counter card from Chapter 12, you can try the tool on the built-in `assistant` instead. Expand **Import tool** on the left and enter these values:

| Field | Value |
| --- | --- |
| Alias | `text_length` |
| Locator | `tool:local/text-length:dev` |

**Locator** points to the tool resource on disk. **Alias** is the name the current assistant uses to call it.

Click **Import tool**, then select `text_length` on the left. On the right, you'll see an input field labeled `text`. Below it is the description from the schema, “要统计的文字” (“Text to measure”). Enter `你好，Lua！` and click **Call tool**.

```text
7 个码点，15 个字节
```

![The Tools panel shows the text argument, the call request, and the counts returned by the tool](images/11/tool-result.png)

That's 7 code points and 15 bytes. Each of “你”, “好”, “，”, and “！” takes three bytes, and each of the three letters in `Lua` takes one byte, for a total of 15 bytes.

Switch to **Context**. The contents of `recent` haven't changed since before the test call. The tool sent its result to the **Tools** panel. For the answer to appear in chat, the Driver needs to write the result to the conversation.

### Call the tool from the Driver

Go back to `agent-drivers/local/counter/dev/main.lua`. The tool you imported through the panel is available only to the currently running instance. To make it available every time `counter` starts, add this line in `execute()` after creating the Agent but before calling `agent:run(exc.driver:ready())`:

```lua
agent:run(exc.tools:import("tool:local/text-length:dev", "text_length"))
```

Margatroid reads the tool description and argument schema at import time and the Lua script at call time. If you edit `description.md` or `input.schema.json`, restart `counter` to import the tool again.

Next, **before** `local function listen(agent)`, add a function that passes some text to the tool and gets its answer back:

```lua
local function measure(agent, text, count)
    local request = msg:assistant({
        tool_calls = {{
            id = "length-" .. count,
            tool_name = "text_length",
            arguments = margatroid.data:encode("json", {text = text}),
        }},
    })
    local results = agent:run(exc.tools:call(request))
    local result = results[0]:to_table()
    if result.failed then return "统计失败：" .. result.content end
    return result.content
end
```

Remember the model's `read_file` request in [Chapter 10](10-message-expressions.md)? Our `request` has the same structure, but this time Lua supplies the tool name and arguments. `arguments` holds a JSON string. `encode` handles quotation marks and line breaks in the text.

The request doesn't go out until `agent:run` executes. If the host fails to execute it, it raises an exception. By contrast, `result.failed` means the individual tool reported a failure. The results form a sequence, so we use `results[0]` to get the first one.

Finally, in `listen(agent)`, keep `local count = next_count(agent, recent)` and replace the `local reply = ...` line immediately after it with:

```lua
local text = input.content:match("^/len%s+(.+)$")
local reply = msg:assistant(text and measure(agent, text, count)
    or ("这是你发来的第 " .. count .. " 条消息。"))
```

Save your changes, restart `counter`, and send this in chat:

> /len 你好，Lua！

This time, the result you saw in **Tools**, “7 个码点，15 个字节” (7 code points, 15 bytes), appears directly in the conversation. Send “接着数” (“Keep counting”) and the counter will reply as usual. The `/len` command counts as one input too.

The screenshot below uses a fresh `counter`, so “接着数” is message 2.

![After measuring text with /len, the counter resumes counting on the next message](images/11/tool-chat.png)

### Why does dividing by 2 still work?

Evaluate `recent[len-4:len]` in **Context**. The last two exchanges added four messages in total. `measure()` uses a tool request and a tool result internally, but only the text of the result ends up in `reply:content()`. Each exchange still writes just `input` and `reply` to `recent`.

The built-in Assistant needs the model to see the tool result, so it saves both the request and the result before calling the model again to generate an answer. Those are the two extra messages we saw when comparing the counting methods earlier.

You can also import the same `text_length` tool under **Advanced → Tools** in the built-in Assistant. Try asking, “How many UTF-8 bytes does the title ‘你好，Lua！’ take up?” This time, the model decides whether to call the tool based on its description. The `/len` syntax is specific to our `counter`.

## Have the counter call a model

When we wrote `/len`, we decided in Lua which tool to call and what text to pass it. Now let's ask a different kind of question:

> /ask Which title takes up more bytes in UTF-8, “你好，Lua！” or “你好，世界！”? How many more?

This time, we'll let the model pick out the two titles, decide how to use `text_length`, and give us the answer in one sentence.

Like `/len`, `/ask` is a command we defined for `counter`. With the built-in Assistant, you can simply ask in natural language.

### Choose a model for this exercise

In the lower-right corner of the `counter` chat box, select the `deepseek` model you configured in [Chapter 1](01-first-assistant.md), or choose another model that supports tool calls. Open **Info → Usage** and note the current value of **Inferences**.

Remember `agent:run(exc.inference:set_model(config.inference))` in `execute()`? It restores the last selected model on restart. These are the two lines that actually send the question to the model:

```lua
local infer = exc.inference:call(messages, {turn = turn})
local reply = agent:run(infer)
```

The first line describes the operation. The second sends `messages` to the current model. The service gets the model name, endpoint, and API key from the selected route. If you use an online service, your question, the descriptions of available tools, and subsequent tool results go to that service. The provider's billing rules apply.

For this exercise, use a practice node with only `text_length` imported. The loop below executes tool calls requested by the model, so this is a good place to test it first.

### Who runs the tools the model requests?

If the model answers directly, we put the answer in chat. If it first asks to measure the two titles, the Driver has an extra step: run the tool and send the results back to the model along with the request.

In `counter`'s `main.lua`, add this function immediately after the definition of `measure()` and before `listen(agent)`. It combines the two lines above into a single statement.

```lua
local function answer(agent, question, turn)
    local messages = msg:system("用中文简洁回答。统计文本长度时优先使用 text_length，按原文保留标点。")
        + msg:user(question)

    for step = 1, 3 do
        local reply = agent:run(exc.inference:call(messages, {turn = turn}))
        if reply:has_tool_calls() then
            if step == 3 then error("已达到本轮推理次数上限") end
            local results = agent:run(exc.tools:call(reply, {turn = turn}))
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

Notice `exc.tools:call(reply, {turn = turn})`. In `measure()`, we built `tool_calls` by hand. Here we use the model's `reply` directly. Since we imported `text_length` at startup, it's already in the Agent's tool list. The host runs the tool using the name and arguments the model supplied.

Suppose the model makes both requests at once. The second time we run `agent:run(exc.inference:call(messages, {turn = turn}))`, `messages` contains five messages:

```text
system       用中文简洁回答……
user         标题「你好，Lua！」和「你好，世界！」……
assistant    请求调用两次 text_length，分别传入两个标题
 tool_call   7 个码点，15 个字节
 tool_call   6 个码点，18 个字节
```

The system prompt asks for a concise answer in Chinese. The user asks about the two titles, and the assistant requests one measurement per title. The results are 7 code points and 15 bytes for the first title, and 6 code points and 18 bytes for the second.

This is the same process we reconstructed with message expressions in Chapter 10. `messages + reply + results` keeps the original question and lets the model match each result to its title using the call IDs.

The model might also request the two measurements separately. The example allows up to three model calls per question. The first two can request tools, leaving the third to give the final answer.

### Group the exchange into a turn

We passed the same `turn` to both the inference and tool calls above. That tells the host which turn's inference and tool calls to cancel when the user clicks stop in the workbench.

Add another function after `answer()`:

```lua
local function ask(agent, question)
    local turn = agent:run(exc.turn:start())
    local ok, reply = pcall(answer, agent, question, turn)
    agent:run(exc.turn:finish(turn))
    if ok then return reply end

    margatroid:log("error", tostring(reply))
    return nil
end
```

Here, `pcall` catches errors raised by `answer()`. Even if a request times out, execution can still reach `turn:finish()` and close the turn. If inference fails, open **Activity → Errors** in the upper-right corner to see why. `counter` can still receive the next message.

### Connect `/ask` to the chat box

Finally, replace the entire original `listen(agent)` function with the following code. Keep `next_count()`, `measure()`, `answer()`, and `ask()` above it and `execute()` below it.

```lua
local function listen(agent)
    local recent = msg:expression("recent")
    while true do
        local input = margatroid.task:receive()
        if type(input) == "table" and input.type == "user" then
            local question = input.content:match("^/ask%s+(.+)$")
            local reply
            if question then
                reply = ask(agent, question)
            else
                local count = next_count(agent, recent)
                local text = input.content:match("^/len%s+(.+)$")
                local content = text and measure(agent, text, count)
                    or ("这是你发来的第 " .. count .. " 条消息。")
                reply = msg:assistant(content)
            end
            if reply then
                local user = msg:user(input.content)
                agent:run(exc.block:append("recent", user + reply))
            end
        end
    end
end
```

This time, the `reply` returned by `ask()` is already a single assistant message. Combining it directly with the user message using `user + reply` preserves the model's response text, stop reason, and usage data together.

Save your changes, restart `counter`, and check that a model is selected in the lower-right corner. Send `/len 你好，Lua！` first, then the `/ask` question from the start of this section. The example's system prompt asks for a concise answer in Chinese. Here's the expected result in English so you can check the numbers:

> “你好，世界！” takes 18 bytes and “你好，Lua！” takes 15 bytes, so the first title takes 3 more bytes.

Open **Info → Usage** and compare **Inferences** with the value you noted earlier. `/len` runs the tool directly, so the count stays the same. If `/ask` gets the model to request both `text_length` calls at once and then answer on the next inference, the count goes up by 2. The actual increase depends on the steps the model chooses.

Look at **Context** again. In the example where the model measured both titles at once, it saw five messages on the second inference, yet `recent` gained only your question and the final reply for that exchange. The intermediate tool request and results stayed in `messages`, a local variable in `answer()`. The next `/ask` starts with the system prompt and a new question.

If you want the model to pick up where the previous exchange left off, change the initialization of `messages` in `answer()` as follows. Each `/ask` will now send the model the last two exchanges as well, including ordinary messages you sent to the counter:

```lua
local system = msg:system("用中文简洁回答。统计文本长度时优先使用 text_length。")
local refs = agent:run(exc.message:eval(msg:expression("recent[len-4:len]")))
local history = agent:run(exc.message:materialize(refs))
local user = msg:user(question)
local messages = system + history + user
```

Save and restart, then follow up on the last answer with “/ask Sort those two titles by byte count, smallest first.” This time, the model can read `history` to see what you mean by “those two titles.”

The same `counter` now has three ways to respond: Lua counts ordinary messages, `/len` calls a tool directly, and `/ask` lets the model decide how to answer. **The Driver decides when to call the model, which messages to show it, and which results to keep for the next turn.**

In the next chapter, we'll take advantage of the fact that `counter` writes one question and one answer at a time to build a card that displays just the last two messages.

---

[Previous: Messages, Blocks, and Expressions](10-message-expressions.md) · [Contents](README.md) · [Driver Interface Reference](reference-driver.md) · [Next: The WebSocket API and Custom UIs](12-driver-ui.md)
