# prompt_resource_core

本 crate 提供提示词路径集合、同步文件读取和导入事件，依赖 `core_plugin`、`margatroid_message` 与通用库。
`read_prompt` 返回具有明确角色的 `PromptInput`，独立的 `read_message_resource` 返回有序 `Message`。

## 主要对象

| 对象 | 用途与入口 |
| --- | --- |
| `Prompts` | `new` / `default` 创建集合；`get`、`insert`、`remove`、`iter` 管理路径 |
| `PromptInput` | 本次读取的 `role` 与 `content` |
| `PromptRole` | System、User、Assistant 角色枚举 |
| `PromptReadLimits` | 清单及正文的字节预算 |
| `WorldPromptResourceExt` | `prompt_path(owner, alias)` 按完整 Entity 借用登记路径 |
| `ImportPrompt` | owner、alias、路径、取消令牌及共享回复端 |
| `PromptResourceError` | 用 `kind`、`path`、`message` 描述失败 |

## 最小读取流程

准备包含 `prompt.toml` 和 `content.md` 的目录，然后使用同步入口：

```rust
use std::path::Path;
use prompt_resource_core::{read_prompt, PromptInput, PromptReadLimits, PromptResourceError};

fn load(entry: &Path) -> Result<PromptInput, PromptResourceError> {
    read_prompt(entry, &PromptReadLimits::default())
}
```

清单 `role` 支持 `system`、`user`、`assistant`。正文采用 UTF-8 并包含有效文本。
默认清单预算为 1 MiB，正文预算为 8 MiB，可通过 `PromptReadLimits` 分别调整。
读取器在打开文件后和读取过程中检查预算，超出时返回 `TooLarge`。
异步使用方将此同步调用安排到 blocking worker。

## 消息资源元数据

`read_message_resource(manifest: &Path, limits: &PromptReadLimits) -> Result<margatroid_message::Message, PromptResourceError>`
直接接收清单文件路径。`message.toml` 根表只含非空 `messages` 数组，例如：

```toml
[[messages]]
type = "system"
content = { file = "soul.md" }

[[messages]]
type = "user"
content = "描述这张图。"
data = [{ media_type = "image/png", file = "assets/view.png" }]
```

每条必须声明 `type`，可带对象 `tag`、`extension`。禁止 `sequence`、未知字段、别名和非 JSON 值（日期时间、非有限浮点数）。

| type | 其他必填字段 | 其他可选字段 |
| --- | --- | --- |
| `system` | `content` | 无 |
| `user` | `content` | `data` |
| `assistant` | 无 | `request_id`、`reasoning`、`content`、`tool_calls`、`usage`、`stop_reason` |
| `tool_call` | `tool_call_id`、`tool_name`、`content`、布尔 `failed` | `data` |

`tool_calls` 每项为字符串 `id`、`tool_name`、`arguments`。`usage` 含无符号整数 `input_tokens`、`output_tokens`，可带 `cache_hit_tokens`。
`stop_reason` 只接受 `completed`、`tool_calls`、`length`、`content_filter`。除特别说明外文本字段均为字符串。

`content` 可直接写字符串，或只提供 `file` 读取 UTF-8 原文。`data` 每项严格为字符串 `media_type`、`file`，
读取后保留 `media_type`，以标准 Base64 字符串 `data` 替换 `file`。按原序交给 `AgentMessage` 反序列化校验，
全部成功才构造 `Message`；失败返回可用 `Display` 显示的错误，不交付部分结果。

清单和载荷均须为普通文件。引用以清单父目录为根，使用相对路径，不允许绝对路径、`..`、反斜杠、冒号或符号链接。
`manifest_bytes` 限制清单原始字节；`content_bytes` 是整组消息共享的额度，累计内联及外部正文的 UTF-8 字节和编码前的媒体字节，重复引用重复计费。
此入口不登记路径，不切换 `ImportPrompt` 或 `read_prompt`，也不在两种格式间回退。

## 集合与文件语义

`Prompts::insert` 保存路径并返回旧值；同 alias 可替换。
`prompt_path` 检查 owner 存活性与 alias，再借用集合中的路径。
集合管理与文件校验分别通过集合方法和 `read_prompt` 完成。

`read_prompt` 每次规范化入口、解析 TOML 并读取同目录的 `content.md`。
入口和正文须为普通文件，正文真实路径须位于入口父目录内。
文件缺失、路径错误、UTF-8 错误、定义错误和读取失败分别由错误枚举表达。
`ImportPrompt` 的克隆共享同一个可认领一次的 oneshot 回复端。

## 接口参考

- [crate 导出、World 扩展及读取器](src/lib.rs)。
- [消息解析](src/message.rs)、[独立临时目录测试](tests/message.rs)。
- [集合](src/components.rs)、[读取类型和预算](src/types.rs)。
- [事件协议](src/events.rs)、[错误枚举](src/error.rs)。
- [文件与集合测试](tests/resources.rs)：按次读取、角色、预算和 Entity generation。
- [异步导入方](../plugin/README.md)、[领域设计](../DESIGN.md)。
