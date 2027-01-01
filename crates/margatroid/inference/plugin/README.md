# inference_plugin

`inference_plugin` 将 [inference_core](../core/README.md) 的一次推理请求接到模型 HTTP、SSE 或 AWS EventStream，并向 Client 投递累计文本与最终消息。接入者提供模型文件、Sekaio 运行设施和具备相应组件的 Agent。

## 核心对象

Agent 创建时同步挂载 `ActiveInference::default()`。`inference_system` 通过 `.on()` 分别声明 `InferenceSessionCommit`、`InferenceCleanupFinished` 和 `InferenceRequest`。任一输入即可触发，同帧有多类输入时只运行一次，按上述顺序处理。

| 对象 | 职责 |
| --- | --- |
| `InferencePlugin` | `open(&Path)` 校验模型文件，返回 `routes` 和 `config_file` |
| `ModelConfigFile` | 每次执行重读路由，提供读取和原子替换闭包 |
| `ApiAdapter` | 按 provider/API 组合选择具体请求处理器及解码器 |
| `ProviderFragment` | 正文、思考、工具参数、usage 和终态的单一通道材料 |
| `StreamGate` / `ResponseAccumulator` | 接受分片、冻结结果、生成累计快照 |
| `StreamDelivery` | generation、tag、来源租约及 Client 投递 |

后五项中的适配与流实现属于插件内部；调用方通过 core 请求、结果和句柄协作。

## 装配与模型文件

Compose 负责准备运行时句柄、`client_core::Clients` 和调度，在 `PreUpdate` 中止控制之后的 `Update` 或 `PostUpdate` 注册系统。

```rust
let config = inference_plugin::InferencePlugin::open(path)?;
let http = inference_plugin::HttpRuntime::new(&world);
world.insert_resource(config.config_file);
world.insert_resource(config.routes);
world.insert_resource(inference_plugin::input_preparation());
world.insert_resource(http);
update.add_system(inference_plugin::inference_system);
```

```toml
[[models]]
id = "primary"
model = "gpt-4.1"
provider = "openai"
api_type = "responses"
base_url = "https://api.openai.com/v1"
api_key = "..."
context_window = "1m"
```

首次启动的最简模型配置为 `models = []`，对应空路由集合。应用服务可先启动，实际推理前通过模型配置入口添加有效路由并选择模型。

provider/API 的十六种组合及十种参考 KnownApi 映射与消息表达条件见 [领域矩阵](../README.md)。`context_window` 支持 k/m/b/t 后缀，默认 1m；可选字段包含 `thinking`、`reasoning_effort` 和 `provider_config`。文件读取上限为 1 MiB；配置错误、路由 id 缺失及组合错误以 `InferenceError` 返回。

core 原样传递 `provider_config`。厂商工厂按具体类型解析，遇到额外字段时报错。以下为完整路由条目；使用时填入实际模型、端点及有效凭据，`"..."` 仅表示待填的秘密值。

