# Chapter 8: Multi-Agent Collaboration

[简体中文](zh-CN/08-collaboration.md)

When working on a README, you can simply say:

> Translate the README into English, then check the spelling.

**Usually, all you need to do is state your goal.** The model decides whether to do the work itself, call tools, or ask other assistants for help. When delegating, it can use the introductions published by assistants in the workspace to choose the right one.

This chapter spells out tool names, assistant addresses, and ways to collaborate so you can compare both conversations and see who received a task and how the result came back.

| What you want to do | Approach | Where to find the result |
| --- | --- | --- |
| Give the translation to your existing documentation assistant | Delegate to an Agent in the same workspace | The translation automatically returns to the conversation where you delegated the task. |
| Get a fresh pair of eyes on a title | Create a temporary subagent | Open it in the sidebar or ask the main assistant to read the result. |

**Subagent**: A temporary assistant the main assistant creates for the current task. It has its own conversation and disappears from the sidebar when the task ends.

## 1. Ask the documentation assistant to introduce itself

Open `project`, start `assistant` and the documentation assistant from [Chapter 4](04-workspace.md), and select a model for each. If you archived the documentation assistant last time, follow the steps in Chapter 4 to create a new one.

Select the documentation assistant, click **Info**, and note the address below its name. In the screenshot, it's `/project/docs`. Even if you changed the alias to 项目文档 (Project Documentation), the address is still `/project/docs`.

![The documentation assistant's address appears below its name in Info](images/08/info.png)

Return to **Driver** and send this in the documentation assistant's conversation:

> Please use agent_introduce to register your role: You translate the Margatroid User Guide into English. Ask anyone delegating a task to include the Chinese source text. Deliver one English translation.

![The documentation assistant registers its role and delegation requirements](images/08/intro.png)

Once the assistant registers with `agent_introduce`, other assistants in the same workspace can look up its specialties and what it needs to take on a task.

`agent_introduce` stays active to answer queries. The Assistant saves the registration in `initialization.custom` and starts the service again on restart. `agent_list` requests the description from that task, not from the other Agent’s configuration. If the service stops or does not reply in time, the Agent still appears without a description. You can still delegate to its address.

## 2. Delegate a sentence for translation

Switch back to **assistant** on the left and send the following, replacing `/project/docs` with the address you noted earlier.

> Please ask /project/docs to translate “安装并启动 Margatroid” into English.

When you see “I've sent the translation task to the documentation assistant,” the task is on its way. Switch to the documentation assistant and expand **Task received**. The adjacent address, `/project/assistant`, identifies the sender. The card contains the task it sent.

![The documentation assistant receives a translation request from /project/assistant](images/08/recipient.png)

Return to **assistant**. Once the translation is ready, **Task completed** appears here automatically. Expand it to see the exact text returned by `/project/docs`.

![Expand Task completed to see the translation: Install and run Margatroid.](images/08/expanded.png)

Each assistant has its own conversation history. When delegating, include both the source text and what you want back so the receiving assistant can start right away.

## 3. Ask a temporary assistant to check spelling

This time you only need to check one title. Send this directly to **assistant**:

> Please create a temporary subagent to check the English spelling of the README title “Getting Started with Margatroid”. Keep the subagent open for now so I can take a look.

Expand `project` on the left. The indented row marked **tmp** under `assistant` is the new subagent.

<img src="images/08/child.png" width="280" alt="Subagent marked tmp under assistant">

Click that row to see the task the subagent received and the result of its check.

![The subagent's conversation begins with the task of checking the title](images/08/childview.png)

The subagent starts with the main assistant's current model and inference settings. Its task instructions begin a fresh conversation. If you need to add requirements, return to the main conversation and ask the assistant to pass them along.

## 4. Retrieve the result and close the subagent

Once you see the result, select **assistant** again and send:

> Please read back the subagent's spelling check result, then close the subagent.

![The main assistant retrieves the spelling check result and ends the task](images/08/finished.png)

Expand the tool calls to see the text retrieved by `task_read` and the `closed: true` response from `task_finish`. When the task ends, the subagent disappears from the sidebar, but the result stays in the main assistant's conversation.

---

[Previous: Memory and Snapshots](07-memory.md) · [Contents](../README.md) · [Next: Skills and MCP](09-extensions.md)
