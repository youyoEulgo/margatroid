# 第八章：多 Agent 协作

[English](../08-collaboration.md) · 简体中文

写 README 时，你可以直接说：

> 帮我把 README 翻译成英文，再检查一下拼写。

**平时说清楚目标就够了。** 模型会自行判断是直接完成、调用工具，还是请其他助手协作。需要委托时，它可以根据工作区里各个助手的介绍选择合适的对象。

本章特意写出工具名、助手地址和协作方式，方便你对照两边的对话，看看任务交给了谁、结果又是怎么送回来的。

| 想做的事 | 选择 | 结果在哪里 |
| --- | --- | --- |
| 把翻译交给已经在用的文档助手 | 委托同一工作区的 Agent | 译文自动送回发起委托的对话 |
| 让另一个助手从头看一遍标题 | 创建临时子代理 | 在侧栏查看，或请主助手读取结果 |

**子代理**：主助手为当前任务临时创建的助手。它有自己的对话，任务结束后就从侧栏移除。

## 1. 让文档助手介绍自己

打开 `project`，启动 `assistant` 和[第四章](04-workspace.md)里的文档助手，给两个助手各选一个模型。如果上次已将文档助手归档，可以按第四章的步骤新建一个。

选中文档助手，点击 **Info**，记下名字下面的地址。图里是 `/project/docs`。如果你把别名改成了「项目文档」，这里的地址仍是 `/project/docs`。

![文档助手的地址在 Info 页的名字下方](../images/08/info.png)

回到 **Driver**，在文档助手的对话里发送：

> 请用 agent_introduce 把你的职责登记为：负责 Margatroid 使用指南的英文翻译。委托时请附上中文原文，交付一版英文译文。

![文档助手登记职责和委托要求](../images/08/intro.png)

助手用 `agent_introduce` 登记后，同一工作区的其他助手就能查到它擅长什么、接任务时需要哪些材料。

`agent_introduce` 会常驻后台回答查询。Assistant 会把登记参数保存到 `initialization.custom`，下次启动时自动恢复介绍服务。`agent_list` 向这个任务请求介绍，不读取其他 Agent 的配置。如果介绍服务已停止或未及时响应，列表仍会显示该 Agent，只是不显示介绍。你仍然可以按地址向它委托任务。

## 2. 把一句话交给它翻译

切回左侧的 **assistant**，发送下面这句话。把 `/project/docs` 换成你刚才看到的地址。

> 请把“安装并启动 Margatroid”交给 /project/docs 翻译成英文。

看到「已把翻译任务交给文档助手」时，任务已经发出。你可以切到文档助手，展开 **Task received**。旁边的 `/project/assistant` 是发起委托的助手，卡片里是它交过来的任务。

![文档助手收到来自 /project/assistant 的翻译请求](../images/08/recipient.png)

回到 **assistant**。翻译完成后，这里会自动出现 **Task completed**。点击展开，就能看到 `/project/docs` 返回的原文。

![展开 Task completed 查看译文 Install and run Margatroid.](../images/08/expanded.png)

两个助手各有自己的对话记录。委托时把要处理的原文和交付要求一起说清楚，接手的助手就能直接开始工作。

## 3. 临时找个助手检查拼写

这次只想检查一句标题，可以直接在 **assistant** 里发送：

> 请创建一个临时子代理，帮我检查 README 标题“Getting Started with Margatroid”的英文拼写。先保留子代理，方便我查看。

展开左侧的 `project`。在 `assistant` 下面，带 **tmp** 标记、向右缩进的那一行就是新建的子代理。

<img src="../images/08/child.png" width="280" alt="assistant 下方带 tmp 标记的子代理">

点击这一行，查看子代理收到的任务和检查结果。

![子代理的对话从检查标题的任务开始](../images/08/childview.png)

子代理启动时沿用主助手当时的模型和推理参数，以这条任务说明开始一段新对话。需要补充要求时，回到主助手的对话里，请它转达。

## 4. 取回结果，结束子代理

看到检查结果后，选回 **assistant**，发送：

> 请读出子代理的检查结果，然后结束这个子代理。

![主助手取回拼写检查结果并结束任务](../images/08/finished.png)

展开工具记录，可以看到 `task_read` 取回的文字和 `task_finish` 返回的 `closed: true`。任务结束后，子代理从侧栏消失，主助手的对话里保留着检查结果。

---

[上一章：记忆与快照](07-memory.md) · [返回目录](README.md) · [下一章：Skill 与 MCP](09-extensions.md)
