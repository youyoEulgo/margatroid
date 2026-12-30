# Chapter 10: Messages, Blocks, and Expressions

[简体中文](../10-message-expressions.md)

In [Chapter 2](02-overview.md), we asked the assistant to read `note.txt`. You asked one question, but the assistant called the model twice.

On the first call, the model asked to read the file. On the second, it could tell you what the file said.

**What exactly did the assistant send the model on the second call that it hadn't sent on the first?**

Let's pull up the messages for each call and compare them side by side.

## Find the file read in the conversation

In your `project` directory, create a file named `note.txt` containing just one line: `Margatroid`. Select the built-in `assistant` and send this message:

> Please use read_file to read note.txt and tell me what it says.

Once the assistant replies, open **Advanced → Context** below the input box. The **Message expression** field at the top contains `recent`, and the list on the left shows your recent conversation.

A **Block** is a named collection of messages stored in order. The built-in assistant keeps recent conversation in a Block called `recent`.

The screenshot shows a fresh assistant. If you're continuing an earlier conversation, start at the bottom of the list and work your way up to the question you just asked.

![Four messages in recent, with the file contents returned by read_file on the right](../images/10/recent.png)

From your question to the assistant's answer, the screenshot shows four messages:

| Position | Type | Content |
| --- | --- | --- |
| #0 | `user` | You ask what's in `note.txt`. |
| #1 | `assistant` | The model requests a call to `read_file` to read `note.txt`. |
| #2 | `tool_call` | `read_file` returns the file contents: `Margatroid`. |
| #3 | `assistant` | The model replies, “The file contains Margatroid.” |

Click **#1 · assistant**. The body of this message may be empty. Expand **Raw JSON · read only** on the right and look in `tool_calls` for the tool the model requested and the arguments it supplied.

Now click **#2 · tool_call**. The right pane shows the exact text the tool read. In the chat view, both messages appear under a single **1 tool call** entry.

## Select one of the four messages

Start with the easiest one to recognize: the final answer. Replace `recent` in **Message expression** with the following line and click **Evaluate**:

```text
recent[len-1]
```

![Only the final answer remains in the list after entering recent[len-1]](../images/10/last.png)

The line you just entered is a **message expression**.

**Message expressions** are Margatroid's language for selecting and combining messages. Here, `recent` tells Margatroid where to look, and `len-1` in brackets tells it which message to read.

Why subtract 1? In the screenshot, `recent` holds four messages, so `len` is 4. Positions start at 0, making the last position 3.

| Message | Your question | Read request | File contents | Final answer |
| --- | --- | --- | --- | --- |
| Index | `0` | `1` | `2` | `3` |
| Index relative to length | `len-4` | `len-3` | `len-2` | `len-1` |

Now change `len-1` to `len-2` and click **Evaluate** again. You should see the original text of the file.

Notice the numbering on the left. Both the answer you saw earlier and the file contents you see now are labeled **#0** because each query returned just one message. Change the field back to `recent` and click **Reload**. All four messages are still in their original positions.

## Which two messages did the second call add?

By the time the assistant first called the model, it already had your question. By the second call, it also had a read request and a tool result. The final answer, “The file contains Margatroid,” came *from* the second call.

The two new messages are the middle rows of the table. Here's how to select both at once:

```text
recent[len-3:len-1]
```

A **slice** selects a consecutive range of messages from a list. Put the start and end positions on either side of the colon. The slice includes the start but stops just before the end.

In the screenshot, `len` is 4, so this expression is equivalent to `recent[1:3]`. It starts at #1, takes #1 and #2, and stops before #3.

