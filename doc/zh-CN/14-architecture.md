# 第十四章：架构导读

[English](../14-architecture.md) · 简体中文

在[第十二章](12-driver-ui.md)的最后，我们打开了两个浏览器标签页，都选中 `/project/counter`。在 A 里发一句话，B 里的卡片也跟着更新了。可 B 输入框里那句写到一半的草稿，仍然好好地留在那里。

**服务怎么知道，哪条消息该单独回给 A，哪条消息该同时发给 A 和 B？**

这次我们跟着那句话，从浏览器一路走到 Lua 和数据库，再回到两个页面。想对照源码的话，每一节都标出了这一步的入口。

## 先看看两边各自收到了什么

这次用一个新启动的计数器。和第十一章一样，先完成两次问答，拍一份快照，再打开两个标签页。按第十二章的方法，在 **Network → WS** 里找到查询 `recent[len-2:len]` 的那条连接。现在从 A 发送「从 A 发来」。

下面是一次实际通信记录。左右两列各自按收发顺序排列，编号取自请求的 `id`。

```text
标签页 A                                  标签页 B
发 → agent.message.send         id=4
收 ← agent.message.send.result  id=4
收 ← agent.block.sync           revision=5   收 ← agent.block.sync       revision=5
发 → agent.evaluate             id=5         发 → agent.evaluate         id=4
收 ← agent.evaluate.result      id=5         收 ← agent.evaluate.result  id=4
```

两边都有一个 `id=4`。在 A 里，它指的是发送消息；在 B 里，它指的是读取消息。服务把每个请求的结果送回发起它的连接，所以两个页面可以各自从 1 开始编号。

两边收到的 `agent.block.sync` 却一模一样：

```json
{"type":"agent.block.sync","address":"/project/counter","revision":5}
```

这条通知说的是 `/project/counter` 的记录发生了变化。两个页面各读了一次 `recent`，拿到了同一份新回复。至于清空草稿，那是 A 在收到自己那条 `agent.message.send.result` 后做的事。

记录里的 `revision` 是 5，计数器却只数到了 3。可以把这五次变化逐一数出来：启动时批量创建 Block 算一次，前两次问答各追加一次，创建快照算一次，刚才又追加了一次。`revision` 记录这个实例的记忆变更次数，计数器数的是你发来的消息。

## 先找到接收这句话的程序

A 发出的请求里有助手地址和消息正文：

```json
{
  "type": "agent.message.send",
  "id": "4",
  "message": {
    "address": "/project/counter",
    "messages": [{"type": "user", "content": "从 A 发来"}]
  }
}
```

如果你来写后端，拿到 `/project/counter` 之后，下一步怎么找到正在等待输入的 `listen()`？

回到页面刚打开时收到的 `agent.res`，在 `agents` 数组中找到 `counter`。这里摘出地址、运行状态和创建任务的信息：

```text
address          /project/counter
status           running
creator.address  /project
creator.task_id  tool-path:42045:1
```

`address` 是计数器自己的地址。`creator` 里的地址却少了一段，指向它所属的工作区 `/project`。这是因为当初点击 **Start Agent** 时，是工作区启动了执行 `main.lua` 的任务。这个任务调用 `margatroid:create_agent()` 创建计数器，随后就在 `listen()` 里等你发消息。

**创建任务**：创建并维持这个 Agent 运行的任务。`creator.address` 指明去哪个节点找任务，`creator.task_id` 指明找其中哪一个。

```text
/project                         工作区
  ├─ 任务 tool-path:42045:1      执行 counter 的 main.lua
  │     └─ task:receive()        等待输入
  └─ /project/counter            由这个任务创建的 Agent
        ├─ 当前运行状态
        ├─ 操作队列
        └─ 消息存储
```

这也解释了第十一章里看似矛盾的两行代码：`task:return_result()` 已经把启动结果交给工作台，下一行 `listen()` 仍可以一直运行。前者完成的是一次启动请求，后者决定这个任务接下来怎样工作。