```toml
[[models]]
id = "azure"
provider = "azure"
api_type = "responses"
base_url = "https://example.openai.azure.com/openai/v1"
model = "gpt-4.1"
api_key = "..."
[models.provider_config]
deployment = "my-deployment"
api_version = "v1"
auth_mode = "api_key"
endpoint_mode = "v1"
developer_role = false

[[models]]
id = "codex"
provider = "codex"
api_type = "responses"
base_url = "https://chatgpt.com/backend-api/codex"
model = "gpt-5.4"
api_key = "..."
[models.provider_config]
account_id = "my-account-id"
transport = "sse"
supports_max_output_tokens = true
developer_role = true

[[models]]
id = "google"
provider = "google"
api_type = "generate_content"
base_url = "https://generativelanguage.googleapis.com/v1beta"
model = "gemini-2.5-pro"
api_key = "..."
[models.provider_config]
tool_choice = "AUTO"
[models.provider_config.capabilities]
images = true
thinking_budget = true
[models.provider_config.thinking]
include_thoughts = true
budget_tokens = 8192

[[models]]
id = "google-level"
provider = "google"
api_type = "generate_content"
base_url = "https://generativelanguage.googleapis.com/v1beta"
model = "gemini-3-pro-preview"
api_key = "..."
[models.provider_config]
tool_choice = "VALIDATED"
[models.provider_config.capabilities]
images = true
function_call_ids = true
multimodal_function_response = true
require_thought_signatures = true
thinking_level = true
strict_tools = true
[models.provider_config.thinking]
include_thoughts = true
level = "HIGH"

[[models]]
id = "vertex"
provider = "vertex"
api_type = "generate_content"
base_url = "https://us-central1-aiplatform.googleapis.com/v1"
model = "gemini-2.5-pro"
api_key = "..."
[models.provider_config]
auth = "access_token"
endpoint_scope = "project"
project = "my-project"
location = "us-central1"
publisher = "google"
[models.provider_config.google.capabilities]
images = true

[[models]]
id = "bedrock"
provider = "bedrock"
api_type = "converse"
base_url = "https://bedrock-runtime.us-east-1.amazonaws.com"
model = "anthropic.claude-sonnet-4-20250514-v1:0"
[models.provider_config]
region = "us-east-1"
[models.provider_config.auth]
type = "sig_v4"
access_key_id = "..."
secret_access_key = "..."
session_token = "..."

[[models]]
id = "mistral"
provider = "mistral"
api_type = "chat_completions"
base_url = "https://api.mistral.ai"
model = "mistral-large-latest"
api_key = "..."
[models.provider_config]
cache_retention = "short"
tool_choice = "auto"

[[models]]
id = "pi"
provider = "pi"
api_type = "pi_messages"
base_url = "https://pi.example.com"
model = "my-model"
api_key = "..."
[models.provider_config]
reasoning = "medium"
cache_retention = "short"
tool_choice = "auto"
debug = false
```

### Azure 和 Codex

| 配置 | Azure | Codex |
| --- | --- | --- |
| 必填项 | `deployment`、`api_version`、`auth_mode` | `account_id`，路由 `api_key` 填有效的访问令牌 |
| 端点 | v1 模式，向 `base_url` 追加 `/responses?api-version=...`，请求体 `model` 取 `deployment` | 向完整 API 前缀追加 `/responses`，传输方式为 `sse` |
| 请求头 | `auth_mode=api_key` 发送 `api-key`，`bearer_token` 使用 Bearer | `chatgpt-account-id`、`OpenAI-Beta: responses=experimental`、`originator: margatroid` |

两者都可通过 `developer_role` 将 `system` 输入转为 `developer`。`thinking` 取 `enabled` 或 `disabled`，`effort` 接受 `none/minimal/low/medium/high/xhigh/max`。

Codex 的 `service_tier` 支持 `auto/default/flex/scale/priority/fast/ultrafast`。会话摘要写入 `prompt_cache_key`、`session-id` 和 `x-client-request-id`。

适配器通过 SSE 读取 Responses 流。应用负责 OAuth 登录、令牌刷新、WebSocket 连接与增量复用。

### Google 和 Vertex

Google 使用 `x-goog-api-key`。示例的 API 前缀含 `/v1beta`，适配器追加 `/models/{model}:streamGenerateContent?alt=sse`。

- `capabilities`：`images`、`function_call_ids`、`multimodal_function_response`、`require_thought_signatures`、`thinking_budget`、`thinking_level`、`strict_tools`，默认均为 `false`。
- `thinking`：`include_thoughts` 默认为 `false`。`budget_tokens`（最小值 -1）和 `level`（`MINIMAL/LOW/MEDIUM/HIGH/XHIGH`）按已启用的能力二选一。
- `tool_choice`：`AUTO/NONE/ANY/VALIDATED`。选择 `VALIDATED` 时设置 `capabilities.strict_tools=true`。`cached_content` 可选。

Google 和 Vertex 使用供应商的 `thinking` 对象。设置路由级 `thinking` 或 `reasoning_effort` 时，配置校验失败。

Vertex 将以上配置放入 `provider_config.google`。默认 `auth=api_key` 发送 `x-goog-api-key`；`auth=access_token` 使用路由 `api_key` 发送 Bearer。应用负责 ADC、profile、浏览器 OAuth 登录和令牌刷新。

`publisher` 默认为 `google`。`endpoint_scope` 决定路径：

