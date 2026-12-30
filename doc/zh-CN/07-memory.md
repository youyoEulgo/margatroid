# 第七章：记忆与快照

[English](../07-memory.md) · 简体中文

想试试另一种写法，又想保留现在的讨论进度？先给助手的记忆拍一张快照。下面用 README 的中英文标题试一次。

**快照**：助手在某一时刻保存的全部对话记忆。以后可以恢复到这一刻，接着聊。

## 1. 查看最近的对话

选中 `assistant`，发送：

> 给 Margatroid 的 README 起一个中文标题。

收到回答后，点击输入框下方的 **Advanced**。

![输入框下方的 Advanced 按钮](../images/07/advanced.png)

选择 **Context**。上方的 `recent` 是内置 Assistant 存放近期消息的地方。左侧列出消息，点击其中一条，右侧就会显示完整内容。

![Context 里选中了助手的回复，内容是 Margatroid 使用指南](../images/07/context.png)

图里有两条消息：`user` 是你发出的问题，`assistant` 是助手给出的标题「Margatroid 使用指南」。如果你沿用前几章的对话，往列表底部看就能找到这两条。

## 2. 保存中文标题这一版

切换到 **Snapshots**，在 **Snapshot name (optional)** 里填 `readme`，点击 **Create snapshot**。

![给快照取名 readme，点击 Snapshot](../images/07/save.png)

看到 `Snapshot created for all Blocks.` 就保存好了。记一下 `readme.sqlite` 对应的编号，图里是 **Snapshot 1**。

**Block**：一组按顺序存放的消息。保存提示里的 `all Blocks` 包括近期对话、历史和摘要。

## 3. 试试英文标题，再回到中文版

关闭 **Advanced**，接着发送：

> 把这个标题改成英文。

![对话中先后出现了中文和英文标题](../images/07/english.png)

现在想从中文标题继续写。等助手完成当前任务，打开 **Advanced → Snapshots**，找到 `readme.sqlite`，点击这一行右侧的 **Restore**。

![根据 readme.sqlite 找到对应的 Restore 按钮](../images/07/created.png)

确认框会显示快照编号。**恢复的范围是这个助手的全部消息 Block。** 项目文件、助手设置和累计模型用量保持现状，运行中的任务也会继续。如果助手已经把英文标题写进了 `README.md`，磁盘上的文件仍是英文版。

核对编号后确认。看到 `All Blocks restored.`，关闭面板，最后一条回答又是中文标题了。

![恢复后，对话回到中文标题](../images/07/chinese.png)

**英文版去哪了？** 恢复时，Margatroid 会把恢复前的对话另存为一份快照。图里新增的 **Snapshot 2** 就保留着英文标题。想沿着英文版继续讨论，恢复它即可。

![快照列表中同时保留 readme.sqlite 和恢复前自动保存的 snapshot_2.sqlite](../images/07/restored.png)

## 4. 对话变长后，怎么压缩记忆？

快照用来回到某个时间点。压缩则让助手带着早期讨论的摘要和最近的原文继续工作。

内置 Assistant 默认在上下文用量达到 **80%** 且有可压缩的早期消息时自动压缩。你也可以点击输入框左下角的 **+**，选择 **Compact context**。

<img src="../images/07/menu.png" width="375" alt="输入框加号菜单中的 Compact context">

压缩会调用模型生成摘要。摘要生成成功后，助手先保存快照，再整理记忆。对话里会出现 **Compact**，点击它可以查看摘要。

<img src="../images/07/compacted.png" width="380" alt="对话末尾出现可展开的 Compact 摘要">

如果看到 `No earlier context to compact`，说明当前对话还很短。默认会保留最近 16 条用户和助手消息，以及相关的工具结果。等对话再长一些就有早期内容可供压缩了。

## 5. 压缩后，为什么还能翻到原文？

打开 **Advanced → Context**，把 **Message expression** 里的 `recent` 换成下面这行，点击 **Evaluate**，再选中左侧第一条消息。

```text
history + compact + recent
```

这里的 `history`、`compact` 和 `recent` 一起组成对话界面展示的历史。第一条仍然是「给 Margatroid 的 README 起一个中文标题。」

![界面历史从最初的中文标题请求开始](../images/07/history.png)

再试一次，把表达式换成：

```text
compact + compact_saved + recent
```

这是助手交给模型的对话记忆。第一条变成了摘要，后面接着 `compact_saved` 保留的原文和压缩后新增的消息。

![模型使用的记忆从 README 讨论摘要开始](../images/07/input.png)

想核对当时的具体措辞，可以翻回对话原文。想知道助手接下来会参考哪些内容，可以查看第二个表达式的结果。

---

[上一章：工具与执行权限](06-tools.md) · [返回目录](README.md) · [下一章：多 Agent 协作](08-collaboration.md)
