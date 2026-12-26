# Prompt Resource

`prompt_resource_core` 同步读取消息资源，按清单顺序返回 `margatroid_message::MessageSequence`。调用方定位清单。读取器只解析本次消息，路径登记和历史编号由读取器外部管理。

## 核心对象与文件结构

```text
sample/
  message.toml
  soul.md
```

`message.toml` 示例：

```toml
[[messages]]
type = "system"
content = { file = "soul.md" }

[[messages]]
type = "user"
content = "你好。"
```

每条消息显式声明 `type`。文件引用相对于清单所在目录解析，只有被引用的文件才需要提供。

## 最小调用流程

1. 调用方解析资源地址，取得 `message.toml` 的路径。
2. 用 `PromptReadLimits` 指定清单和载荷预算，调用 `read_message_resource`。异步调用方应在 blocking worker 上读取并等待实际结束。
3. 成功时使用完整消息序列；任一条失败时整组返回 `PromptResourceError`。

## 接口导航

- [core 使用说明](core/README.md)：读取示例、字段、预算与错误。
- [读取测试](core/tests/message.rs)：消息顺序、按次读取、文件边界和失败场景。
- [设计对应](DESIGN.md)：类型及函数行为。
