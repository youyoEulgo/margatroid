# 第一章：启动你的第一个 Assistant

[English](../01-first-assistant.md) · 简体中文

## 1. 准备 API

以 DeepSeek 为例，登录 [DeepSeek 开放平台](https://platform.deepseek.com/api_keys)，创建一个 API Key，复制并保存到密码管理器。确认账户有可用余额。

**API Key**：模型服务用来识别你的账户、记录用量的密钥。请像保管密码一样保管它。

记下这三项，稍后会用到：

| 项目 | DeepSeek 示例 |
| --- | --- |
| API Key | `sk-0123456789abcdef0123456789abcdef`（示例，填写你自己的密钥） |
| 模型 ID | `deepseek-flash` |
| 服务地址 | `https://api.deepseek.com` |

模型 ID 和服务地址可以在 [DeepSeek API 文档](https://api-docs.deepseek.com/zh-cn/)中查到。

## 2. 准备工作目录

选择一个项目文件夹，复制它的完整路径，例如 Windows 上的 `D:\Projects\demo`，或 Linux 上的 `/home/me/demo`。助手会在这个目录里工作。第一次试用也可以新建一个空文件夹。

## 3. 安装并启动 Margatroid

打开[安装指南](install.md)，按你的操作系统选择安装方式。Windows 桌面端启动后会自动打开工作台。如果你从终端启动服务，请保持终端打开，在浏览器访问它显示的地址，默认为 [http://127.0.0.1:3939](http://127.0.0.1:3939)。

左上角显示 **Connected** 后，点击右上角的设置按钮。

如果习惯使用中文，在 **Connection → Language** 中选择 **简体中文**。设置会立即生效，无需重新连接。下文和截图使用英文界面。

![工作台右上角的设置按钮](../images/01/top.png)

## 4. 添加模型

选择 **Models**，点击 **Add route**。

- **Route id** 是你给模型起的名字，这里填 `deepseek`。
- **Provider** 选 `deepseek`，**API type** 选 `chat_completions`。
- 将第一步的模型 ID、服务地址和密钥分别填入 **Model name**、**Base URL** 和 **API key**。

![DeepSeek 模型配置示例](../images/01/model.png)

点击 **Save models**，看到 **Model configuration saved.** 后关闭设置。

## 5. 创建工作区

点击左侧 **Workspaces** 旁的 **+**。

![创建工作区的加号](../images/01/create.png)

在 **Workspace directory** 中粘贴第二步复制的文件夹路径，点击 **Create**。

![新建工作区，填写自己的项目目录](../images/01/workspace.png)

## 6. 启动 Assistant

把鼠标移到刚创建的工作区上，点击工作区名称右侧的 **+**。

![点击 project 这一行的加号添加 Agent](../images/01/add.png)

在 **Driver** 中选择 `driver:margatroid/assistant:dev`，点击 **Start Agent**。

**Driver**：决定助手如何处理消息的程序。这里选的是 Margatroid 自带的对话助手。

![选择内置 Assistant 并启动](../images/01/agent.png)

## 7. 开始对话

在左侧选中 **assistant**。点击输入框右下角的 **Select model**，选择刚才起的名字 `deepseek`。

![在对话框中选择 deepseek](../images/01/select.png)

输入一句话，点击蓝色的发送按钮。比如：

> 你好，请介绍一下你能帮我做什么。

![发送第一条消息](../images/01/send.png)

收到回复后，就可以开始使用了。

[下一章：认识 Margatroid](02-overview.md)