源码入口：[工作区如何启动 Driver](../../crates/margatroid/workspace/plugin/src/handler.rs) 的 `start_agent`，以及 [Agent 与创建任务的关系](../../crates/margatroid/agent/core/src/components.rs)。

## 地址相同，重启后还是原来的助手吗？

从聊天记录看，是的。重新启动同一个普通节点，`counter` 还能读到上次保存的 `recent`。从程序运行的角度看，原来的 Lua 循环已经退出，这次有了新的创建任务。

假设你在 A 发出消息后，立刻从 B 停止并重启 `counter`。旧请求如果在重启后才轮到执行，该把它交给谁？

Margatroid 在接收请求时就把地址解析成当时的 **Entity（实体）**。这个标识包含代际信息，即使后来另一个实例沿用了 `/project/counter`，原请求绑定的仍是先前那个实例。投递前，服务还会核对创建任务的执行身份。目标已经关闭时，旧请求走失败路径。

这个区别在写客户端时也有用。`address` 适合用来选中助手；重新连接后，可以对照 `creator.address` 和 `creator.task_id` 判断当前看到的是哪次启动。实例换了，就重新读取它的状态和消息。

源码入口：[DTO 的 `agent_operation`](../../crates/margatroid/dto/plugin/src/handler.rs) 解析地址并绑定目标；[Execution 的 `control::prepare`](../../crates/margatroid/execution/plugin/src/control.rs) 核对创建任务。

## 一条消息经过了两个队列

在 `counter` 里，真正收到这句话的地方是：

```lua
local input = margatroid.task:receive()
```

在它执行之前，服务还要处理一次发给 Agent 的操作。把两处排队的内容放在一起看，就能分清它们各自负责什么。

```text
浏览器 A
  │ agent.message.send
  ▼
Agent 的操作队列        这次操作是 Send，目标是 counter
  │ send_batch
  ▼
创建任务的输入队列      等待 Lua 取走的 user 消息
  │ task:receive()
  ▼
listen()                读取 recent，计数，写入一问一答
```

第一处排的是**操作**。向 `counter` 发送输入、读取 `recent`、给 Block 追加消息，都会经过同一个入口 `ExecutionGateway`。网关按目标 Agent 分别排队。

第二处排的是**交给 Lua 的输入**。执行 `Send` 时，服务找到刚才那个创建任务，把 `messages` 数组里的用户消息按顺序放进它的输入队列。入队成功后，服务就可以给 A 返回 `data: true`。

### 一次发两句话会怎样？

在第十二章的 `index.html` 里，找到提交表单的 `messages` 字段。把它临时改成下面这样，保存后在输入框里写「第一条」，点一次发送：

```js
messages: [
  { type: 'user', content },
  { type: 'user', content: '第二条' }
]
```

假设刚才「从 A 发来」是第三次问答，打开 **Info → Context**，末尾会多出四条消息：

```text
user        第一条
assistant   这是你发来的第 4 条消息。
user        第二条
assistant   这是你发来的第 5 条消息。
```

浏览器发出一个请求，服务返回一次投递结果。Lua 的 `task:receive()` 却先后取到了两条输入，`listen()` 也执行了两次 `block:append`。卡片只取最后两条消息，所以最终显示第 5 次问答。实验结束后，把字段换回 `messages: [{ type: 'user', content }]`。

源码入口：[协议解析](../../crates/margatroid/protocol/src/lib.rs) 的 `parse_routed_message`、[请求分派](../../crates/margatroid/dto/plugin/src/handler.rs) 的 `prepare_request`、[输入投递](../../crates/margatroid/execution/plugin/src/control.rs) 的 `HostAction::Send` 分支。

## Rust 怎么知道哪个队列有事要做？

打开 [Execution 系统](../../crates/margatroid/execution/plugin/src/system.rs)，能看到这样的声明：

```rust
#[sekaio::system(
    on(ExecutionRequest, ExecutionQueueReady, FinishTurnRequest),
    spawns(ExecutionSupervisorTask)
)]
pub fn execution_system(world: &mut World) { /* ... */ }
```

