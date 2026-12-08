# inference_plugin

`inference_plugin` 将 [inference_core](../core/README.md) 的一次推理请求接到模型 HTTP/SSE，并向 Client 投递累计文本与最终消息。接入者提供模型文件、mecs 运行设施和具备相应组件的 Agent。

## 核心对象

| 对象 | 职责 |
| --- | --- |
| `InferencePlugin` | `open(&Path)` 校验模型文件，`with_schedule` 选择运行阶段 |
| `ModelConfigFile` | 每次执行重读路由，提供读取和原子替换闭包 |
| `ApiAdapter` | 按 provider/API 组合选择具体请求处理器及解码器 |
| `ProviderFragment` | 正文、思考、工具参数、usage 和终态的单一通道材料 |
| `StreamGate` / `ResponseAccumulator` | 接受分片、冻结结果、生成累计快照 |
| `StreamDelivery` | generation、tag、来源租约及 Client 投递 |

后五项中的适配与流实现属于插件内部；调用方通过 core 请求、结果和句柄协作。

## 装配与模型文件

安装顺序及公开调用如下，执行环境使用 Tokio，模型文件路径由应用提供。

```rust
use app_runtime_plugin::RuntimePlugin;
use async_runtime_plugin::AsyncRuntimePlugin;
use closure_plugin::{AppClosureExt, ClosurePlugin};
use core_plugin::App;
use inference_plugin::InferencePlugin;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = App::new();
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(AsyncRuntimePlugin)
        .add_plugin(ClosurePlugin)
        .add_closure_system(RuntimePlugin::UPDATE)
        .add_plugin(InferencePlugin::open(Path::new("models.toml"))?);
    Ok(())
}
```

默认 schedule 为 `UPDATE`，支持 `UPDATE`、`POST_UPDATE`，二者均在 `PRE_UPDATE` 中止控制之后执行。插件按一次安装配置并检查运行资源与闭包入口。

```toml
[[models]]
id = "primary"
model = "gpt-4.1"
provider = "openai"
api_type = "responses"
base_url = "https://api.openai.com/v1"
api_key = "application-supplied-key"
context_window = "1m"
```

首次启动的最简模型配置为 `models = []`，对应空路由集合。应用服务可先启动，实际推理前通过模型配置入口添加有效路由并选择模型。

provider/API 的九种组合与消息表达条件见 [领域矩阵](../README.md)。`context_window` 支持 k/m/b/t 后缀，默认 1m；可选字段包含 `thinking` 和 `reasoning_effort`。文件读取上限为 1 MiB；配置错误、路由 id 缺失及组合错误以 `InferenceError` 返回。

## 一次调用的执行路径

1. 按 [HTTP 测试](../../compose/tests/inference_http.rs) 准备 Agent、Address、`ActiveInference` 与 Tools，发送 `InferenceRequest` 并保留 oneshot receiver。
2. 受理时核对 Entity、Agent 状态、显式 turn 与当前推理，固定消息、工具定义、实例和投递来源。
3. 监督任务重读模型文件，构造 `DomainRequest`，经具体 `TryFrom` 和厂商特化生成 HTTP 请求。
4. HTTP worker 向容量 32 的通道写入分片，消费端在接受门内更新唯一累积器，锁外投递文本快照。
5. 正常完成先等待HTTP worker join，再交付oneshot与一次full；已知错误先交付失败，监督继续等待清理。调用方通过 `InferenceHandle::wait_finished()` 等待监督任务结束。

完整测试使用本地 HTTP 服务捕获端点、认证头及请求体，再核对回复和任务结束，适合复制其装配与事件调用方式。

`agent.message.chunk.sync` 携带相同 generation 下的递增 sequence、完整累计 `content` 与 `reasoning`。`agent.message.full.sync` 携带最终内部消息、`history_sequence=null` 和 nullable error。两种出口均携带本次请求固定的tag对象，省略时为null；完整assistant/error消息在提供tag时携带相同对象。tag内部字段由Driver定义，可使用token关联推理、压缩与重试；对象内容保留在消息元数据边界，厂商HTTP仅使用领域消息与参数。

## 错误、取消与预算