| 模式 | 参数 | 路径 |
| --- | --- | --- |
| `project`（默认） | 填写 `project` 和 `location` | `/projects/{project}/locations/{location}/publishers/{publisher}/models/{model}:streamGenerateContent?alt=sse` |
| `collection` | 省略 `project` 和 `location` | `/publishers/{publisher}/models/{model}:streamGenerateContent?alt=sse` |

### Bedrock

路由 `api_key` 留空或省略，凭据填入 `provider_config.auth`。应用负责读取环境变量、AWS profile、SSO 和刷新凭据。

- `sig_v4`：使用上例的 AWS 凭据，长期凭据省略 `session_token`。显式指定的区域参与 `bedrock` 服务签名。
- Bearer：使用 `{type="bearer",token="..."}`。

URL 追加 `/model/{encoded-model}/converse-stream`，响应类型为 `application/vnd.amazon.eventstream`。路由级 `thinking` 或 `reasoning_effort` 会触发配置错误。已有 `reasoning` 从同源扩展恢复。

`provider_config.cache={system=true,tools=true,last_user=true,ttl="1h"}` 指定缓存位置。三个开关默认关闭，`ttl` 支持 `default`（默认）和 `1h`。

| 开关 | `cachePoint` 插入位置 |
| --- | --- |
| `system` | 最后一个系统块之后 |
| `tools` | 最后一个工具定义之后 |
| `last_user` | 最后一条用户消息末尾 |

省略缓存配置时保留原请求。指定的目标缺失时返回错误。缓存策略参与 `scope` 计算，`prefix` 按原始领域消息和工具定义计算。

### Mistral 和 Pi

两者均使用 Bearer。Mistral 向服务或网关前缀追加 `/v1/chat/completions`，Pi 追加 `/messages`。

| 配置项 | Mistral | Pi |
| --- | --- | --- |
| 推理 | `prompt_mode=reasoning`，`reasoning_effort=none/low/medium/high/max` | `reasoning=minimal/low/medium/high/xhigh/max`，省略时关闭 |
| `cache_retention` | `none/short/long` | `none/short/long` |
| `tool_choice` | `auto/none/any/required` | `auto/none/required` |

两者还支持指定函数，例如 `tool_choice={type="function",function={name="my_tool"}}`。

Mistral 的路由 `thinking` 支持 `enabled/reasoning/disabled/off`。`reasoning_effort` 在路由或 `provider_config` 中任选一处填写。工具执行失败时，原 `content` 前加 `[tool error] `，原文空白和媒体关联保持原样。`short`、`long` 把会话摘要写入 `prompt_cache_key` 和 `x-affinity`。

Pi 的路由 `thinking` 会触发校验错误。路由 `reasoning_effort` 和配置 `reasoning` 二选一。`debug` 默认关闭，启用时追加 `?debug=1`。请求选项使用 `temperature`、`maxTokens` 和会话摘要 `sessionId`。

## 一次调用的执行路径

1. 按 [HTTP 测试](../../compose/tests/inference_http.rs) 准备 Agent、Address、`ActiveInference` 与 Tools，发送 `InferenceRequest` 并保留 oneshot receiver。
2. 受理时核对 Entity、Agent 状态、显式 turn 与当前推理，固定消息、工具定义、实例和投递来源。
3. 监督任务重读模型文件，构造 `DomainRequest`，经具体 `TryFrom` 和厂商特化生成 HTTP 请求。
4. HTTP worker 向容量 32 的通道写入分片，消费端在接受门内更新唯一累积器，锁外投递文本快照。
5. 正常完成先等待HTTP worker join，再交付oneshot与一次full；已知错误先交付失败，监督继续等待清理。调用方通过 `InferenceHandle::wait_finished()` 等待监督任务结束。

完整测试使用本地 HTTP 服务捕获端点、认证头及请求体，再核对回复和任务结束，适合复制其装配与事件调用方式。

取消句柄仅弱引用本次流接受门。监督任务完成时移交累积器中的响应数据，Agent 留存的上次任务句柄与正文生命周期相互独立。分片和终态帧借用已取得的内容直接编码。

