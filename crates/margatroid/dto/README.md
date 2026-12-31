# WebSocket与HTTP接入

DTO层把网络请求接到Margatroid的领域接口，并将领域状态转换为客户端消息。编写客户端可从消息交互开始；装配后端或增加同步来源可从 [dto_plugin](plugin/README.md) 开始。

## 一次请求如何完成

客户端连接 `/ws` 后，先发送注册消息：

```json
{
  "type": "connection.register",
  "id": "register-1",
  "message": { "client_type": "webui", "name": "browser" }
}
```

注册完成后，客户端可查询Workspace、Agent、任务和记录，或提交具名操作。DTO解析请求并定位目标，把执行交给相应领域，再通过原请求ID交付响应。各操作的JSON结构由 [protocol](../protocol/README.md) 定义。

| 需求 | 网络入口 | 执行来源 |
| --- | --- | --- |
| 查询运行节点 | `workspace.req`、`agent.req` | Workspace与Agent状态 |
| 启动或停止Agent | `agent.start`、`agent.stop` | Driver工具与创建任务 |
| 消息、表达式、配置、模型、包装器、Block、回合、Driver 输入和工具 | `agent.message.send`、`agent.evaluate`、`agent.config.*`、`agent.model.set`、`agent.wrapper.set`、`agent.block.*`、`agent.turn.start/finish`、`agent.driver.send`、`agent.tool.*` | `execution_core::ExecutionGateway` |
| 浏览日志 | `agent.log.req` | Agent存储 |
| 查找资源 | `resource.req` | 当前资源目录 |

网关以 `<请求名>.result` 回复。成功时 `data` 直接承载结果：仅确认成功用 `true`，消息用数组，回合用字符串。`agent.tool.call` 只执行显式工具调用。推理、记忆写入和回合管理各自由调用方发起。

`agent.config.read` 返回合并后的 TOML 文本和版本，不保留格式或注释；`agent.config.update` 按版本提交全文，只将相对当前有效配置的字段变化写入 SQLite 补丁，未编辑的显式覆盖和屏蔽保留。`agent.wrapper.set` 只改变运行时选择，显式传 `alias: null` 清除选择，不修改配置。

## 接收状态变化

同步来源持有共享的 `Clients` 槽位，按连接注册身份交付消息。状态更新通过领域探针发布，磁盘内容通过异步监控读取。

| 同步内容 | 关联依据 |
| --- | --- |
| Workspace与Agent列表 | 节点地址与当前来源版本 |
| 回合 | Agent地址和turn |
| 任务 | Agent地址、task_id及保留输出窗口 |
| 推理分片与成功生成结果 | generation和tag |
| 同步载荷 | `agent.res`、`agent.sync` 每项必有 `sync_payload`，可为 `null` |
| Driver 通知 | `agent.driver.notify` 按地址一次性交付 `value` |
| 记忆变更 | `agent.block.sync` 只按地址通知 `revision` |
| 日志 | 实际提交序号 |
| Driver UI与模型配置 | 实际文件来源及读取结果 |

Server 在 WebSocket 连接内检查身份、解析地址并转换 DTO。网关操作绑定目标实体后直接调用 `ExecutionGateway`，其他领域事件通过 `RuntimeEventSender` 投递。PRE_UPDATE 只处理工作目录查询、模型路由投影和中止控制。

主动查询与同步复用生命周期探针和已提交数据来源。来源关闭时撤销读取与投递能力，等待监控任务完成。记录流按提交序号递增，推理文本按 generation 累积。标准消息省略 `sequence`，推理分片顶层保留递增的 `sequence`。

## 文件读取

HTTP的 `GET /{workspace}/{path}` 和对应HEAD请求提供Workspace项目目录内的普通文件。`workspace` 是经过URL编码的完整节点地址：读取 `/demo` 工作区的 `sample.txt` 时，请求路径为 `/%2Fdemo/sample.txt`。入口核对Workspace、路径包含关系和文件类型，再交付文件内容或响应头。Driver UI使用 `agent.ui.req` 获取包含revision和文件列表的资源包。

## 开发导航

- [插件接入与同步绑定](plugin/README.md)
- [网络协议](../protocol/README.md)
- [应用装配](../compose/README.md)
- [实现设计](DESIGN.md)
- [完整WebSocket交互示例](../compose/tests/dto_websocket.rs)