取消同步冻结接受门，普通取消返回已接受正文及思考的 `completed`，工具调用与 usage 为空。来源替换使用 `retire_source()`，任务收口使用 `wait_finished()`；清理超预算返回 `CleanupFailed`，监督继续等待真实 join。

全部HTTP失败在details中提供http_status，以及可用的provider_code、provider_type和request_id，供Driver按状态与机器字段决定后续处理。HTTP 413 或明确的请求体超限机器 code/type 映射为 `RequestBodyTooLarge`。诊断文本经认证信息清理及有界读取后交付。协议终态、工具 ID/名称/参数完整性、图片格式及大小均按对应入口校验。

九种具体厂商处理器各自选择对应的 `ProviderDecoder` 原生变体并持有 `NativeDecoder`，复用 `FormatDecoder` 的字节缓冲、协议校验与终态处理，在厂商边界捕获原生项元数据及通用文本区间。OpenAI Responses 路径同时识别 `response.metadata`：校验 metadata 对象和非空 response_id 后消费。通用 Responses 未知事件返回 `ResponseInvalid` 并附上有界事件名。

OpenAI Responses的流式error和response.failed由厂商特化提取code/message，沿既有ResponseInvalid错误消息交付，details保留可用的provider_code、provider_type和request_id。HTTP边界先清理实际认证值与URL，再应用4096字符消息预算；机器字段分别采用48、48、96字符预算。错误字段缺失时保留事件类型与通用失败说明。

结束原因由各API格式解码后统一为completed、tool_calls、length或content_filter。Chat使用stop/tool_calls/length/content_filter；Messages使用end_turn/stop_sequence/tool_use/max_tokens/model_context_window_exceeded/refusal；Responses从正常终态、输出类型、拒绝内容及明确的incomplete原因取得语义。未知或属于其他API的结束值返回ResponseInvalid；压缩和重试由Driver对象tag表达。

整体默认期限 180 秒，连接超时 30 秒，流开始后的读取空闲上限 60 秒；响应总量 128 MiB、单 SSE 事件 4 MiB。首响应等待采用整体剩余期限。

## 源码与测试导航

- [安装入口](src/lib.rs)、[事件系统](src/system.rs)、[受理与监督](src/handler.rs)、[具体转换及解码](src/types.rs)。
- [适配测试](tests/internal/adapters.rs)：具体处理器、跨格式消息与 reasoning-only。
- [流测试](tests/internal/stream.rs)：真实 HTTP、原生 Responses/Messages 顺序与来源校验、取消、真实 join、累计快照和 tag。
- [工具定义测试](tests/internal/tool_contract.rs)：当前 Tools 快照及完整大目录。
- [工具结果校验](tests/internal/call_validation.rs)：结构完整性及安全诊断。


## 参考行为、缓存与原生扩展

