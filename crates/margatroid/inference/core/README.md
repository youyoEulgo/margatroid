# inference_core

`inference_core` 提供厂商通用的推理消息、请求、结果与生命周期控制类型，适合 Rust 调用方、领域桥接和模型配置观察者接入。包依赖为 mecs `core_plugin`、Serde 与 Tokio；HTTP 执行由 [inference_plugin](../plugin/README.md) 装配。

## 核心对象

| 对象 | 用途 |
| --- | --- |
| `InferenceMessage` / `InferenceImage` | 结构化角色消息、思考、工具关联及图片 |
| `InferenceParameters` / `DomainRequest` | 路由选择键、采样参数与完整模型输入 |
| `InferenceRequest` / `InferenceReply<T>` | 执行身份、可选 turn/tag、取消及 oneshot 回复 |
| `InferenceResponse` | 正文、思考、工具调用、usage 和停止原因 |
| `ActiveInference` / `InferenceHandle` | Agent 当前推理与共享任务清理 |
| `ModelRoutes` / `AgentInferenceConfig` | 路由集合、Agent 参数及安全公共投影 |
| `ModelConfigFile` / `ModelObserverFactory` | 文件操作闭包及按 owner 绑定的变化回调 |

Agent 创建时同步挂载 `ActiveInference::default()`。`InferenceRequest.config.model` 对应路由 id，`ModelRoute.model` 对应上游模型名。

## 构造一份领域输入

下面使用公开类型完成输入构造、公共参数校验及序列化；具体格式转换由插件接续。

```rust
use inference_core::{DomainRequest, InferenceMessage, InferenceParameters};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = InferenceParameters {
        model: "primary".into(),
        temperature: None,
        max_output_tokens: Some(128),
        top_p: None,
        stop: vec![],
    };
    config.validate()?;
    let input = DomainRequest {
        session_identity: "stable-agent-session".into(),
        messages: vec![InferenceMessage::User {
            content: "请回答 hello".into(),
            images: vec![],
            extension: None,
        }],
        tools: vec![],
        config,
        session_extension: None,
    };
    let encoded = serde_json::to_value(&input)?;
    assert_eq!(encoded["messages"][0]["type"], "user");
    Ok(())
}
```

完整执行时，调用方将上述消息与参数放入 `InferenceRequest`，同时提供 `id`、`agent`、`turn`、`tag`、`cancel` 和 `reply`。`reply` 类型为 `Arc<Mutex<Option<oneshot::Sender<Result<InferenceResponse, InferenceError>>>>>`。事件发送与应用驱动的完整写法见 [HTTP 接入测试](../../compose/tests/inference_http.rs)。

`DomainRequest` 包含 `messages`、`tools`、`config`，以及从实际 Agent 取得的稳定 `session_identity: String` 和可选 `session_extension` 字符串快照。

执行身份和可选 JSON 对象 tag 由 `InferenceRequest` 承载，标签由 Driver 定义，在受理时固定，完整消息投影保留该对象；厂商路由及认证材料由 `ModelRoute` 承载。消息序列化时，用户与工具图片集合使用 `data`，工具参数使用 JSON 值。

core 原样传递 `ModelRoute.provider_config: Option<serde_json::Value>`。插件的厂商工厂按具体类型解析配置，遇到额外字段时报错。该配置与 provider、api_type、base_url、api_key 仅用于路由执行。`PublicModelInfo` 只提供安全模型字段，`DomainRequest` 和 `InferenceMessage` 采用各厂商共用的结构。

具体工厂校验 api_key。原有九种组合要求提供有效密钥；Bedrock 要求 api_key 为空，AWS 凭据取自显式配置的 provider_config.auth。完整配置见 [插件说明](../plugin/README.md)。

## 结果与任务控制

`InferenceResponse` 的 `stop_reason` 采用 `Completed`、`ToolCalls`、`Length`、`ContentFilter` 四种通用结束语义。适配器按具体 API 映射上游值，映射范围外的值返回 ResponseInvalid。tag 表达资源的压缩和重试状态。`empty_completed()` 返回空正文、空思考、空工具调用与空 usage 的普通完成结果。

`InferenceHandle::cancel()` 同步调用 `stop_stream` 后触发取消令牌；`wait_finished().await` 等待共享任务退出，支持多个等待者。`retire_source()` 用于 Agent 关闭或来源替换时淘汰来源帧。`ActiveInference.current` 在受理与清理期间持有本次句柄。

`AgentInferenceConfig::set(parameters, routes)` 更新参数并发布当前模型投影；`ModelRoutes::replace(entries, configs)` 刷新路由并逐一发布。`PublicModelInfo` 包含模型标识、provider、API、上下文窗口和思考选项；认证材料及 `provider_config` 留在路由执行侧。

## 源码与测试导航

- [公开导出与模型资源](src/lib.rs)：路由、观察工厂和文件闭包接口。
- [请求事件](src/events.rs)：`InferenceRequest` 及回复别名。
- [消息、结果与句柄](src/types.rs)：参数校验、序列化和任务等待。
- [Agent 组件](src/components.rs)：当前推理及模型公共投影。
- [错误类型](src/error.rs)：错误分类、说明与结构化 details。
- [真实 HTTP 调用](../../compose/tests/inference_http.rs) 与 [句柄清理测试](../plugin/tests/internal/stream.rs)。

## 通用内容与扩展

每种 `InferenceMessage` 的可选 `extension` 为 JSON 对象。接收时校验对象类型并保留内部字段。

`DomainRequest.session_identity` 是实际 Agent 的稳定身份，独立于运行实例和可变会话状态。存储恢复后身份保持原值，插件仅由该字段派生缓存键。

`DomainRequest.session_extension` 是 Agent 保存的可选状态快照。core 原样传递快照，插件解释持久来源 envelope，校验来源后才把内部 value 交给具体协议转换。运行实例启动时，`None` 保持为 `None`。

`InferenceResponse.extension` 返回消息扩展，独立的 `session_extension` 表示可选会话更新：`None` 保持现值，`Some` 字符串表示新的厂商 value，包括空字符串；插件添加实际请求来源 envelope 后提交 Agent。`empty_completed()` 的两类扩展均为 `None`。正文与可读思考各保存一份，厂商签名、原生项布局及缓存策略由 [插件边界](../plugin/README.md) 解释。
