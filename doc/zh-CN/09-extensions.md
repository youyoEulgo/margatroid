# 第九章：Skill 与 MCP

[English](../09-extensions.md) · 简体中文

想让助手按照项目规范审阅代码，可以把规范写成一份 Skill。想让它查询工单、日历或其他系统里的实时数据，可以接入 MCP 服务。

**MCP**：让助手发现并调用外部工具的通信协议。提供这些工具的程序就叫 MCP 服务。

## 1. 给助手添加一份 Skill

**Skill**：一份给模型看的操作指南，说明遇到某类任务时该怎么做。

Margatroid 的使用与开发指南打包在一份英文 Skill 里，名称是 `margatroid-guide`。打开 `~/.margatroid/skills/margatroid/`，把整个 `margatroid-guide` 文件夹复制到第一章的 `project` 目录。使用自定义应用目录时，从 `$MARGATROID_HOME/skills/margatroid/` 进入。

下面列出入口和几份常用附件：

```text
project/
└── margatroid-guide/
    ├── SKILL.md
    └── references/
        ├── server.md
        ├── models.md
        ├── tools.md
        ├── driver.md
        └── …
```

在工作台选中以 `project` 为工作目录的 `assistant`，发送：

> 请给当前助手注册这个 Skill：margatroid-guide/SKILL.md

展开 `skill_register` 的调用记录，查看返回的 `alias` 和 `files`。`alias` 是工具名 `margatroid-guide`，`files` 列出了入口和各领域的参考文件。在 **Resources Panel → Tools** 里可以看到这个工具。

也可以直接提供已安装的 `SKILL.md` 的绝对路径。注册后请保留整个目录，助手会从注册的位置读取文件。

## 2. 让助手带你操作

像平时一样用中文提问：

> 我想用手机访问电脑上的 Margatroid，第一步做什么？

模型能看到 `margatroid-guide` 的介绍和可选文件列表。它可以直接读取服务配置，结合你的问题用中文回答。展开工具记录，可以查看这次调用的参数。例如：

```json
{"path":"references/server.md"}
```

再问「帮我写个统计文本长度的 Lua 工具」，同一个工具传入 `{"path":"references/tools.md"}` 就能读到工具目录、参数定义、实现代码和测试方法。

每次调用读取一份文件。传入 `{}` 读取 `SKILL.md` 中的领域索引和常用操作，传入 `path` 直接读取指定的参考文件。新增附件后，重启已保存注册设置的助手即可刷新文件清单。

## 3. 接入一个 MCP 服务

先从你使用的 MCP 服务里找到连接方式和地址。这里以一台运行在本机的示例时间服务为例。它提供 `now` 工具，可以查询指定时区的当前时间。

| 需要的信息 | 本章示例 |
| --- | --- |
| 连接方式 | HTTP |
| 服务地址 | `http://127.0.0.1:8307/mcp` |
| 工具名前缀 | `time_`，由你取名 |

`8307` 是演示用的时间服务端口。实际操作时，请先启动自己的 MCP 服务，再把下面的地址换成它提供的地址。`127.0.0.1` 指运行 Margatroid 的电脑。

> 请给当前助手接入一个 HTTP MCP 服务，工具名前缀用 time_，地址是 http://127.0.0.1:8307/mcp

展开 `mcp_register`，看返回的 `aliases`。示例里有两个名字：

- `time_now`：时间服务提供的 `now` 工具，加上了你指定的前缀。
- `time_update`：Margatroid 提供的连接更新工具，例如服务换了地址时可以用它重新连接。

![mcp_register 返回连接任务 ID 和两个工具名](../images/09/mcp.png)

有些 MCP 服务提供的是一条启动命令。这种连接方式叫 **stdio**。确认程序来源和启动参数后，可以把服务商提供的命令交给助手，说明「请用 stdio 方式接入这个 MCP 服务」。

## 4. 试用新工具

接入时间服务后，直接问：

> 现在上海几点了？

展开回答上方的工具记录。图里助手把 `Asia/Shanghai` 交给 `time_now`，服务返回了查询时的当地时间。

![time_now 查询上海时区并返回 21:53:49](../images/09/time.png)

如果你接入的是其他服务，可以先问「刚接入的服务提供了哪些工具？」再挑一个查询类工具试用。

## 5. 下次启动时会发生什么？

注册成功并保存启动设置后，这个助手会在下次启动时重新加载 Skill、连接 MCP 服务。你可以在 **Resources Panel → Tools** 里核对工具名。

<img src="../images/09/restart.png" width="368" alt="重新启动助手后，工具列表里仍有 time_now 和 time_update">

Assistant 先执行 `initialization.builtin`，再执行 `initialization.custom`。两个数组的条目格式相同，分别覆盖。内置的 MCP、Skill 和自我介绍不会自动写入 `custom`。显式更新内置 MCP 连接时，当前 Agent 会覆盖整个 `builtin` 数组。

Server 启动时将 `MARGATROID_HOME/bin` 放在自身 `PATH` 的最前面。即使不使用 Wrapper，也可以直接按名称启动该目录里的 stdio MCP 服务，不会修改系统 `PATH`。

**Advanced → Configuration** 编辑的是合并后的有效 TOML，不会改写 Driver 文件。保存时只记录字段值的变化，不保留注释和格式。`initialization.custom` 是数组，修改时会整组替换，请保留仍需使用的条目。[导出的包](04-workspace.md)会携带这些配置覆盖，包括启动参数中的凭据。

启动时遇到问题，可以按注册类型检查：

- Skill：核对 `SKILL.md` 的位置。
- HTTP MCP：确认服务地址和运行状态。
- 注册结果提示仅本次会话生效：检查 **Advanced → Configuration** 里的 `initialization.custom`。

---

[上一章：多 Agent 协作](08-collaboration.md) · [返回目录](README.md) · [进入开发文档：消息、Block 与表达式](10-message-expressions.md)
