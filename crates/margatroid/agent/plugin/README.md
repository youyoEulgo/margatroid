# agent_plugin

`agent_plugin` 把 Agent 生命周期接入 mecs 调度和异步运行时。
它使用 Agent、Workspace、工具、推理、Execution、存储等领域 core 完成创建和关闭编排。

同一调度按注册顺序处理私有 `AgentCloseEvent`、`StopAgent` 和 `StartAgent<AgentStorage>`。各系统通过 `core_plugin::system(f).on::<E>()` 声明触发事件。

## 核心入口

- `AgentPlugin::new(sync)` 接收装配层提供的 `AgentUpdateContext`。
- `with_schedule` 选择调度，默认使用 `RuntimePlugin::UPDATE`。
- `StartAgent<AgentStorage>` 在当前调度帧创建完整 Agent 实体，回复 `AgentHandle`。
- `StopAgent` 找到目标的实际创建任务，异步等待该任务及其绑定 Agent 清理完成。

## 装配插件

应用先安装两个运行时插件，再安装 AgentPlugin：

```rust
use agent_core::AgentUpdateContext;
use agent_plugin::AgentPlugin;
use app_runtime_plugin::RuntimePlugin;
use async_runtime_plugin::AsyncRuntimePlugin;
use core_plugin::App;

fn main() {
    let mut app = App::new();
    let updates = AgentUpdateContext::new(|_, _, _| vec![], |_, _| {});
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(AsyncRuntimePlugin)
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
插件调用 `storage_core::read_session_state` 恢复稳定会话身份 identity 和 extension 原值。读取失败时在创建实体前返回 StartFailed。每次创建独立生成运行 instance，通过 `Agent::with_session_state` 安装会话数据，并注入持有同一存储句柄的提交回调，随后发布实体。

插件将 handle 绑定到创建任务。Agent 自带独立操作队列，实体挂载 Tools、ToolTasks、ActiveInference 和存储。

`AgentHandle::close` 投递 `AgentCloseEvent::Begin`，并发等待者共享 watch 结果。系统先切换 Closing，关闭受理并请求取消，再通过 `AsyncRuntimeHandle::spawn` 提交独立监督。

监督等待 Execution、推理和任务结束，通过 `CloseSources` 取得并等待来源清理，关闭存储后通过 `Remove` 移除实体。这两次请求使用 `Reply::channel()`，等待期间应用仍须驱动调度。

停止任务、创建回滚和关闭监督均检查提交结果。提交失败时通过原回复或共享状态报告 `CleanupFailed`。清理完成后才确认成功；关闭失败后可显式重试。

`WorldAgentExt::agent_set_session_extension` 沿用现有事件、System 和存储。回调通过 `storage_core::write_session_extension` 提交数据库，成功后才更新内存并发布 Changed；失败时保留原值并返回 StateRejected。

生命周期测试覆盖关闭并重新打开同一存储后的身份和扩展恢复，以及存储提交失败时的观察行为。

## 查阅与验证

- [插件入口](src/lib.rs)：安装条件与系统注册。
- [请求处理](src/handler.rs)：创建校验、任务绑定、关闭和失败清理。
- [生命周期测试](tests/lifecycle.rs)：完整接入、来源 worker 等待与关闭失败路径。
- [领域导航](../README.md) 与 [设计](../DESIGN.md)。

运行 `cargo test -p agent_plugin` 验证编排行为。
