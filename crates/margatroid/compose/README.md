# compose

`compose` 负责创建和关闭 Margatroid 后端。要把服务嵌入其他应用，或编写端到端测试，可以直接调用 `build_app`。

## 创建后端

调用前，先准备好三个路径：

- `resource_root`：存放 Driver、工具、提示词和包装器的目录。
- `data_root`：存放 `config.toml`、`models.toml` 和 `workspaces/` 的目录。它可以和 `resource_root` 指向同一目录。
- `runner_path`：运行工具的可执行文件。主程序使用自身，也可以指定独立的 `tool_runner`。

```rust,no_run
use compose::{build_app, ApplicationOptions};
use std::path::PathBuf;

fn create_backend(
    resource_root: PathBuf,
    data_root: PathBuf,
    runner_path: PathBuf,
) -> Result<compose::Margatroid, compose::ComposeError> {
    build_app(ApplicationOptions { resource_root, data_root, runner_path })
}
```

`build_app` 读取服务和模型配置，不会替你创建配置文件或安装资源。[主程序](../../../apps/margatroid/src/main.rs) 展示了如何在首次启动时创建数据目录、写入默认配置，以及在退出时关闭服务。

`build_app` 在创建宿主前初始化进程级 `tracing`，以紧凑格式写入 stderr。`config.toml` 中的 `log.filter` 优先于 `log.level`。绑定 Agent 的日志沿用 Agent 存储与提交探针。

同一进程重复装配须使用相同的级别与过滤配置。过滤指令解析失败、配置冲突或已有其他全局 subscriber 时返回 `ComposeError`。

各领域声明 System 的事件输入，Compose 集中指定顺序，直接用 `AsyncRuntimeHandle::spawn` 提交异步工作。需要 World 处理的请求通过 `RuntimeEventSender` 发送具名事件，一次性结果可直接回复。关闭时先等待各模块完成任务提交，再停止提交；执行器回收任务期间 World 继续处理剩余请求，线程回收且事件队列为空才正常退出。

## 运行与退出

`build_app` 返回 `compose::Margatroid`。宿主通过 `run()` 或 `run_until()` 驱动运行，或在测试中调用 `App::tick` 推进调度。中止控制在PRE_UPDATE运行，Execution、工具和推理在后续调度受理。

同步运行循环返回后，在启用time driver的Tokio运行时中等待关闭完成。同步宿主可使用以下函数：

```rust,no_run
fn close_backend(app: &mut compose::Margatroid) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(compose::shutdown_app(app))?;
    Ok(())
}
```

`shutdown_app` 关闭HTTP受理门，持续推进World，依次等待初始化加载、Workspace与Agent创建交接、工具和推理监督、来源监控及数据库关闭。返回的 `ComposeError` 包含领域、路径和错误说明，宿主可据此呈现退出状态并继续监督清理。

退出时先执行一次普通 `tick`，确保尚未启动的应用完成启动帧。之后逐帧处理待投递的事件，包括关机期间已受理的异步操作产生的事件和后续事件。`pending_event_count` 只描述待投递批次，不能代替业务清理和异步执行器退出检查。

## 装配中的对象关系

一个Workspace关联项目目录，并通过数据库管理Agent登记。Driver任务创建Agent，Agent再持有自己的Execution队列、推理句柄、工具任务和存储。停止创建任务会等待它绑定的Agent完成关闭。

同步绑定在构建宿主前创建，随后将共享Clients集合交给状态探针和异步来源。记录监控使用存储的真实提交水位，配置及UI监控关联实际文件来源。

这些关系在 [handler.rs](src/handler.rs) 的资源注入与退出流程中集中体现。各领域的行为入口分别见 [Workspace](../workspace/README.md)、[Agent](../agent/README.md)、[工具](../tool/README.md) 和 [DTO](../dto/README.md)。

## 示例与参考

- [公开创建和关闭接口](src/lib.rs)
- [装配参数](src/types.rs)、[错误类型](src/error.rs)
- [应用生命周期测试](tests/lifecycle.rs)
- [WebSocket集成示例](tests/dto_websocket.rs)
- [Execution集成示例](tests/execution_commands.rs)
- [实现设计](DESIGN.md)

内存回归：`MARGATROID_MEMORY_STRESS=1 cargo test --offline --locked -p compose --test execution_commands fragmented_history_projects` 在临时库中创建 360 个独立消息页，每页含两组各 512 个连续区间，执行 20 轮 Execution 推理投影。受控接收端代替实际模型，校验事件及原始分页，每轮清除捕获的请求。默认测试使用 33 页、2 轮。

测量 RSS 时先完成构建，再单独运行测试二进制，只统计测试进程占用。

`MARGATROID_MEMORY_STRESS=1 cargo test --offline --locked -p compose --test dto_websocket repeated_window_exports` 在本机临时端口上重复 20 次读取 50 条消息，每条包含两组各 1024 个区间。校验客户端逐行收到完整扩展并等待服务退出。客户端和服务端在同一进程中，RSS 包含客户端解码成本。