行为参考版本及许可见 [Inference README](../README.md#行为参考版本)。具体格式请求由 `TryFrom<DomainRequest>` 构造；`ApiAdapter` 按显式 provider/API 分派有类型的厂商 `process`，由具体处理器组合格式字段、原生选项、认证、端点及响应解码器。

受理时为尚无会话字符串的 Agent 保存 `Agent::instance()`，沿用已有值并冻结本次快照。OpenAI Chat/Responses 对完整会话字符串计算 SHA-256，64 位小写十六进制结果同时用于请求体 `prompt_cache_key` 与 `session_id`、`x-client-request-id` 请求头。Anthropic Messages 的末个 system 块、末个工具及最后 user 消息末块使用 ephemeral 缓存标记。

OpenAI 的 `reasoning_effort` 支持 `none/minimal/low/medium/high/xhigh`；`thinking=enabled` 使用所配 effort 或默认 `medium`，disabled 使用 `none`。Chat 写入 `reasoning_effort`，Responses 写入 `reasoning={effort,summary:"auto"}` 并请求 `reasoning.encrypted_content`。OpenRouter Chat 支持相同六种 effort，也可单独配置 effort；显式 thinking 才生成 `reasoning.enabled`，effort 写入 `reasoning.effort`。OpenAI/OpenRouter 的 disabled 与非 none effort 冲突时返回 `InvalidModelRoute`。DeepSeek Chat 的 `thinking` 支持 `enabled/disabled`，enabled 配合 `reasoning_effort=high/max`。

Anthropic Messages 的 `thinking=enabled` 生成 `thinking={type:"enabled",budget_tokens:1024,display:"summarized"}`，要求本次 `max_output_tokens>1024`；预算不足返回 `InvalidParameters`。disabled 生成 `{type:"disabled"}`；显式 adaptive 生成 `{type:"adaptive",display:"summarized"}`，可配 `reasoning_effort=low/medium/high/max`，写入 `output_config.effort`。该 effort 要求 adaptive，否则返回 `InvalidModelRoute`。其余组合接受省略 thinking/effort 的配置；提供这些选项时返回 `InvalidModelRoute`。

OpenRouter Responses 以 bearer 鉴权调用 `/responses`，写入 `prompt_cache_key`、`x-session-id` 并请求 `reasoning.encrypted_content`。OpenRouter Messages 以 `x-api-key` 和 `anthropic-version: 2023-06-01` 调用 `/messages`，附上 `x-session-id`，缓存块位置沿用 Anthropic Messages。两个 OpenRouter 原生解码路径分别绑定 `provider=openrouter`，以同一格式的原生还原函数解释自己的扩展。

OpenAI、DeepSeek 与 OpenRouter Chat 在原生边界捕获 `reasoning.text`、`reasoning.summary`、`reasoning.encrypted`，以及字符串 `reasoning_opaque`。文本与 summary 合并流片后变为单份 reasoning 的区间；加密详情保留 data。原始 `reasoning`、`reasoning_content`、`reasoning_text` 的字段选择随来源保留，`reasoning_text` 由原生 wrapper 归一后进入公共解码器。未知详情类型明确返回 `ResponseInvalid`。来源匹配时，`restore_chat_message` 将详情、签名、opaque 及原始 reasoning 字段还原到具体 Chat assistant；来源失效时继续按目标正文、工具与思考能力构造请求。OpenRouter Chat 亦附上会话摘要 `x-session-id`。

Responses 的原生扩展分别以 `content_parts`、`summary_parts`、`reasoning_parts` 保存数字索引与字节区间，按原类型重建正文、refusal、summary 与 reasoning 内容。相同索引的类型变化返回 `ResponseInvalid`。原生 metadata 字段按字符串类型校验；phase 接受 `commentary/final_answer`，status 接受 `in_progress/completed/incomplete`。三种 Responses 的纯思考历史要求匹配的原生布局；三种 Messages 的纯思考历史要求匹配布局中的实际 thinking 签名，否则在发出 HTTP 前返回 `InvalidParameters`。签名历史还原采用消息扩展，Anthropic 本次生成的 thinking 选项采用模型路由配置。

`InferenceMessage.extension` 对应 `ApiMessage<T>.extension`；具体请求携带 `session_extension`，这些字段通过 `serde skip` 留在特化边界。原生响应扩展的字段为 `version/provider/api/model/scope/prefix/guard/items`。`version=1`；scope 为端点、API key 及路由 thinking/effort 配置的长度前缀 SHA-256 摘要；prefix 先计入工具定义 JSON，再计入移除 extension 后的原始领域消息前缀，每项采用长度前缀编码并计算 SHA-256；guard 校验正文、思考及工具调用内容。items 保存原生身份、签名、加密材料和文本字节区间；正文与可读思考仍取自单份领域内容。处理器逐项核对来源、工具定义、前缀及 guard：OpenAI/OpenRouter Responses 还原 message/reasoning/function_call 项；Anthropic/OpenRouter Messages 还原 text/thinking/redacted_thinking/tool_use 块，并要求 thinking 的实际签名。Messages 在原生还原后合并相邻同角色内容。

ProviderFragment::Extension与SessionExtension通过唯一累积器传递响应更新，二者计入现有响应字节预算。完整消息投影只带消息extension，Agent会话字符串只提交给World。HttpRuntime持有Arc<WorldClosureSender>，执行材料仅持Weak，排队启动保持无自持队列环；成功会话更新等待实际World提交，再发送full和原oneshot回复。取消、来源退役、实例或请求替换及Closing均拒绝会话写回。
