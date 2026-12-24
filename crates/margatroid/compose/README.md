# compose

`compose` 把Margatroid各领域装配成完整后端。嵌入应用、开发新的启动入口或编写端到端测试时，可通过这个crate创建应用并管理退出。

## 创建后端

`ApplicationOptions` 提供两个路径：`data_root` 指向准备好的数据目录，`runner_path` 指向实际工具运行器。主程序将自身作为运行器，独立的 `tool_runner` 也实现相同的私有进程入口。

```rust,no_run
use compose::{build_app, ApplicationOptions};
use std::path::PathBuf;

fn create_backend(
    data_root: PathBuf,
    runner_path: PathBuf,
) -> Result<core_plugin::App, compose::ComposeError> {
    build_app(ApplicationOptions { data_root, runner_path })
}
```

装配读取 `config.toml` 和 `models.toml`，取得监听配置、工具预算及模型路由，再安装运行时、HTTP服务、领域插件和Web UI。数据目录中的资源根分别指向Driver、工具、提示词和包装器目录。

应用启动入口负责创建初始目录，安装器负责部署配置及资源。[主程序](../../../apps/margatroid/src/main.rs)展示了创建目录、运行应用、打印地址和响应退出信号的完整流程。

`build_app` 在安装插件前初始化进程级 `tracing`，以紧凑格式写入 stderr。`config.toml` 中的 `log.filter` 优先于 `log.level`。同一进程重复装配须使用相同的级别与过滤配置；过滤指令无效、配置冲突或已有其他全局 subscriber 时返回 `ComposeError`。绑定 Agent 的日志仍走 Agent 存储与提交探针。

各领域显式注册 System 的事件输入，直接用 `AsyncRuntimeHandle::spawn` 提交异步工作。需要 World 处理的请求通过 `RuntimeEventSender` 发送具名事件，一次性结果可直接回复。关闭时先等待业务生产者收口，再停止提交；执行器回收任务期间 World 继续处理剩余请求，线程回收且事件队列为空才正常退出。

## 运行与退出

`build_app` 返回 `core_plugin::App`。宿主通过 `AppRunExt` 驱动运行，或在测试中调用 `App::tick` 推进调度。中止控制在PRE_UPDATE运行，MCL、工具和推理在后续调度受理。

同步运行循环返回后，在启用time driver的Tokio运行时中等待关闭完成。同步宿主可使用以下函数：

```rust,no_run
fn close_backend(app: &mut core_plugin::App) -> Result<(), Box<dyn std::error::Error>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(compose::shutdown_app(app))?;
    Ok(())
}
```

`shutdown_app` 关闭HTTP受理门，持续推进World，依次等待初始化加载、Workspace与Agent创建交接、工具和推理监督、来源监控及数据库关闭。返回的 `ComposeError` 包含领域、路径和错误说明，宿主可据此呈现退出状态并继续监督清理。

退出时先执行一次普通 `tick`，即使宿主尚未运行首帧，也不会把延迟事件提前交给启动系统。之后按 `EventDriven` 的方式快进到最近的事件帧，处理退出前已排队、退出期间异步提交的事件及其后续事件。延迟帧数不会转化为逐帧等待时间；快进不跳过业务清理，也不缩短实际任务和数据库操作的等待时间。

## 装配中的对象关系

一个Workspace关联项目目录，并通过数据库管理Agent登记。Driver任务创建Agent，Agent再持有自己的MCL队列、推理句柄、工具任务和存储。停止创建任务会等待它绑定的Agent完成关闭。

同步绑定在领域插件安装前创建，随后将共享Clients集合交给状态探针和异步来源。记录监控使用存储的真实提交水位，配置及UI监控关联实际文件来源。

这些关系在 [handler.rs](src/handler.rs) 的安装与退出流程中集中体现。各领域的行为入口分别见 [Workspace](../workspace/README.md)、[Agent](../agent/README.md)、[工具](../tool/README.md) 和 [DTO](../dto/README.md)。

## 示例与参考

- [公开创建和关闭接口](src/lib.rs)
- [装配参数](src/types.rs)、[错误类型](src/error.rs)
- [应用生命周期测试](tests/lifecycle.rs)
- [WebSocket集成示例](tests/dto_websocket.rs)
- [MCL集成示例](tests/mcl_commands.rs)
- [实现设计](DESIGN.md)

内存回归：`MARGATROID_MEMORY_STRESS=1 cargo test --offline --locked -p compose --test mcl_commands fragmented_history_projects` 使用临时库内 360 个独立消息页，每页含两组各 512 个连续区间，重复 20 轮 MCL 推理投影。受控接收端校验事件及原始分页，逐轮清除捕获的请求，不连接实际模型。默认测试缩小到 33 页、2 轮。测量 RSS 时请先构建，再单独运行测试二进制，排除编译器占用。

`MARGATROID_MEMORY_STRESS=1 cargo test --offline --locked -p compose --test dto_websocket repeated_window_exports` 在本机临时端口上重复 20 次读取 50 条消息，每条包含两组各 1024 个区间。校验客户端逐行收到完整扩展并等待服务退出。客户端和服务端在同一进程中，RSS 包含客户端解码成本。
