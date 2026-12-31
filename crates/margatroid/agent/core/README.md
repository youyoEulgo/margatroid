# agent_core

`agent_core` 提供 Agent 组件、生命周期请求、句柄与状态操作。
包依赖 mecs 的 `core_plugin` 和通用库，供生命周期编排、Execution 和观察适配使用。

每个 Agent 持有独立的 `AgentQueue`。先 `admit` 取得独占凭证，队首通过 `try_start` 申请串行或并发执行。返回 false 时保留凭证，等待一次唤醒后重试。并发操作让出后续分派权，仍参与排空。

操作和清理都完成后才调用 `finish`；结算前丢弃凭证会留下清理错误。停止时先 `close` 再在 World 外等待 `drain`。

## 核心对象

- `Agent` 保存 Workspace、父实体、创建任务、实例标识、独立的稳定缓存身份、项目目录、状态、turn与会话扩展字符串。
- `WorldAgentExt` 在 World 中执行 ready、turn、会话扩展与关闭状态转换，并发布实际变化。
- `StartAgent<P>` 为具体持久化值保留泛型入口；`StopAgent` 按完整代际 `Entity` 请求关闭。
- `AgentHandle` 将实体引用、ready 通知和异步关闭函数交给创建任务。
- `AgentUpdateContext` 管理来源安装/关闭通知与公共信息更新，`scoped` 产生实例作用域。

`WorldAgentExt::agent_set_sync_payload(entity, payload)` 是调用方验证创建任务身份后的写入口。`Agent::new` 将创建任务执行 ID 置为 None，身份缺失时验证失败。

`Some(Value::Null)` 保存 JSON 空值，`None` 清除同步载荷。`sync_payload()` 返回副本，仅实际变化发布 `SyncPayload`。`agent_notify(entity, value)` 仅实时发布 `Notification`，相同内容也逐次投递。

两个入口都要求 Starting 或 Running 且已安装 `AgentUpdateContext`。JSON 最多嵌套 32 层对象或数组，紧凑序列化后最多 64 KiB（含引号、转义和 UTF-8 字节）。超限时在状态更新和投递前返回 `InvalidRequest`。边界、去重和关闭时的错误见 `tests/turns.rs`。

## 操作一个 Agent 的回合

下面的内存示例展示状态与 turn 的最小调用；完整运行实体由 agent_plugin 安装。
示例可放入同时依赖 `agent_core`、`core_plugin` 的 Rust 包。

```rust
use agent_core::{Agent, AgentState, WorldAgentExt};
use core_plugin::World;

fn main() -> Result<(), agent_core::AgentError> {
    let mut world = World::new();
    let workspace = world.spawn();
    let entity = world.spawn();
    world.insert_component(entity, Agent::new(
        workspace, workspace, "driver-task".into(), "/project".into(),
    ));
    world.agent_ready(entity)?;
    assert_eq!(*world.agent_state(entity)?, AgentState::Running);
    let turn = world.agent_start_turn(entity)?;
    assert_eq!(world.agent_start_turn(entity)?, turn);
    world.agent_finish_turn(entity, &turn)?;
    world.agent_begin_close(entity)?;
    assert_eq!(*world.agent_state(entity)?, AgentState::Closing);
    Ok(())
}
```

`agent_start_turn` 要求 Running，已有 turn 时返回同一标识。
`agent_abort_turn` 要求匹配当前 turn；`agent_finish_turn` 接受匹配值，
也接受中止后已经清空的回合。Closing 状态下的回合操作返回 `StateRejected`。

`Agent::session_identity()` 读取独立于运行实例 `instance()` 的稳定缓存身份。`session_extension()` 读取可选的会话字符串原值。`Agent::new` 为内存实例生成新会话身份，扩展初值为 None。

plugin 接入 Storage，在发布前通过 `with_session_state` 安装恢复的身份、扩展和 `AgentSessionPersistence` 回调。

`world.agent_set_session_extension(entity, instance, value)` 校验当前实例及 Starting/Running 状态。扩展变化时先执行提交回调，成功后才更新内存并发布。回调失败时保留原内存并返回错误。None 清除，Some 空字符串原样保存，相同值直接返回。Storage 管理持久消息的 extension。

## 继续阅读

- [公开入口](src/lib.rs)：World 扩展和导出类型。
- [组件](src/components.rs)：Starting → Running → Closing 的转换与 ready 通知。
- [事件](src/events.rs)：创建请求、停止请求与 oneshot 回复。
- [会话测试](tests/turns.rs)：独立身份、提交失败、提交先于发布及实例校验。
- [回合测试](tests/turns.rs)：开始、结束、中止与旧实体处理。
- [生命周期契约测试](tests/lifecycle_contract.rs)：句柄与关闭能力。
- [Plugin 接入](../plugin/README.md) 与 [领域设计](../DESIGN.md)。

执行 `cargo test -p agent_core` 验证 core 的状态契约。
