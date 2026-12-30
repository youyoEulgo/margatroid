# Margatroid 文档

[English](../README.md) · 简体中文 · [项目介绍](../../README.zh-CN.md)

## 快速上手

第一次使用请从第 1 章开始。如果只想查安装命令、更新方法或数据目录，请看[安装指南](install.md)。

1. [启动你的第一个 Assistant](01-first-assistant.md) — 安装、配置模型、开始对话
2. [认识 Margatroid](02-overview.md) — 从一次文件读取了解助手怎样工作
3. [服务配置与访问控制](03-server.md) — 修改监听端口，允许其他设备连接
4. [管理工作区与 Agent](04-workspace.md) — 分配项目目录，管理多个助手
5. [模型与推理](05-models.md) — 切换路由、思考模式和用量统计
6. [工具与执行权限](06-tools.md) — 查看调用记录，选择沙箱
7. [记忆与快照](07-memory.md) — 保存、恢复和压缩对话
8. [多 Agent 协作](08-collaboration.md) — 委托任务和使用临时子代理
9. [Skill 与 MCP](09-extensions.md) — 添加操作指南和外部工具

## 开发文档

面向需要定制 Agent 行为、开发 Driver UI 或接入独立客户端的开发者。示例使用运行中的 Margatroid 服务和独立测试工作区。按开发方向选读即可，Lua 和前端示例分别假定你熟悉对应语言。

### 教程

| 从哪里开始 | 实现目标 | 前置条件 |
| --- | --- | --- |
| [10. 消息、Block 与表达式](10-message-expressions.md) | 重建一次工具调用，区分展示历史和推理输入 | 一个已有对话的 Assistant |
| [11. 用 Lua 写一个 Driver](11-lua-driver.md) | 实现可重启的 `counter`，[编写工具](11-lua-driver.md#给计数器写一个工具)，[调用模型](11-lua-driver.md#让计数器调用模型) | Lua、消息序列语义 |
| [12. WebSocket API 与自定义 UI](12-driver-ui.md) | 对接 `counter`，处理异步投递、失效通知和重读 | 浏览器 JavaScript；独立客户端可直接查协议 |
| [13. 消息存储与写时重定向（RoW）](13-data.md) | 追踪消息页的共享、编辑、删除和快照恢复 | Block 和 消息表达式；可选 SQLite 只读查询 |
| [14. 架构导读](14-architecture.md) | 跟踪一条消息从浏览器到 Lua、存储和两个页面的全过程 | `counter` 示例；运行集成测试时使用 Rust |

### 接口参考

| 查询内容 | 入口 |
| --- | --- |
| 消息字段、表达式语法、求值、推理与工具调用 | [消息与表达式参考](reference-messages.md) |
| Driver 入口、任务、工具导入、配置、Block、快照与回合 | [Lua Driver 参考](reference-driver.md) |
| `margatroid` 全局对象、任务、文件、进程、HTTP | [Lua 宿主 API](../../crates/margatroid/lua_runtime/README.md) |
| 客户端注册、请求参数、返回字段、推送和版本冲突 | [WebSocket API](reference-websocket.md#接口目录) |
| 工作台注入、UI 资源交付、客户端状态管理 | [Driver UI 集成](12-driver-ui.md#接入工作台) |

### 给助手使用的英文参考

按照[第九章](09-extensions.md)注册一次 [margatroid-guide](../../resources/skills/margatroid/margatroid-guide/SKILL.md)，助手就可以按领域直接读取 [references](../../resources/skills/margatroid/margatroid-guide/references) 下的文件。例如，开发 Lua Driver 时用 `references/driver.md`，接入模型和工具时用 `references/inference.md`，查询通信协议时用 `references/websocket.md`。