`agent.message.chunk.sync` 携带同一 generation 下递增的 sequence，以及完整累计的 `content` 和 `reasoning`。仅生成成功时发送 `agent.message.full.sync`，字段为 `address`、`turn`、`tag`、`generation` 和完整 assistant `message`，省略 `history_sequence` 和 `error`。生成失败时，即使已发 chunk，也只通过原 oneshot 返回错误，由 Driver 处理通知和日志。

两个出口都携带受理时固定的 tag 对象，省略时输出 null。完整 assistant 消息也携带已提供的 tag。Driver 定义 tag 内部字段，可用 token 关联推理、压缩与重试。tag 留在消息元数据中，厂商 HTTP 仅使用领域消息与参数。

## 错误、取消与预算

取消同步冻结接受门，普通取消返回已接受正文及思考的 `completed`，工具调用与 usage 为空。来源替换使用 `retire_source()`，等待任务结束使用 `wait_finished()`；清理超预算返回 `CleanupFailed`，监督继续等待任务 join。

HTTP 错误在 `details` 中提供 `http_status` 和可用的 `provider_code`、`provider_type`、`request_id`。HTTP 413 或明确表示请求体超限的错误码或类型映射为 `RequestBodyTooLarge`。

诊断内容经过限长和脱敏，范围包括 Authorization、Azure `api-key`、Google `x-goog-api-key`、AWS 临时凭据和访问密钥 ID。各协议入口校验终态、工具 ID、名称、参数及图片格式和大小。

原有九种具体厂商处理器各自选择对应的 `ProviderDecoder` 原生变体并持有 `NativeDecoder`，复用 `FormatDecoder` 的字节缓冲、协议校验与终态处理，在厂商边界捕获原生项元数据及通用文本区间。OpenAI Responses 路径识别 `response.metadata`，校验 metadata 对象和长度大于零的 response_id 后消费。

协议解码器遇到映射范围外的事件、输出项、内容块或增量类型时记录兼容警告。只有已识别的数据进入正文、思考、工具调用、usage 和原生扩展。`response.audio.done` 与 `response.audio.delta` 仅触发报告，解码器继续等待整轮响应的真实终态。

Responses 解码器只在尚未创建输出项的起始阶段兼容重复的 `response.created`。有效 ID 相同且创建事件完全一致时忽略重放（`ignore_replay`）。若首次创建状态为 `queued`，随后收到 `response.queued`，期间只有排队通知及不带输出项索引的简单 `response.audio.delta`，则允许一次切换到不同 ID 的 `in_progress` 创建事件（`queued_handoff`）。切换后若事件显式携带与新响应冲突的响应 ID，解码失败。两种兼容路径均不结束响应，仍需通过正常输出和终态校验。

进入生成阶段、绑定元数据、出现输出项或无法确认起始状态时，重复创建仍报 `ResponseInvalid`（`reject`）。`inference.decode` 记录判定、两次创建的受限 ID、状态、序列号、间隔、近期事件及输出情况，不记录正文、思考、工具参数或音频载荷。

Google/Vertex 报告额外 part 字段并保留已知字段。Bedrock 与 Pi 按协议索引跟踪仅供诊断的块，保持后续内容关联。Mistral 报告映射外的字符串内容类型。诊断只保留额外元数据的结构信息。

已知项按协议正常结束。响应仅含映射外内容时，领域结果校验报告可用内容为空。JSON 损坏、已知字段类型错误、已知内容或工具参数矛盾、上游明确报错、真实终态缺失、结束原因超出协议映射或预算超限时，推理失败。请求端独立校验输入能力、路由组合及配置。

兼容诊断独立于正文分片，仅驻请求内存。每轮最多记录 32 类协议映射外的行为，重复或超限的行为在请求结束时报告合并次数。Responses 诊断仅含有界事件名、最近 8 个事件类型（连续相同类型合并）、输出项计数和固定字段的 JSON 类型及长度。原始正文、媒体、ID 和字段值留在解码侧。

HTTP worker 每次解码后及退出时提取诊断，覆盖 EOF 解码产生的报告。同一字节块中后续事件失败时，已产生的诊断仍保留。清理等待 worker 结束和日志写入完成。

