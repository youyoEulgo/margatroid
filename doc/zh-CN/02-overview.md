# 第二章：认识 Margatroid

[English](../02-overview.md) · 简体中文

上一章，你和 Assistant 打了个招呼。这次请它读一份文件，看看它是怎么找到答案的。

## 1. 看看你正在和谁对话

打开工作台，在左侧选中上一章创建的 `assistant`。

![工作台左侧的 project 下选中了 assistant，右侧显示上一章的对话](../images/02/conversation.png)

左侧的 `project` 是你的工作区（Workspace），对应你选的项目文件夹。它下面的 `assistant` 就是刚才和你对话的 Agent。

**Agent**：在工作区里独立运行的助手，有自己的地址、设置和对话记录。

点击顶部的 **Info**，看看这个助手的资料。

![Info 面板展示 Agent 地址、所属工作区、当前模型和累计调用次数](../images/02/info.png)

- **`/project/assistant`** 是助手在 Margatroid 里的地址。同一个工作区可以有多个助手。
- **Model** 显示当前选用的模型。图中的 `deepseek` 是上一章填写的 **Route id**。
- **Usage → Inferences** 显示这个助手累计调用模型的次数。记一下你看到的数字，图里是 **1**。

## 2. 请 Assistant 读一份文件

在工作区对应的文件夹里新建一个纯文本文件，取名 `note.txt`。写入任意文字并保存。

例：note.txt
> Margatroid

平时直接问「`note.txt` 里写了什么？」就可以。模型会根据你的问题自行选择工具。

这次为了方便你对照工具记录，我们把工具名也写进问题里。回到工作台，点击顶部的 **Driver**，发送：

> 请用 read_file 读取 note.txt，告诉我内容是什么。

工具读到的内容会发给你选用的模型服务，练习时用这一行示例文字就够了。

![问题和回答之间出现了 1 tool call](../images/02/tool-call.png)

## 3. 看看答案从哪里来

点击回答上方的 **1 tool call**，再点击 **read_file**。

![展开 read_file，第一栏显示文件路径，第二栏显示实际读到的第一行文字](../images/02/tool-result.png)

`path` 是模型请求读取的文件名。下面的 `1` 是行号，后面的「Margatroid」是工具从文件里读到的原文。把它和你刚才保存的内容对照一下。

**模型**决定调用哪个工具，**工具**在你的电脑上执行具体操作。把问题交给模型、执行模型提出的工具调用、再把结果送回模型，这一连串步骤由 **Driver** 安排。你在上一章选的就是内置的 Assistant Driver。

## 4. 为什么问了一次，模型却调用了两次？

再点 **Info**，看看 **Usage → Inferences**。图里的数字从 **1** 变成了 **3**。

![读完文件后，Inferences 显示为 3](../images/02/usage.png)

这次对话里，模型第一次收到问题，提出读取 `note.txt`；第二次收到文件内容，回答「文件内容是 Margatroid」。

这一回合里，工具执行了 **1 次**，模型调用了 **2 次**。

**回合（Turn）**：助手从收到你的问题到完成这次回答的整个过程。

你的助手也可能先查看目录，再读取文件，每一步都可以在对话里展开查看。

回到 **Driver**，试着追问：

> 给这个项目写一句介绍。

![Assistant 沿用上一轮读到的项目名 Margatroid 写了一句介绍](../images/02/follow-up.png)

上一轮的文件内容已经在对话记忆里，模型可以直接用它继续。

---

[上一章：启动你的第一个 Assistant](01-first-assistant.md) · [返回目录](README.md) · [下一章：服务配置与访问控制](03-server.md)
