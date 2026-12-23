# Inference

Inference 为 Agent 执行一次模型推理，将完整消息上下文转换为选定 API 请求，并返回统一的正文、思考、工具调用和用量。开发者可从本页选择接入层、模型组合与消息表达规则。

## 行为参考版本

Rust 适配器以固定副本 `@earendil-works/pi-ai 1.8.0` 及 DSH `0.2.3-alpha.4`（revision `da0d9842537f4ce472691d53ad9467eaa5a0b0a8`）的 `patches/@earendil-works__pi-ai@1.8.0.patch` 为行为参考，按十种 `KnownApi` 的 wire 协议实现六种具体请求格式、十六种显式厂商组合。核对副本为 `/tmp/margatroid-pi-reference-hfbkk3cp/pi-ai`，补丁 SHA-256 为 `ea28b0076c337ea67a1d01770a0b0721856143f595eb6ce3db9ea5699bb899da`。参考归属及完整 MIT 许可见 [NOTICE](../../../NOTICE)。协议字段、消息重建和缓存标记通过本地转换及 HTTP 捕获测试核对；缓存实际命中由上游服务、模型与连续请求内容共同决定。

响应兼容策略参考 DSH/pi-ai 对已知事件进行投影的方式，并要求所有未转换的未知行为明确报告。厂商解码边界容忍未知事件和内容类型，通用层收集有界诊断并经既有 Agent 日志或未绑定 tracing 输出，领域层继续只接受通用内容及真实终态。未知行为不静默丢弃，也不伪造内容或成功结束；损坏的已知协议数据、缺失终态及未知结束原因仍明确失败。请求输入能力与 provider/API 配置校验保持显式，不能用响应容忍策略绕过不支持的输入。具体规则见 [插件错误与预算](plugin/README.md#错误取消与预算)。

## 核心对象与接入层

| 对象 | 职责 | 入口 |
| --- | --- | --- |
| `InferenceMessage` | System、User、Assistant、Tool 领域消息 | [core 类型](core/src/types.rs) |
| `DomainRequest` | 消息、工具定义和公共采样参数 | [core README](core/README.md) |
| `InferenceRequest` | Agent、turn、tag、取消和唯一回复 | [事件](core/src/events.rs) |
| `InferenceHandle` | 冻结文本、取消和等待任务收口 | [core 类型](core/src/types.rs) |
| `ModelRoutes` / `ModelConfigFile` | 模型路由与配置文件操作 | [core 入口](core/src/lib.rs) |
| `InferencePlugin` | 路由重读、HTTP、SSE/AWS EventStream 和客户端投递 | [plugin README](plugin/README.md) |

core 依赖 mecs 与通用库；plugin 组合 Agent、Client、Tools、Storage 和 address 的公开契约。MCL 负责领域消息转换，Driver 负责显式记录历史，工具领域负责执行模型返回的调用。

## provider 与 API 矩阵

| provider | api_type | reasoning-only assistant 的请求投影 |
| --- | --- | --- |
| `openai` | `chat_completions` | 返回 `InvalidParameters` |
| `openai` | `responses` | 匹配扩展时还原原生 reasoning 项；其余纯思考项返回 `InvalidParameters` |
| `anthropic` | `messages` | 匹配原生扩展时还原已签名 thinking；其余纯思考项返回 `InvalidParameters` |
| `deepseek` | `chat_completions` | 由 thinking 选项及工具调用决定 `reasoning_content` |
| `deepseek` | `messages` | 匹配原生扩展时还原已签名 thinking；其余纯思考项返回 `InvalidParameters` |
| `deepseek` | `responses` | 匹配扩展时还原原生 reasoning 项；其余纯思考项返回 `InvalidParameters` |
| `openrouter` | `chat_completions` | 保留通用 Chat 请求中的 assistant 表达 |
| `openrouter` | `responses` | 匹配扩展时还原原生 reasoning 项；其余纯思考项返回 `InvalidParameters` |
| `openrouter` | `messages` | 匹配原生扩展时还原已签名 thinking；其余纯思考项返回 `InvalidParameters` |
| `azure` | `responses` | 来源匹配时还原原生 reasoning 项；其余纯思考项返回 `InvalidParameters` |
| `codex` | `responses` | 来源匹配时还原原生 reasoning 项；其余纯思考项返回 `InvalidParameters` |
| `google` | `generate_content` | 按显式能力及来源匹配的 thought signature 处理 |
| `vertex` | `generate_content` | 使用相同 Google 内容转换及签名规则 |
| `bedrock` | `converse` | reasoning 要求来源匹配的原生块扩展，否则明确失败 |
| `mistral` | `chat_completions` | 使用原生 thinking 内容块 |
| `pi` | `pi_messages` | 使用独立 transcript 的 thinking 块 |

`provider` 与 `api_type` 由配置显式指定；矩阵之外的组合返回路由错误。Messages 要求 `max_output_tokens`；Responses 要求 `stop` 为空，并以 `store=false` 提交完整本地上下文。

参考名称与配置标识的对应关系如下。`api_type` 使用格式名称，具体厂商由 `provider` 指定。

| DSH / pi-ai `KnownApi` | Margatroid `provider` | Margatroid `api_type` |
| --- | --- | --- |
| `openai-completions` | `openai`、`deepseek`、`openrouter` | `chat_completions` |
| `openai-responses` | `openai`、`deepseek`、`openrouter` | `responses` |
| `anthropic-messages` | `anthropic`、`deepseek`、`openrouter` | `messages` |
| `azure-openai-responses` | `azure` | `responses` |
| `openai-codex-responses` | `codex` | `responses` |
| `google-generative-ai` | `google` | `generate_content` |
| `google-vertex` | `vertex` | `generate_content` |
| `bedrock-converse-stream` | `bedrock` | `converse` |
| `mistral-conversations` | `mistral` | `chat_completions` |
| `pi-messages` | `pi` | `pi_messages` |

Mistral 的参考名称对应实际 `/v1/chat/completions`；Pi 使用自有 `/messages`、`{model,context,options}` 请求和 typed-block SSE。Bedrock 使用 AWS 二进制 EventStream，校验 prelude 与消息 CRC。Azure/Codex 使用完整 Responses SSE；Codex 接收应用提供的 access token 与 account ID，会话摘要用于缓存及关联请求头。模型名、端点、能力和凭据由应用显式配置，参考项目的模型目录和凭据获取流程属于独立能力。

## 消息表达与转换

转换依次经过三层：`DomainRequest` / `InferenceMessage` → 具体请求类型的 `TryFrom<DomainRequest>` → 具体厂商泛型处理器（新增处理器 `process_request`，原有处理器内部 `process`）。`T` 为 `ChatCompletionsRequest`、`MessagesRequest`、`ResponsesRequest`、`GoogleGenerateContentRequest`、`ConverseRequest` 或 `PiMessagesRequest`；`ApiAdapter` 负责十六种组合的显式分派及配套解码器选择。`ModelRoute.provider_config` 是 core 传递的不透明 JSON 值，各厂商工厂以拒绝未知字段的具体配置类型解释，生成有类型的请求字段。

| 输入 | 表达与条件 |
| --- | --- |
| 正文及工具关联 | 保留角色、调用 ID、工具名称、JSON 参数及结果配对 |
| `reasoning` | 领域消息保留一份原值，厂商特化层按扩展中的文本区间重建原生布局 |
| reasoning-only | 通用转换保留身份，最终投影采用上表规则 |
| 用户与工具图片 | JSON 集合键 `data`，每项含 `media_type` 和 base64 `data` |
| 图片格式 | PNG/JPEG/GIF/WebP；每条最多 8 张、每张 5 MiB、合计 20 MiB |
| 工具结果图片 | Messages/Responses/Bedrock/Pi 使用各自原生布局；通用 Chat 在整批结果后追加 user 图片投影，Mistral 恢复到 tool 内容；Google 按显式 multimodal 能力选择 functionResponse 或后续 user 图片 turn |

切换模型时，以同一份领域消息重新构造目标请求。可读思考统一输出为 `reasoning`；签名、加密材料与原生项身份在不透明 `extension` 内由对应厂商边界解释。正文或工具调用齐备的 assistant 保留相应内容。

正文、思考及工具调用均为空的 assistant 可携带非空 extension 交给具体边界判定，通用转换保持该对象不透明；省略或空对象仍不满足空消息准入。具体处理器只在来源、前文与内容摘要匹配且实际原生块合法时恢复，例如 Pi 的纯 redacted 签名块、Google 的真实 signature-only part、Messages 的 redacted-only 块或 Responses 的 encrypted-only 项。来源不匹配、无关 opaque 对象或缺少实际原生内容返回 `InvalidParameters`，原生隐藏内容保持在对应扩展内。

Google/Vertex 和 Bedrock 将开头的 system 消息映射到独立系统字段，遇到会话中途的 system 更新明确失败。Google 能力默认均为 false，基础配置表达文本及按名称关联的函数调用；图片、函数 ID、multimodal function response、签名要求、thinking budget/level 和 strict tools 按 `provider_config` 显式启用。Google budget 与 level 互斥，分别要求相应能力；要求 thought signature 时，缺少同源签名的 assistant 工具或思考输入失败。Bedrock 的工具 ID 保持原关联并校验 1–64 个字母、数字、下划线或连字符；空白正文及空 user/tool 结果明确失败。Mistral 使用可逆 ID 映射保持工具关联，失败工具结果按参考行为在原 content 前加 `[tool error] `，保留原文空白，并将图片放回已关联的 tool 内容；Pi 的工具结果从实际调用取得名称。Pi 拒绝 `top_p` 和 `stop`；Codex 拒绝 `top_p`，显式禁用 max-output 能力时收到该参数也明确失败。

## 一次完整推理

1. 从模型文件 `[[models]]` 配置选择 id，通过 `InferencePlugin::open` 安装推理处理。
2. 调用方发送含完整 Agent Entity、消息、参数及 oneshot 的 `InferenceRequest`；当前 Agent 的 Tools 固定为本次完整工具定义快照。
3. 监督任务重读模型文件、按三层转换构造 HTTP，请求与响应通过对应 API 编解码器处理。
4. `ProviderFragment` 经过接受门进入唯一累积器；文本变化发出累计 `content` / `reasoning` 快照，最终通过 oneshot 返回 `InferenceResponse`。
5. MCL 将结果转换为内部消息，Driver 按需调用 `history_append`；调用方通过句柄 `wait_finished()` 等待真实任务结束。

可运行的完整例子见 [真实 HTTP 测试](../compose/tests/inference_http.rs)，其中包含配置文件、Agent、请求、应用 tick、回复及 HTTP 捕获。

`turn=None` 表示自由调用；`Some(turn)` 要求 Running Agent 与当前回合匹配。tag是Driver自定义JSON对象，受理时固定，同一generation的chunk/full顶层携带同一对象，省略时输出null；完整assistant消息也携带已提供的tag。仅生成成功发送full；失败返回调用方，由Driver处理通知和日志。token、推理或压缩等字段的语义由Driver解释，厂商请求从纯领域消息构造。

取消先关闭接受门并冻结已接受文本，再请求 worker 退出；普通取消返回 `completed`，工具调用与 usage 为空。`wait_finished()` 对应监督任务真实 join；清理超预算返回 `CleanupFailed` 并保留监督。

## 接口与测试导航

- [core 公共契约](core/README.md)：请求、模型配置、结果与控制句柄。
- [plugin 装配](plugin/README.md)：运行依赖、模型文件和流出口。
- [具体转换测试](plugin/tests/internal/adapters.rs)：具体组合、reasoning 和媒体投影。
- [流与取消测试](plugin/tests/internal/stream.rs)：累计快照、tag、协议终态、原生项还原与来源校验、错误及清理。
- [工具定义测试](plugin/tests/internal/tool_contract.rs)：受理快照及大工具目录。

## 会话、缓存与消息扩展

Agent 的 `session_identity()` 是独立于运行实例、通过存储恢复的稳定字符串；每次受理将它复制到 `DomainRequest.session_identity`。可选 `session_extension` 只保存不透明厂商状态，状态更新不改变缓存身份。OpenAI Chat/Responses 将稳定身份的 SHA-256 小写 64 位十六进制摘要用于 `prompt_cache_key`、`session_id` 和 `x-client-request-id`。Anthropic Messages 在末个 system 块、末个工具定义及最后 user 消息的末块上设置 `cache_control={"type":"ephemeral"}`。

插件将持久会话状态编码为 `{"version":1,"source":{"provider":...,"api":...,"model":...,"scope":...},"value":...}`。scope 是 endpoint、auth、provider_config、thinking 与 reasoning_effort 的 JSON 元组编码 SHA-256 摘要，不保存原始端点、凭据或配置。请求构造时严格校验结构、版本及摘要格式；非法旧值明确返回 `InvalidRequest`，不自动迁移。来源不匹配时本次忽略 value，Agent 中的持久值保持原样。匹配的 value 只进入插件私有具体请求字段；当前解码器不生成会话更新，也没有新增厂商 wire 语义。

三层转换保持职责分离：`DomainRequest` / `InferenceMessage` 保存通用内容与不透明扩展；具体 `TryFrom<DomainRequest>` 构造格式请求并保留来源；各具体厂商泛型处理器特化原生字段及解码器。`ApiAdapter` 显式分派十六种组合，`T` 使用具体请求结构体。会话字段与 `ApiMessage<T>` 扩展以 `serde skip` 留在插件边界。OpenRouter Responses 使用 bearer 鉴权、`prompt_cache_key` 及 `x-session-id`；OpenRouter Messages 使用 `x-api-key`、`anthropic-version`、`x-session-id` 及 Messages 缓存标记。

九种原有组合均选择对应厂商的原生解码路径，捕获原生项身份、签名、加密材料和正文/思考区间，形成版本化消息扩展。Chat 支持 `reasoning.text`、`reasoning.summary`、`reasoning.encrypted` 详情及 `reasoning_opaque`，保留原始 `reasoning`、`reasoning_content` 或 `reasoning_text` 字段选择；未知详情类型记录兼容警告，继续处理已知内容。文本继续来自领域消息的唯一正文与思考。扩展逐项匹配 version、provider、API、model、认证端点与思考配置作用域、工具定义及原始领域前缀、内容 guard 后，具体处理器还原可表达的原生布局；其他目标采用各自的通用内容投影与上表失败条件。扩展响应沿唯一分片/累积器返回，成功会话更新以 HTTP 启动前捕获的实际路由来源包装，再复核 Agent 实例、来源及当前请求，经 World 的 Agent 提交入口保存后交付原回复。持久 envelope 和私有 value 不进入 HTTP 或客户端 full 消息；已有消息 extension 的来源与回放逻辑保持独立。

领域文本投影沿用Margatroid的流式累计规则：Responses摘要及思考片段按到达顺序进入同一reasoning字符串，原生回放通过分段区间还原各自的summary与content数组。pi-ai在展示文本中使用的摘要空行分隔属于其文本投影规则；本实现的原生请求分段由消息扩展保持。Chat按reasoning_content、reasoning、reasoning_text顺序采用首个非空字符串，详情中的重复明文复用已有区间，独有明文在完成时进入同一reasoning。

推理直接通过 `AsyncRuntimeHandle::spawn` 启动，启动失败由启动端直接补偿，不等待 World 更新。会话提交和真实任务 join 后的清理通知仍通过 `RuntimeEventSender` 投递插件私有事件，装配代码见 [plugin README](plugin/README.md)。