诊断先清理实际认证值和 URL，再限制为 4096 字符。绑定 Agent 时通过 `storage_core::append_agent_log` 写入既有 Agent 日志并触发提交探针（`source=host`、`stage=inference.decode`，附 Agent/request/turn/instance）。独立运行时使用受过滤配置控制的 `tracing::warn`。

日志写入或 join 失败时，通过 `tracing::error` 输出该条已脱敏诊断，继续尝试其余条目，最终返回 `CleanupFailed`。报告失败优先于取消，同时保留原推理失败说明。日志库、持久布局、领域消息字段和前端事件均沿用既有结构。

OpenAI Responses 的流式 `error` 和 `response.failed` 以 `ProviderError` 交付。适配器按具体错误码（缺失时取错误类型）生成布尔 `details.retryable`，涵盖 `upstream_error`、`stream_read_error` 等临时故障；列表外的码对应 false。重试建议仅取自本地映射，独立于上游自报的重试开关。HTTP 边界保留该建议与可用的 provider_code、provider_type、request_id，先脱敏再按 4096/48/48/96 字符限制消息和机器字段。

`ResponseStatus` 仅对 HTTP 408、425、429、500、502、503、504 建议重试。Assistant 普通推理对这两种错误只接受布尔 true，重试间隔 5 秒，最多追加 5 次。协议错误 `ResponseInvalid` 直接结束本轮尝试；请求体超限仍走压缩恢复。

各 API 将结束原因统一映射为 completed、tool_calls、length 或 content_filter。Chat 使用 stop/tool_calls/length/content_filter；Messages 使用 end_turn/stop_sequence/tool_use/max_tokens/model_context_window_exceeded/refusal；Responses 根据正常终态、输出类型、refusal 内容及明确的 incomplete 原因映射。当前 API 枚举外的值（含其他 API 的专用值）返回 ResponseInvalid。Driver 的 tag 对象表达压缩和重试。

整体默认期限 180 秒，连接超时 30 秒，流开始后的读取空闲上限 60 秒；响应总量 128 MiB、单 SSE 事件或 AWS EventStream 帧 4 MiB。首响应等待采用整体剩余期限。

## 源码与测试导航

- [安装入口](src/lib.rs)、[事件系统](src/system.rs)、[受理与监督](src/handler.rs)、[具体转换及解码](src/types.rs)。
- [Google/Vertex](src/google.rs)、[Bedrock](src/bedrock.rs)、[Azure/Codex](src/responses_providers.rs)、[Mistral](src/mistral.rs)、[Pi](src/pi.rs)：同一 src 目录中的私有模块，持有对应 typed 配置、具体处理器及原生解码状态。
- [适配测试](tests/internal/adapters.rs)：具体处理器、跨格式消息与 reasoning-only。
- [流测试](tests/internal/stream.rs)：真实 HTTP、原生 Responses/Messages 顺序与来源校验、取消、任务 join、累计快照和 tag。
- [工具定义测试](tests/internal/tool_contract.rs)：当前 Tools 快照及完整大目录。
- [工具结果校验](tests/internal/call_validation.rs)：结构完整性及安全诊断。

## 参考行为、缓存与原生扩展

