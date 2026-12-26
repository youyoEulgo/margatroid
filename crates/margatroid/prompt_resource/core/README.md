# prompt_resource_core

本 crate 同步读取 `message.toml` 和引用文件，返回有序的 `margatroid_message::MessageSequence`。

## 主要对象

| 对象 | 用途与入口 |
| --- | --- |
| `read_message_resource` | 读取并校验整组消息 |
| `PromptReadLimits` | 清单和整组载荷的字节预算 |
| `PromptResourceError` | 用 `kind`、`path`、`message` 描述失败 |

## 最小读取流程

准备下方示例清单及其引用的文件，将清单文件路径传入：

```rust
use std::path::Path;
use margatroid_message::MessageSequence;
use prompt_resource_core::{read_message_resource, PromptReadLimits, PromptResourceError};

fn load(entry: &Path) -> Result<MessageSequence, PromptResourceError> {
    read_message_resource(entry, &PromptReadLimits::default())
}
```

默认清单预算为 1 MiB，载荷预算为 8 MiB，可通过 `PromptReadLimits` 分别调整。
读取器在打开文件后和读取过程中检查预算，超出时返回 `TooLarge`。
异步使用方将此同步调用安排到 blocking worker。

## 消息资源元数据

`read_message_resource(manifest: &Path, limits: &PromptReadLimits) -> Result<margatroid_message::MessageSequence, PromptResourceError>`
直接接收清单文件路径。`message.toml` 根表只含 `messages` 数组，数组至少含一条消息，例如：

```toml
[[messages]]
type = "system"
content = { file = "soul.md" }

[[messages]]
type = "user"
content = "描述这张图。"
data = [{ media_type = "image/png", file = "assets/view.png" }]
```

每条消息用 `type` 声明类型，可带对象 `tag`、`extension`。字段名只接受此处列出的原名，值须兼容 JSON。`sequence`、额外字段、别名、日期时间、NaN 和 ±Infinity均触发 `InvalidDefinition`。

| type | 其他必填字段 | 其他可选字段 |
| --- | --- | --- |
| `system` | `content` | — |
| `user` | `content` | `data` |
| `assistant` | — | `request_id`、`reasoning`、`content`、`tool_calls`、`usage`、`stop_reason` |
| `tool_call` | `tool_call_id`、`tool_name`、`content`、布尔 `failed` | `data` |

`tool_calls` 每项为字符串 `id`、`tool_name`、`arguments`。`usage` 必填 `input_tokens`、`output_tokens`，可带 `cache_hit_tokens`，三者均为 `u64`。
`stop_reason` 只接受 `completed`、`tool_calls`、`length`、`content_filter`。除特别说明外文本字段均为字符串。

`content` 可直接写字符串，或只提供 `file` 读取 UTF-8 原文。`data` 每项严格为字符串 `media_type`、`file`，
读取后保留 `media_type`，以标准 Base64 字符串 `data` 替换 `file`。按原序交给 `AgentMessage` 反序列化校验，
全部成功才构造 `MessageSequence`；任一步失败时整组只返回可用 `Display` 显示的错误。

清单和载荷均须为普通文件。引用以清单父目录为根，使用相对路径。绝对路径、`..`、反斜杠、冒号或符号链接会触发路径校验错误。
`manifest_bytes` 限制清单原始字节；`content_bytes` 是整组消息共享的额度，累计内联及外部正文的 UTF-8 字节和编码前的媒体字节，重复引用重复计费。

## 集合与文件语义

每次调用都重新读取清单和引用文件。修改或删除文件只影响之后的读取，已返回的消息序列保持原值。
文件缺失、路径错误、超限、UTF-8 解码失败、定义错误和其他读取失败分别对应 `FileMissing`、`InvalidPath`、`TooLarge`、`InvalidUtf8`、`InvalidDefinition` 和 `ReadFailed`。

## 接口参考

- [crate 导出](src/lib.rs)。
- [消息解析](src/message.rs)、[独立临时目录测试](tests/message.rs)。
- [读取预算](src/types.rs)、[错误枚举](src/error.rs)。
- [领域设计](../DESIGN.md)。
