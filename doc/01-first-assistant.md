# 第一章：启动你的第一个 Assistant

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

用文件管理器新建一个文件夹，或者选择一个已有的项目文件夹。复制它的完整路径，例如 `/path/to/your/project`。Assistant 会在这个目录里工作。

## 3. 安装并启动 Margatroid

在 Linux 或 macOS 上准备好 [Git](https://git-scm.com/downloads)、[Rust](https://rustup.rs/)、[Bun](https://bun.sh/) 和 Bash 3 及以上版本。

打开终端，依次运行以下命令，下载并安装 Margatroid：

```bash
git clone https://github.com/youyoEulgo/margatroid.git
cd margatroid
./install.sh
```

看到 **Installation complete** 后，运行以下命令启动服务。以后每次启动也用这条命令：

```bash
~/.local/bin/margatroid
```

保持终端窗口打开，在浏览器访问 [http://127.0.0.1:3939](http://127.0.0.1:3939)。

左上角显示 **Connected** 后，点击右上角的设置按钮。

![工作台右上角的设置按钮](images/01/top.png)

## 4. 添加模型

选择 **Models**，点击 **Add route**。

- **Route id** 是你给模型起的名字，这里填 `deepseek`。
- **Provider** 选 `deepseek`，**API type** 选 `chat_completions`。
- 将第一步的模型 ID、服务地址和密钥分别填入 **Model name**、**Base URL** 和 **API key**。

![DeepSeek 模型配置示例](images/01/model.png)

点击 **Save models**，看到 **Model configuration saved.** 后关闭设置。

## 5. 创建工作区

点击左侧 **Workspaces** 旁的 **+**。

![创建工作区的加号](images/01/create.png)

在 **Workspace directory** 中粘贴第二步复制的文件夹路径，点击 **Create**。

![新建工作区，填写自己的项目目录](images/01/workspace.png)

## 6. 启动 Assistant

把鼠标移到刚创建的工作区上，点击工作区名称右侧的 **+**。

![点击 project 这一行的加号添加 Agent](images/01/add.png)

在 **Driver** 中选择 `driver:margatroid/assistant:dev`，点击 **Start Agent**。

**Driver**：决定助手如何处理消息的程序。这里选的是 Margatroid 自带的对话助手。

![选择内置 Assistant 并启动](images/01/agent.png)

## 7. 开始对话

在左侧选中 **assistant**。点击输入框右下角的 **Select model**，选择刚才起的名字 `deepseek`。

![在对话框中选择 deepseek](images/01/select.png)

输入一句话，点击蓝色的发送按钮。比如：

> 你好，请介绍一下你能帮我做什么。

![发送第一条消息](images/01/send.png)

收到回复后，就可以开始使用了。

[下一章：认识 Margatroid](02-overview.md)