行为参考版本及许可见 [Inference README](../README.md#行为参考版本)。具体格式请求由 `TryFrom<DomainRequest>` 构造；`ApiAdapter` 按显式 provider/API 分派有类型的厂商 `process_request`，由具体处理器组合格式字段、原生选项、认证、端点及响应解码器。

受理时分别冻结 `Agent::session_identity()` 和可选 `session_extension` 快照，会话状态保持原值。OpenAI Chat/Responses 只对稳定身份计算 SHA-256，64 位小写十六进制结果同时用于请求体 `prompt_cache_key` 与 `session_id`、`x-client-request-id` 请求头。Anthropic Messages 的末个 system 块、末个工具及最后 user 消息末块使用 ephemeral 缓存标记。

OpenAI 的 `reasoning_effort` 支持 `none/minimal/low/medium/high/xhigh`；`thinking=enabled` 使用所配 effort 或默认 `medium`，disabled 使用 `none`。Chat 写入 `reasoning_effort`，Responses 写入 `reasoning={effort,summary:"auto"}` 并请求 `reasoning.encrypted_content`。

OpenRouter Chat 支持相同六种 effort，也可单独配置 effort；显式 thinking 才生成 `reasoning.enabled`，effort 写入 `reasoning.effort`。OpenAI/OpenRouter 的 disabled 搭配 none 以外的显式 effort 时返回 `InvalidModelRoute`。DeepSeek Chat 的 `thinking` 支持 `enabled/disabled`，enabled 配合 `reasoning_effort=high/max`。

Anthropic Messages 的 `thinking=enabled` 生成 `thinking={type:"enabled",budget_tokens:1024,display:"summarized"}`，要求本次 `max_output_tokens>1024`；max_output_tokens 为 1024 或更低时返回 `InvalidParameters`。

disabled 生成 `{type:"disabled"}`；显式 adaptive 生成 `{type:"adaptive",display:"summarized"}`，可配 `reasoning_effort=low/medium/high/max`，写入 `output_config.effort`。该 effort 要求 adaptive，否则返回 `InvalidModelRoute`。其余组合接受省略 thinking/effort 的配置；提供这些选项时返回 `InvalidModelRoute`。

OpenRouter Responses 以 bearer 鉴权调用 `/responses`，写入 `prompt_cache_key`、`x-session-id` 并请求 `reasoning.encrypted_content`。OpenRouter Messages 以 `x-api-key` 和 `anthropic-version: 2023-06-01` 调用 `/messages`，附上 `x-session-id`，缓存块位置沿用 Anthropic Messages。两个 OpenRouter 原生解码路径分别绑定 `provider=openrouter`，以同一格式的原生还原函数解释自己的扩展。

OpenAI、DeepSeek 与 OpenRouter Chat 在原生边界捕获 `reasoning.text`、`reasoning.summary`、`reasoning.encrypted`，以及字符串 `reasoning_opaque`。文本与 summary 合并流片后变为单份 reasoning 的区间；加密详情保留 data。

原始 `reasoning`、`reasoning_content`、`reasoning_text` 的字段选择随来源保留，`reasoning_text` 由原生 wrapper 归一后进入公共解码器。映射外的详情类型仅触发兼容警告，解码器继续处理已知正文、思考和工具调用。

来源匹配时，`restore_chat_message` 将详情、签名、opaque 及原始 reasoning 字段还原到具体 Chat assistant；来源失效时继续按目标正文、工具与思考能力构造请求。OpenRouter Chat 亦附上会话摘要 `x-session-id`。

已有分页只在构造推理输入时按批次加载。插件在独占的输入上核对扩展版本、消息 guard 和原始 UTF-8 字节边界后压缩相邻区间；存储、Lua 和网络导出值保持原样。发送前仍校验来源。

连续的文本增量只延长同一原生项、块或 part 的末尾字节区间，位置间断、类型变化或跨 part 时分别保留区间。Responses、Messages、Bedrock 和 Pi 的分片沿用原显示频率。

Responses 的原生扩展分别以 `content_parts`、`summary_parts`、`reasoning_parts` 保存数字索引与字节区间，按原类型重建正文、refusal、summary 与 reasoning 内容。相同索引的类型变化返回 `ResponseInvalid`。

原生 metadata 字段按字符串类型校验；phase 保留 `commentary/final_answer`，status 保留 `in_progress/completed/incomplete`；其他字符串值记录兼容警告并排除该元数据，类型错误时返回 `ResponseInvalid`。

三种 Responses 的纯思考历史要求匹配的原生布局；三种 Messages 的纯思考历史要求匹配布局中的实际 thinking 签名，否则在发出 HTTP 前返回 `InvalidParameters`。签名历史还原采用消息扩展，Anthropic 本次生成的 thinking 选项采用模型路由配置。

`InferenceMessage.extension` 在 Chat、Messages 和 Responses 转换时移入 `ApiMessage<T>.extension`。Responses 将同一条消息拆为多个输入项时，各项通过 Arc 共享同一份扩展，校验材料由首项持有，回放按来源索引分组校验。

具体请求携带通用 `session_identity`，Chat/Messages/Responses/Google 还保留来源校验后的 `session_extension` value；这些私有字段通过 `serde skip` 留在特化边界。缓存键只取稳定身份的 SHA-256 摘要，独立于可变状态。

原生响应扩展的字段为 `version/provider/api/model/scope/prefix/guard/items`。`version=1`；scope 为端点、API key 及路由 thinking/effort 配置的长度前缀 SHA-256 摘要；prefix 先计入工具定义 JSON，再计入按原始领域字段构造的消息 JSON 前缀（省略顶层 extension），每项采用长度前缀编码并计算 SHA-256；guard 校验正文、思考及工具调用内容。items 保存原生身份、签名、加密材料和文本字节区间；正文与可读思考仍取自单份领域内容。

处理器逐项核对来源、工具定义、前缀及 guard：OpenAI/OpenRouter Responses 还原 message/reasoning/function_call 项；Anthropic/OpenRouter Messages 还原 text/thinking/redacted_thinking/tool_use 块，并要求 thinking 的实际签名。Messages 在原生还原后合并相邻同角色内容。

`handle_inference` 登记共享句柄后直接调用 `AsyncRuntimeHandle::spawn`。提交失败或启动前取消时，launch guard 在释放时以 `TaskPanicked` 完成原回复和待启动句柄。提交失败时，提交方发送清理通知。

受理后，启动端直接用交接错误或启动 panic 对应的 `TaskPanicked` 完成补偿。启动结果由启动端就地处理。同一任务等待共享句柄确认启动失败或任务 join 后才发送 `InferenceCleanupFinished`。运行时停止受理后，原任务继续负责等待。

ProviderFragment::Extension 与 SessionExtension 通过唯一累积器传递响应更新，二者计入现有响应字节预算。完整消息投影只带消息 extension。监督任务通过 `InferenceSessionCommit` 提交带路由来源的会话字符串，等待 `Reply` 确认 World 提交后才发送 full 和原 oneshot 回复。取消、来源退役、实例或请求替换及 Closing 均使写回失败。`WorldAgentExt::agent_set_session_extension` 的 Agent 插件回调负责数据库先于内存更新。

会话持久格式为 `SessionEnvelope { version: 1, source: SessionSource { provider, api, model, scope }, value: String }`。scope 对 `(base_url, api_key, provider_config, thinking, reasoning_effort)` 的 JSON 元组编码计算 SHA-256，仅保存 64 位小写十六进制摘要。

`build_request` 要求保存值结构正确、字段限于上述定义、版本为 v1 且 scope 格式合法。校验失败时返回已隐藏私有数据的 `InvalidRequest`。来源有差异时，本次请求省略状态，保存值保持原样。

持久 envelope 和 value 仅供插件内部使用，厂商 HTTP 沿用原有 wire 字段。当前解码器将 `SessionExtension` 留空。响应状态变化时稳定身份保持原值，已有消息 extension 经各自的原生来源校验后可跨重启回放。

Azure/Codex 的原生 Responses 扩展沿用 `items` 布局；Codex 解码身份为 `provider=openai-codex`，其 `response.done` 按 response.status 映射合法终态。

Google/Vertex 扩展使用 `parts` 保存文本区间、函数 wire ID 和 thought signature，scope 绑定端点、认证、typed 配置及资源前缀，该消息来源作用域独立于会话状态。

Mistral 使用 `parts` 与可选 response_id，Pi 使用 `blocks` 与 `metadata`，各自同时核对版本、来源、前文及内容摘要；签名和原生响应元数据按具体协议保存，可读正文和思考继续引用领域消息的唯一文本。Mistral/Pi scope 将端点摘要、实际 key 及解析 route 选项后的有效 typed 配置再次编码计算摘要，扩展仅保存该摘要。Google 连续同类型分片保留最后一个含内容的签名，同时保留独立签名块及必要边界。

正文、思考和工具调用均为空的 assistant 需提供至少含一个字段的 extension。通用 normalize 原样传递扩展，具体厂商边界负责恢复并校验原生内容。空对象、错误来源或目标协议映射外的 opaque 对象触发空消息校验错误。

Pi 的空 thinking 仅在同源原生块 `redacted=true` 且签名长度大于零时合法。Google 的同源真实 signature-only part、Messages redacted-only 块及 Responses encrypted-only 项各自按对应来源恢复。