读这段代码时，可以把 `on` 理解成「发生这件事时，运行这个系统」。

- `ExecutionRequest`：网关收到了新操作。例如 A 投递消息，或 B 查询 `recent`。
- `ExecutionQueueReady`：前面的操作释放了执行位置，队列里还有后续操作等着处理。
- `FinishTurnRequest`：推理清理已结束。系统先分派本帧的队列，再检查取消状态并结束对应回合。

`execution_system` 先收集这批事件涉及的目标，再对每个目标调用 `dispatch`。如果 A 和 B 同时查询同一个 `counter`，这次调度只需找到一个目标，队列里仍然保留两个请求和各自的回复地址。

这套调度来自 Margatroid 使用的 **Sekaio**，一个由事件驱动的 Rust 实体组件系统。刚才跟过的几样东西，正好可以用来理解它的几个名字：

| 名字 | 在这次发送里指什么 |
| --- | --- |
| `Entity` | 这次启动的 `counter` 实例的标识 |
| `Component` | 挂在实体上的数据，例如 `Agent` 和 `AgentStorage` |
| `Resource` | 多个模块共用的对象，例如 `ExecutionGateway` |
| `Event` | 交给调度器的一项输入，例如 `ExecutionRequest` |
| `System` | 处理这批输入的函数，例如 `execution_system` |
| `World` | 保存这些实体、组件、资源和事件的地方 |

一批事件到达后，运行时推进一帧，让订阅了这些事件的 System 有机会处理它们。空闲时运行循环可以休眠。前面的 Lua 也在等 `task:receive()`，浏览器则在等 WebSocket 消息。你按下发送，就把这些等待中的程序依次唤醒了。

