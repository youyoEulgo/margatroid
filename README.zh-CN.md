# Margatroid

[English](README.md) · 简体中文

Margatroid 是一个在本机运行的 AI 助手框架。选一个项目目录，接入你常用的模型，就可以在浏览器或桌面端让助手读代码、修改文件、运行命令。

## 特点

- 把助手导出为 `.mga` 文件，换台电脑继续对话。
- 用快照保存助手状态，随时回到之前的节点。
- 让多个助手在同一项目中分工协作，各自保留设置和对话记录。
- 为每个助手单独选择模型、配置工具权限。
- 通过 MCP 和 Skill 扩展助手能力。
- 用 Lua 编写 Driver，自定义助手的工作方式。
- 通过浏览器或 Windows、macOS、Linux 桌面端访问同一台服务器。

## 开始使用

1. [安装并启动 Margatroid](doc/zh-CN/install.md)，在工作台右上角打开 **Settings → Models**，添加模型。
2. 点击 **Workspaces** 旁的 **+**，填入项目目录的完整路径，创建工作区。
3. 点击工作区名称旁的 **+**，启动 **Assistant**。在对话框下方选择模型，试着问：“这个项目从哪个文件开始运行？”

第一次配置模型？[图文教程](doc/zh-CN/01-first-assistant.md) 以 DeepSeek 为例，从申请 API Key 讲到收到第一条回复。

在 **Settings → Connection → Language** 中选择 **简体中文**，即可切换界面语言，不会修改对话内容。

## 文档

- [使用指南](doc/zh-CN/README.md#快速上手)：管理工作区、设置工具权限、让多个助手协作。
- [开发指南](doc/zh-CN/README.md#开发文档)：用 Lua 编写 Driver，或通过 WebSocket 接入自己的客户端。
- [接口参考](doc/zh-CN/README.md#接口参考)：查阅消息格式、Lua API 和 WebSocket 协议。

## 许可证

[代码：MIT](LICENSE) · [第三方声明](NOTICE) · [图标与插画](licenses/ARTWORK.md)

角色图标是 youyoEulgo 绘制的《东方 Project》爱丽丝·玛格特洛依德非官方二创，原作：ZUN / 上海アリス幻樂団。