![The slice shows the assistant's read request followed by the file contents returned by the tool](../images/10/pair.png)

The list now shows just the two messages for this tool call. Expand **Raw JSON · read only** for each and compare these fields:

- In the first message (`assistant`), find the `id` of this call in the `tool_calls` array.
- In the second message (`tool_call`), find `tool_call_id`.

The values match. If you ask the assistant to read both `note.txt` and `README.md`, the model can request both reads in one `assistant` message. Each request has its own `id`. Match the `tool_call_id` in a result to the request's `id` to tell which file the result came from.

That's also why you might see five or more messages. **Slices select messages by position.** Find the actual positions in `recent` first, then adjust the start and end of your slice.

## Reconstruct what the model saw on each call

Let's look at the exchange from another angle. If you just want to show someone the question and answer, keep the first and last messages and skip the file read in between. Use `+` to join the two nonadjacent messages:

```text
recent[len-4] + recent[len-1]
```

![The combined list shows only the user's question and the assistant's final answer](../images/10/join.png)

Those two messages work well for a human reader. To reconstruct what the model saw, we need to remove the final answer and put the tool request and result back in.

Using the fresh assistant in the screenshot, enter this in **Message expression**:

```text
@message:margatroid/assistant-soul:dev + recent[0:1]
```

The list now has two messages: a `system` message followed by your question. Click the first one to read the built-in assistant's default system prompt.

A **message resource** is a collection of messages stored outside the conversation that you can retrieve by address. Use `@` to reference it in a message expression. Here we're using the resource specified by `messages.soul` in the built-in Assistant's default configuration.

That's the message list for the first call. Now change just one number: move the end of the slice from `1` to `3`.

```text
@message:margatroid/assistant-soul:dev + recent[0:3]
```

This time the model sees four messages. Compare the two lists side by side:

| First call | Second call |
| --- | --- |
| System prompt | System prompt |
| Your question | Your question |
| | The model's read request |
| | The file contents returned by the tool |

The second call included the original question along with the model's own request and the corresponding result. Now the model had what it needed to answer.

If `recent` contains earlier conversation that you want to include, count back from the end. Assuming this exchange took exactly four messages and the conversation hasn't been compacted yet:

- For the first call, use `recent[0:len-3]` to include everything through your question.
- For the second, use `recent[0:len-1]` to include everything through the file contents returned by the tool.

## Which Blocks do the chat view and the model read?

Both calls above drew their conversation from `recent`. Remember what happened after memory compaction in [Chapter 7](07-memory.md)? You could still scroll back to the first message in chat, but the assistant went on to use a summary and the most recent messages in full.

Now that we know how to use `+`, we can see how the built-in assistant puts together these two views. First, here's the conversation you see in chat:

```text
history + compact + recent
```

And here are the messages the assistant prepares for the next model call by default:

```text
@message:margatroid/assistant-soul:dev + compact + compact_saved + recent
```

![Before the first compaction, the system prompt and the four messages above make five messages in all](../images/10/full.png)

If you're still using the fresh assistant, the second expression returns just five messages: the system prompt and the complete exchange. At this point, `history`, `compact`, and `compact_saved` are all empty.

Suppose you keep chatting until the assistant compacts the conversation for the first time. What happens to that first message, “Please use read_file to read note.txt”?

- Open `history` to find the original conversation from before compaction. This is what lets you scroll back in chat.
- Open `compact` to read the model's summary. It might say only that the project is called Margatroid.
- Open `compact_saved` to see the last few messages that compaction specifically kept in full. You'll find older messages in `history`.
- Send another message. It and the new reply will appear in `recent`.

The messages in `compact_saved` are also in `history`. That's why we include `compact_saved` when preparing messages for the model but leave it out of the chat view. Otherwise, you'd see those messages twice.

If the same message appears in two Blocks, does it take up twice the space on disk? Here, both Blocks record the same message page ID, so the body is stored only once. If you edit the message in one Block, Margatroid writes the new content to a new page and replaces the ID only in that Block. The other Block still reads the original text.

This illustrates a useful feature of message expressions: **you can decide how to store messages separately from which ones to use each time.** For example, try `compact + recent[len-2:len]` to see what the assistant would get if it read only the summary and the last two messages. The query changes only what the panel displays. It leaves the conversation and the assistant's inference settings untouched.

### Read just the latest page

Suppose the assistant has just compacted the conversation. You ask another question and get a direct answer. Those are the only two messages in `recent`. Where should the chat view look for the last 50 messages?

Put parentheses around the expression for the chat view, then take the last 50 messages:

```text
(history + compact + recent)[len-50:len]
```

Here, `len` is the combined length of all three Blocks. Even if `recent` has just two messages, the slice can reach back into the summary and history. If there are fewer than 50 messages in total, it returns all of them.

Try removing the parentheses:

```text
history + compact + recent[len-50:len]
```

Now the slice applies only to `recent`. You get all of `history` and `compact` in full. The longer the history, the more obvious the difference.

To go back one more page, use the start of the last slice as the end of this one:

```text
(history + compact + recent)[len-100:len-50]
```

If a new message arrives between reads, `len` increases by 1. The last message on the older page will overlap with the first message on the page you just read. If that happens, use `[len-100:len]` to reread both pages at once and update the list with the new results.

## Read messages from a Driver

So far we've been clicking **Evaluate** manually in **Context**. A Driver can use the same expressions in Lua. For example, here's how to check the type of the last message in `recent` whenever new input arrives:

```lua
local exc = margatroid.execution
local tail = margatroid.message:expression("recent[len-1:len]")

local function last_kind(agent)
    local refs = agent:run(exc.message:eval(tail))
    if refs:empty() then return nil end
    return agent:run(exc.message:materialize(refs[0])):kind()
end
```

There's a small difference here. Earlier we used `recent[len-1]` to get the last message. Here we use the slice `recent[len-1:len]` instead. A fresh assistant starts with an empty `recent`. An index would be out of bounds, but a slice returns an empty list, which the function can detect with `empty()`.

You only need to create `tail` once. Each call to `agent:run(exc.message:eval(tail))` is like clicking **Evaluate** again: it reads `recent` as it stands at that moment. A result obtained at startup would contain only the messages present then.

In the next chapter, we'll use this technique to build a counter. Every time you send a message, it will read `recent`, count how many messages you've already sent, and save your new question and its reply together.

---

[Previous: Skills and MCP](09-extensions.md) · [Contents](README.md) · [Messages and Expressions Reference](reference-messages.md) · [Next: Writing a Driver in Lua](11-lua-driver.md)
