# 第四章：管理工作区与 Agent

[English](../04-workspace.md) · 简体中文

假设你正在给 `project` 写文档，想把写文档的对话和日常讨论分开。可以在 `project` 里再创建一个助手，把它的工作目录设为项目里的 `doc` 文件夹。

**工作目录**：助手查找文件时的起点。把它设为 `doc` 后，助手就会从这个文件夹里找 `README.md`。

## 1. 在哪里添加助手？

左侧有两个 **+**。换一个项目时，点 **Workspaces** 旁的 **+**，选择新项目的目录。给当前项目添加助手时，点项目名称旁的 **+**。

这次先用文件管理器打开 `project`，找到或新建 `doc` 文件夹。然后回到工作台，把鼠标移到 `project` 上，点击这一行的 **+**。

<img src="../images/04/add.png" width="280" alt="点击 project 旁的加号">

## 2. 设置名字和工作目录

在 **Add Agent** 窗口选择 `driver:margatroid/assistant:dev`，展开 **Advanced options**，照下图填写：

<img src="../images/04/new.png" width="580" alt="节点名填 docs，别名填文档助手，工作目录填 doc">

| 字段 | 示例 | 用途 |
| --- | --- | --- |
| Node name | `docs` | 组成助手地址 `/project/docs`，在这个工作区里取一个独立的名字 |
| Alias | `文档助手` | 显示在左侧列表里，方便你辨认 |
| Sub working directory | `doc` | 相对于工作区的目录。填 `doc` 表示从 `project/doc` 开始工作，填 `.` 表示从项目根目录开始 |

点击 **Start Agent**。在左侧选中 **文档助手**，再点顶部的 **Info**。这里可以同时看到它的别名和地址。

![project 下有两个助手，文档助手的地址为 /project/docs](../images/04/address.png)

回到 **Driver**，点击 **Select model**，选择第一章配置的 `deepseek`。试着发一句：

> 帮我给安装说明起个标题。

收到回复后，在 `assistant` 和「文档助手」之间切换。两个助手各自保留对话记录。

## 3. 修改显示名称

点击「文档助手」右侧的 **… → Rename alias**，把别名改成 `项目文档`，点击 **Save**。

<img src="../images/04/menu.png" width="280" alt="打开文档助手右侧的菜单，选择 Rename alias"> <img src="../images/04/rename.png" width="280" alt="输入项目文档并点击 Save">

左侧显示「项目文档」，地址仍是 `/project/docs`。工作区的显示名称也可以通过 `project` 右侧的 **… → Rename alias** 修改。

## 4. 停止和重新启动

等助手完成手头的工作，点击「项目文档」右侧的 **Ⅱ**（Stop agent）。等左侧的绿点变灰，右侧的按钮变成 **▶**（Start agent），再点它重新启动。

<img src="../images/04/stop.png" width="280" alt="运行中的助手显示绿点和停止按钮"> <img src="../images/04/restart.png" width="280" alt="停止后的助手显示灰点和启动按钮">

绿点重新亮起后，选中「项目文档」。刚才讨论安装说明的对话还在，可以接着聊。

![重新启动后，项目文档仍显示刚才的对话](../images/04/resumed.png)

### 把助手带到另一个工作区

停止普通助手，点击右侧 **… → Export agent**，把 `.mga` 文件保存在本机。Windows、macOS 和 Linux 桌面端都会弹出对话框，可选择保存位置和文件名。网页端支持文件选择器的浏览器会询问保存位置，其他浏览器按下载设置保存。原助手继续留在原工作区。

**只导入来源可信的 `.mga` 包。** 导入后会启动助手，内置 Assistant 会自动执行自定义初始化项（`initialization.custom`），可能调用工具或启动外部程序。包文件只压缩、不加密。配置覆盖可能包含凭据，日志、快照和消息页也可能含有已从对话中移除的敏感内容。

在目标工作区点击 **+ → Add Agent → Advanced options**，从 **Import agent package (.mga)** 选择文件。工作台会匹配目标机安装的 Driver。沿用自动分配的新节点名和别名，或自行填写，再选择目标项目中已有的子目录。提交后，工作台用新登记启动这个助手。若提示已导入但启动失败，检查资源后启动已登记的节点即可。

包中包含对话、快照、日志、用量和 Agent 的配置覆盖。未覆盖的字段使用目标机 Driver 的默认值。含 v11 数据库的旧包仍可导入，但需[手动升级](13-data.md)到 v12 才能启动。

在 **Info** 核对新地址和聊天历史。看到 **Select model** 时，选择本机的模型路由。按需在本机重新配置扩展、凭据与执行权限。项目文件单独迁移，历史消息中的路径和图片链接保留原文。

## 5. 归档用完的助手（可选）

以后还要接着聊的助手，停在上一步即可。项目结束时，可以把对应的助手归档。

点击助手右侧的 **… → Archive agent** 开始归档。左侧显示 **Agent archived.** 后，助手从列表中移除。

Margatroid 保留归档数据。你可以把原来的节点名 `docs` 交给新助手，从一段新对话开始。

<img src="../images/04/archived.png" width="280" alt="归档完成，project 下只剩原来的 assistant">

工作区菜单里的 **Delete workspace** 作用于整个工作区。确认删除后，Margatroid 会清除该工作区管理的全部 Agent 数据，包括归档。项目文件夹和其中的文件保留在原处。

---

[上一章：服务配置与访问控制](03-server.md) · [下一章：模型与推理](05-models.md) · [返回目录](README.md)