源码入口：[事件接收](../../crates/margatroid/execution/plugin/src/system.rs) 只有十几行。接着读 [gateway.rs](../../crates/margatroid/execution/plugin/src/gateway.rs) 里的 `accept` 和 `dispatch`，可以看到请求怎样进入队列、取得执行机会。帧的具体顺序见 [Sekaio 调度](https://github.com/youyoEulgo/sekaio/blob/38d18b1c5a756bef50eb86ad3c7c9c41ab1b9ae0/docs/architecture.md#event-delivery)。

### 用 Warudoo 查找负责这一步的代码

Margatroid 从 crates.io 获取 [Sekaio](https://crates.io/crates/sekaio)，由 `Cargo.lock` 锁定版本。根清单中的 `[workspace.metadata.sekaio.external]` 将两个运行时包声明为插件，业务插件不能直接依赖它们。

运行 `cargo install cargo-warudoo --locked` 单独安装 [Warudoo](https://github.com/youyoEulgo/sekaio/blob/38d18b1c5a756bef50eb86ad3c7c9c41ab1b9ae0/docs/warudoo.md)，然后在仓库根目录运行 `cargo warudoo`。在 **Project → All** 搜索下表中的表达式，不需要启动服务。单击定义查看职责、字段和引用，双击打开源码。选择 **Show event flow** 可以沿事件的生产者和监听者继续查找。

| 想查什么 | 搜索 | 接着看哪里 |
| --- | --- | --- |
| 谁决定系统的运行顺序？ | `t:Compose name:Margatroid` | [服务编排](../../crates/margatroid/compose/src/lib.rs) 的 Startup 运行一次，PreUpdate 先处理服务请求和中断，Update 再处理业务队列。`ToolHost` 只用于独立工具集成。 |
| 创建工作区后，谁把它放进 World？ | `t:Event name:StartWorkspace` | 选择 `StartWorkspace`，不是 `StartWorkspaceAgent`。新建任务和启动扫描都能发出该事件，由 `workspace_lifecycle_system` 安装工作区。 |
| Driver 启动后怎样创建 Agent？ | `t:System name:launch_workspace_driver_system` | [workspace_plugin](../../crates/margatroid/workspace/plugin/src/system.rs) 校验启动请求并转给工具执行；[agent_lifecycle_system](../../crates/margatroid/agent/plugin/src/system.rs) 在收到 `StartAgent` 后将实例绑定到父任务。 |
| 谁发出创建 Agent 实例的事件？ | `emits:StartAgent` | 在 [tool_host_system](../../crates/margatroid/tool/plugin/src/system.rs) 查看 Lua 服务请求如何转成 Agent 生命周期事件。 |
| 同一目标的下一条消息何时继续处理？ | `on:ExecutionQueueReady` | 在 `execution_system` 查看队列唤醒，再到 [dispatch](../../crates/margatroid/execution/plugin/src/gateway.rs) 查看操作何时取得执行许可。 |
| 谁接收导入结果？ | `on:ImportTool` | [执行任务](../../crates/margatroid/execution/plugin/src/control.rs)先在阻塞线程上校验文件。成功后，`tool_import_system` 注册工具并通过请求携带的 `oneshot` 回复。`ImportWrapper` 同理，回复不会出现在事件图中。 |

**Project** 列出整个工作区的定义。要看服务实际挂载了哪些系统，打开 `Margatroid` 的编排。Driver 作为工具任务运行（`StartWorkspaceAgent` → `ToolExecuteRequest`），执行层直接调用 `storage_core`，因此默认服务不挂载独立 Lua VM 和存储请求插件。

**Static** 显示声明的关系，不是某次请求的完整调用轨迹。要核对实际运行情况，在 Unix 上选择 **Desktop** 或 **Server**，确认启动后切换到 **Event Graph → Overlay**。未在受追踪的 System 或 Task 中直接发出的事件可能显示为 `External`，不能据此断定发送者不存在。详见[启动与调试说明](../14-architecture.md#debugging-the-real-desktop-or-server-with-warudoo-unix)。

## 两个页面怎样读到第 3 条回复？

回到最初那次发送。Lua 接到「从 A 发来」以后，做了两次和消息有关的操作：

```lua
local messages = agent:run(exc.message:eval(recent))
```

```lua
agent:run(exc.block:append("recent", pair))
```

第一行在第十一章的 `next_count()` 里，第二行在 `listen()` 里。看起来 Lua 在直接操作数据库，其实它把读写请求交给了宿主，走的也是刚才的 `ExecutionGateway`。

**浏览器里的 `agent.evaluate` 和 Lua 里的 `agent:run(exc.message:eval(expr))`，最终用的是同一个求值器。** 因此你在 **Context** 里试好的表达式，可以原样放进 Driver。两次查询之间如果写入了新消息，读到的就是各自求值时的内容。

这次计数器读到了四条旧消息，算出序号 3。随后 `block:append` 把新的一问一答写入[上一章介绍的页池和索引](13-data.md)。写入成功且索引发生变化，宿主就会发出 `MemoryChanged` 通知。

负责把内部状态转换成网络消息的 DTO 模块在这里做了两件事：取出 Agent 地址和变更版本，组装成 `agent.block.sync`；把它送给已注册的 `webui` 连接。

```text
                          ┌─ A 收到通知 → 查询 recent → 更新卡片
写入 recent → Block 变化 ─┤
                          └─ B 收到通知 → 查询 recent → 更新卡片
```

这就回答了开头的问题。**请求的结果沿原连接返回，数据的变化由服务主动推送。** 两个页面收到相同的通知后，可以各自决定怎样读取。A 可以只显示一张卡片，B 可以读取最近 50 条做成聊天记录。换成其他助手的页面，核对 `address` 后就可以跳过这次刷新。

源码入口：[Lua 消息调用](../../crates/margatroid/tool/plugin/src/message.rs) 中的 `dispatch`、`submit`，[表达式求值](../../crates/margatroid/execution/plugin/src/evaluate.rs) 中的 `evaluate_storage`，[写入后的通知](../../crates/margatroid/execution/plugin/src/control.rs) 中的 `changed`，以及 [DTO 状态同步](../../crates/margatroid/dto/plugin/src/probes.rs) 中的 `MemoryChanged`。

## 换成内置 Assistant，哪些地方会变？

还记得第二章读 `note.txt` 的例子吗？把目标从 `/project/counter` 换成 `/project/assistant`，发送请求仍然用 `agent.message.send`，接收输入仍然用 `task:receive()`。分岔发生在 Driver 取到消息之后。

```text
counter（普通消息）                  Assistant
收到用户输入                          收到用户输入
读取 recent，统计 user 条数           保存用户输入，开始回合
                                     读取上下文，调用模型
                                     模型提出 read_file 请求
                                     执行工具，保存调用和结果
                                     再读上下文，调用模型
把序号写进回复                        取得模型的最终回答
一起保存输入和回复                    保存回答，结束回合
```

在[内置 Assistant 的 main.lua](../../resources/agent-drivers/margatroid/assistant/dev/main.lua) 里搜索 `run_turn`。这个函数负责安排一次问答。`infer` 调用模型，`message:has_tool_calls()` 决定是否执行工具，再由循环决定何时开始下一次推理。

推理和工具执行的实现放在 Rust 里。Execution 分别提交 `InferenceRequest` 和 `ToolExecuteRequest::Registered`，由对应插件处理。等待模型或工具返回期间，网关仍可处理后续读取，所以你可以在助手工作时打开 **Context** 查看已经保存的消息。

这也是自定义 Driver 时最有用的一处分工：**Lua 决定什么时候调用什么能力，Rust 负责执行和管理这些能力。** 第十一章的 [`/ask`](11-lua-driver.md#让计数器调用模型) 就走了另一条分支。它和内置 Assistant 一样可以调用模型和工具，区别在于它只把本轮输入和最终回答写入 `recent`。

源码入口：[效果分派](../../crates/margatroid/execution/plugin/src/handler.rs) 的 `submit_inference` 和 `submit_tools`、[推理插件](../../crates/margatroid/inference/plugin/src/handler.rs)、[工具执行插件](../../crates/margatroid/tool/plugin/src/handler.rs)。

## 从哪里开始读源码？

如果想看整个应用怎样启动，先读 [main.rs](../../apps/margatroid/src/main.rs) 的 `run()`。它准备应用目录，调用 `compose::build_app`，然后启动运行循环。打开 [compose 的 `install`](../../crates/margatroid/compose/src/handler.rs)，就能看到刚才遇到的模块在哪里接到一起。

以 `ExecutionGateway` 为例，`ExecutionPlugin` 安装时把它放进 `World`，随后安装的 `DtoPlugin` 从 `World` 里取得它。对照 Execution 的 `core`、`plugin` 和应用的 `compose`，可以看到三者各自的职责：

- [execution/core](../../crates/margatroid/execution/core/src/gateway.rs) 定义调用方能提交哪些操作、带哪些参数、收到什么结果。
- [execution/plugin](../../crates/margatroid/execution/plugin/src/gateway.rs) 把操作接到事件、队列和执行任务上。
- [compose](../../crates/margatroid/compose/src/handler.rs) 负责把各模块装配到同一个应用里。

如果想从一次具体行为入手，可以在仓库根目录跑下面这个测试：

```bash
cargo test -p compose --test execution_commands ready_and_send_use_the_bound_creator_mailbox_without_a_vm
```

在 [execution_commands.rs](../../crates/margatroid/compose/tests/execution_commands.rs) 里找到同名函数。它给测试 Agent 绑定一个接收队列，调用 `Ready`，再一次投递 `hello` 和 `again`，最后发送一条 `compact` 指令。

读到结尾连续取出输入的三处 `try_recv()` 时，你会依次看到两条用户消息和一条指令。测试刚好停在 Lua 即将取走输入的位置。往前追，就是本章介绍的 Rust 调度和投递；往后走，就是你在第十一章亲手写的 `listen()`。

---

[上一章：消息存储与写时重定向（RoW）](13-data.md) · [返回目录](README.md) · [WebSocket API](reference-websocket.md) · [Lua Driver 参考](reference-driver.md)
