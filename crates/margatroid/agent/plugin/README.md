# agent_plugin

`agent_plugin` 把 Agent 生命周期接入 mecs 调度和异步运行时。
它使用 Agent、Workspace、工具、推理、MCL、存储等领域 core 完成创建和关闭编排。

停止和启动系统分别声明 `StopAgent` 和 `StartAgent<AgentStorage>`。同帧收到两类事件时先处理停止。

## 核心入口

- `AgentPlugin::new(sync)` 接收装配层提供的 `AgentUpdateContext`。
- `with_schedule` 选择调度，默认使用 `RuntimePlugin::UPDATE`。
- `StartAgent<AgentStorage>` 在当前调度帧创建完整 Agent 实体，回复 `AgentHandle`。
- `StopAgent` 找到目标的实际创建任务，异步等待该任务及其绑定 Agent 清理完成。

## 装配插件

应用先安装运行时和闭包系统，再安装 AgentPlugin：

```rust
use agent_core::AgentUpdateContext;
use agent_plugin::AgentPlugin;
use app_runtime_plugin::RuntimePlugin;
use async_runtime_plugin::AsyncRuntimePlugin;
use closure_plugin::ClosureSystem;
use core_plugin::App;

fn main() {
    let mut app = App::new();
    let updates = AgentUpdateContext::new(|_, _, _| vec![], |_, _| {});
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(AsyncRuntimePlugin)
        .add_system(RuntimePlugin::UPDATE, ClosureSystem)
        .add_plugin(AgentPlugin::new(updates));
}
```

示例使用空观察回调展示插件安装。生产装配中的回调负责公共信息和 UI 等来源观察，
接入位置见 [compose](../../compose/src/lib.rs)。

## 提交创建请求

创建前准备 Running Workspace、同 Workspace 的父实体、父实体上已登记且可受理的
ToolTask，以及已打开的 AgentStorage。`StartAgent` 中的 `address` 使用父地址加叶名，
`project_root` 与 `ui_path` 使用绝对路径，`persistence` 传入存储句柄。
通过 `WorldEventExt::send_event` 发送请求并接收 oneshot，具体构造见
[生命周期测试的 Fixture](tests/lifecycle.rs)。

创建成功后实体处于 Starting，调用方经 ready 流程进入 Running。
插件先调用`storage_core::read_session_state`读取稳定identity和不透明extension，再通过`Agent::with_session_state`安装到内存，并注入持有同一存储句柄的提交回调；完成后才发布实体。读取失败返回StartFailed，不创建或发布实体。运行instance每次创建独立生成，稳定会话身份由存储恢复。

插件将 handle 绑定到创建任务，并安装 MclQueue、Tools、ToolTasks、ActiveInference 和存储。
关闭先切换 Closing，再等待各实际活动及存储完成清理，最终移除实体。
调度中按添加顺序执行 stop 系统和 start 系统。

会话扩展统一通过`WorldAgentExt::agent_set_session_extension`更新，回调先调用`storage_core::write_session_extension`提交数据库，成功后才改变内存并发布Changed；失败转StateRejected且不改变内存或发布。无需新增事件或System，也不创建额外临时存储。生命周期测试覆盖关闭并重新打开同一存储后的身份和扩展恢复，以及存储提交失败时的观察行为。

## 查阅与验证

- [插件入口](src/lib.rs)：安装条件与系统注册。
- [请求处理](src/handler.rs)：创建校验、任务绑定、关闭和失败收口。
- [生命周期测试](tests/lifecycle.rs)：完整接入、来源 worker 等待与关闭失败路径。
- [领域导航](../README.md) 与 [设计](../DESIGN.md)。

运行 `cargo test -p agent_plugin` 验证编排行为。
