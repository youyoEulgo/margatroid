//! pi-ai 1.8.0's independent transcript/messages wire protocol.
use crate::{
    mistral::{checked_headers, decode, endpoint, event_str, invalid, segment, RawSse, Source},
    types::{self, ProviderDecoder, ProviderFragment, ProviderHttpRequest, ProviderRouteInput},
};
use inference_core::{
    DomainRequest, InferenceError, InferenceErrorKind, InferenceMedia, InferenceMessage,
    InferenceStopReason, InferenceToolCall, InferenceUsage,
};
use reqwest::{Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    marker::PhantomData,
};
type Result<T> = std::result::Result<T, InferenceError>;
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PiConfig {
    reasoning: Option<Reasoning>,
    cache_retention: Option<CacheRetention>,
    tool_choice: Option<ToolChoice>,
    #[serde(default)]
    debug: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Reasoning {
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum CacheRetention {
    None,
    Short,
    Long,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum ToolChoice {
    Mode(ToolMode),
    Function {
        #[serde(rename = "type")]
        kind: FunctionKind,
        function: NamedFunction,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ToolMode {
    Auto,
    None,
    Required,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum FunctionKind {
    Function,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NamedFunction {
    name: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Options {
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<Reasoning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_retention: Option<CacheRetention>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<ToolChoice>,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct PiMessagesRequest {
    #[serde(skip)]
    session_identity: String,
    model: String,
    context: TranscriptContext,
    options: Options,
    #[serde(skip)]
    replay_prefix: String,
}
#[derive(Clone, Debug, Serialize)]
struct TranscriptContext {
    messages: Vec<TranscriptMessage>,
}
#[derive(Clone, Debug, Serialize)]
struct TranscriptMessage {
    #[serde(flatten)]
    wire: Message,
    #[serde(skip)]
    extension: Option<Map<String, Value>>,
    #[serde(skip)]
    guard: Value,
    #[serde(skip)]
    prefix: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "role")]
enum Message {
    #[serde(rename = "system", rename_all = "camelCase")]
    System {
        content: String,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tools_added: Vec<ToolDefinition>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tools_removed: Vec<ToolReference>,
        timestamp: u64,
    },
    #[serde(rename = "user")]
    User {
        content: UserContent,
        timestamp: u64,
    },
    #[serde(rename = "assistant")]
    Assistant {
        content: Vec<AssistantPart>,
        #[serde(flatten)]
        metadata: Box<AssistantMetadata>,
    },
    #[serde(rename = "toolResult", rename_all = "camelCase")]
    ToolResult {
        tool_call_id: String,
        tool_name: String,
        content: Vec<UserPart>,
        is_error: bool,
        timestamp: u64,
    },
}
#[derive(Clone, Debug, Serialize)]
struct ToolDefinition {
    name: String,
    description: String,
    parameters: Value,
}
#[derive(Clone, Debug, Serialize)]
struct ToolReference {
    name: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
enum UserContent {
    Text(String),
    Parts(Vec<UserPart>),
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type")]
enum UserPart {
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(rename = "image", rename_all = "camelCase")]
    Image { data: String, mime_type: String },
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type")]
enum AssistantPart {
    #[serde(rename = "text", rename_all = "camelCase")]
    Text {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        text_signature: Option<String>,
    },
    #[serde(rename = "thinking", rename_all = "camelCase")]
    Thinking {
        thinking: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        thinking_signature: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        redacted: Option<bool>,
    },
    #[serde(rename = "toolCall")]
    ToolCall {
        #[serde(flatten)]
        call: PiToolCall,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PiToolCall {
    id: String,
    name: String,
    arguments: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    thought_signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arguments_error: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AssistantMetadata {
    api: String,
    provider: String,
    model: String,
    usage: Usage,
    stop_reason: String,
    timestamp: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_thinking_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostics: Option<Vec<RewriteDiagnostic>>,
}
impl AssistantMetadata {
    fn initial(model: &str, tools: bool) -> Self {
        Self {
            api: "pi-messages".into(),
            provider: "pi".into(),
            model: model.into(),
            usage: Usage::default(),
            stop_reason: if tools { "toolUse" } else { "stop" }.into(),
            timestamp: 0,
            response_id: None,
            response_model: None,
            provider_thinking_level: None,
            diagnostics: None,
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Usage {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    total_tokens: u64,
    cost: Cost,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_write1h: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image_output: Option<u64>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cost {
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
    total: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    total_from_provider: Option<bool>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Rewrite {
    policy_id: String,
    policy_version: u64,
    changed: bool,
    token_count_change: i64,
    message_count_change: i64,
    system_prompt_changed: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct RewriteDiagnostic {
    #[serde(rename = "type")]
    kind: String,
    timestamp: u64,
    details: Rewrite,
}

impl TryFrom<DomainRequest> for PiMessagesRequest {
    type Error = InferenceError;
    fn try_from(mut request: DomainRequest) -> Result<Self> {
        types::normalize(&mut request)?;
        if request.config.top_p.is_some() || !request.config.stop.is_empty() {
            return Err(invalid("pi-messages does not support top_p or stop"));
        }
        let (prefixes, replay_prefix) = types::message_prefixes(&request.messages, &request.tools);
        let mut messages = Vec::new();
        let mut calls = HashMap::new();
        let mut tools = request
            .tools
            .into_iter()
            .map(|t| ToolDefinition {
                name: t.name,
                description: t.description,
                parameters: t.input_schema,
            })
            .collect::<Vec<_>>();
        for (i, message) in request.messages.into_iter().enumerate() {
            let guard = types::message_guard(&message);
            let (wire, extension) = match message {
                InferenceMessage::System { content, extension } => (
                    Message::System {
                        content,
                        tools_added: if i == 0 {
                            std::mem::take(&mut tools)
                        } else {
                            vec![]
                        },
                        tools_removed: vec![],
                        timestamp: 0,
                    },
                    extension,
                ),
                InferenceMessage::User {
                    content,
                    data,
                    extension,
                } => {
                    let content = if data.is_empty() {
                        UserContent::Text(content)
                    } else {
                        UserContent::Parts(user_parts(content, data))
                    };
                    (
                        Message::User {
                            content,
                            timestamp: 0,
                        },
                        extension,
                    )
                }
                InferenceMessage::Assistant {
                    content,
                    reasoning,
                    tool_calls,
                    extension,
                } => {
                    let mut parts = Vec::new();
                    if let Some(thinking) = reasoning.filter(|s| !s.is_empty()) {
                        parts.push(AssistantPart::Thinking {
                            thinking,
                            thinking_signature: None,
                            redacted: None,
                        });
                    }
                    if let Some(text) = content.filter(|s| !s.is_empty()) {
                        parts.push(AssistantPart::Text {
                            text,
                            text_signature: None,
                        });
                    }
                    let metadata =
                        AssistantMetadata::initial(&request.config.model, !tool_calls.is_empty());
                    for c in tool_calls {
                        calls.insert(c.id.clone(), c.name.clone());
                        parts.push(AssistantPart::ToolCall {
                            call: PiToolCall {
                                id: c.id,
                                name: c.name,
                                arguments: c.arguments,
                                thought_signature: None,
                                namespace: None,
                                arguments_error: None,
                            },
                        });
                    }
                    (
                        Message::Assistant {
                            content: parts,
                            metadata: Box::new(metadata),
                        },
                        extension,
                    )
                }
                InferenceMessage::Tool {
                    call_id,
                    content,
                    data,
                    failed,
                    extension,
                } => {
                    let name = calls
                        .get(&call_id)
                        .ok_or_else(|| invalid("pi-messages tool result missing associated call"))?
                        .clone();
                    (
                        Message::ToolResult {
                            tool_call_id: call_id,
                            tool_name: name,
                            content: user_parts(content, data),
                            is_error: failed,
                            timestamp: 0,
                        },
                        extension,
                    )
                }
            };
            messages.push(TranscriptMessage {
                wire,
                extension,
                guard,
                prefix: prefixes[i].clone(),
            });
        }
        if !tools.is_empty() {
            messages.insert(
                0,
                TranscriptMessage {
                    wire: Message::System {
                        content: String::new(),
                        tools_added: tools,
                        tools_removed: vec![],
                        timestamp: 0,
                    },
                    extension: None,
                    guard: Value::Null,
                    prefix: String::new(),
                },
            );
        }
        Ok(Self {
            model: request.config.model,
            context: TranscriptContext { messages },
            options: Options {
                temperature: request.config.temperature,
                max_tokens: request.config.max_output_tokens,
                reasoning: None,
                cache_retention: None,
                session_id: None,
                tool_choice: None,
            },
            replay_prefix,
            session_identity: request.session_identity,
        })
    }
}
fn user_parts(content: String, data: Vec<InferenceMedia>) -> Vec<UserPart> {
    let mut parts = Vec::new();
    if !content.is_empty() || data.is_empty() {
        parts.push(UserPart::Text { text: content });
    }
    for media in data {
        if !media.media_type.starts_with("image/") {
            parts.push(UserPart::Text {
                text: format!(
                    "[Attachment omitted: {} is unsupported on this pi-messages route.]",
                    media.media_type
                ),
            });
            continue;
        }
        parts.push(UserPart::Image {
            data: media.data,
            mime_type: media.media_type,
        });
    }
    parts
}
pub(crate) struct Pi<T> {
    base: Url,
    key: String,
    config: PiConfig,
    marker: PhantomData<T>,
}
impl Pi<PiMessagesRequest> {
    pub(crate) fn new(route: ProviderRouteInput<'_>) -> Result<Self> {
        let mut config: PiConfig = route
            .provider_config
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| invalid("invalid Pi provider_config"))?
            .unwrap_or_default();
        if route.thinking.is_some() {
            return Err(invalid("pi-messages uses reasoning option, not thinking"));
        }
        if let Some(effort) = route.reasoning_effort {
            if config.reasoning.is_some() {
                return Err(invalid("duplicate Pi reasoning configuration"));
            }
            config.reasoning = Some(
                serde_json::from_value(json!(effort))
                    .map_err(|_| invalid("invalid Pi reasoning level"))?,
            );
        }
        checked_headers(route.api_key)?;
        Ok(Self {
            base: route.base_url.clone(),
            key: route.api_key.into(),
            config,
            marker: PhantomData,
        })
    }
    pub(crate) fn process_request(
        &self,
        mut request: PiMessagesRequest,
    ) -> Result<ProviderHttpRequest> {
        let mut source = Source::new(
            "pi",
            "pi_messages",
            &request.model,
            &self.base,
            &request.replay_prefix,
        );
        source.bind(&self.key, &self.config)?;
        for msg in &mut request.context.messages {
            if let Message::Assistant { content, metadata } = &mut msg.wire {
                if let Some(ext) = msg
                    .extension
                    .as_ref()
                    .filter(|e| source.matches(e, &msg.guard, &msg.prefix))
                {
                    let text = content
                        .iter()
                        .filter_map(|p| {
                            if let AssistantPart::Text { text, .. } = p {
                                Some(text.as_str())
                            } else {
                                None
                            }
                        })
                        .collect::<String>();
                    let reasoning = content
                        .iter()
                        .filter_map(|p| {
                            if let AssistantPart::Thinking { thinking, .. } = p {
                                Some(thinking.as_str())
                            } else {
                                None
                            }
                        })
                        .collect::<String>();
                    let calls = content
                        .iter()
                        .filter_map(|p| {
                            if let AssistantPart::ToolCall { call } = p {
                                Some(call.clone())
                            } else {
                                None
                            }
                        })
                        .collect::<Vec<_>>();
                    *content = restore_blocks(
                        ext.get("blocks")
                            .ok_or_else(|| invalid("missing Pi native blocks"))?,
                        &text,
                        &reasoning,
                        &calls,
                    )?;
                    **metadata = serde_json::from_value(
                        ext.get("metadata")
                            .ok_or_else(|| invalid("missing Pi metadata"))?
                            .clone(),
                    )
                    .map_err(|_| invalid("invalid Pi native metadata"))?;
                    if metadata.model != request.model
                        || metadata.provider != "pi"
                        || metadata.api != "pi-messages"
                    {
                        return Err(invalid("Pi native metadata source mismatch"));
                    }
                }
                if !content.iter().any(|p| match p {
                    AssistantPart::Text { text, .. } => !text.is_empty(),
                    AssistantPart::Thinking {
                        thinking,
                        thinking_signature,
                        redacted,
                    } => {
                        !thinking.is_empty()
                            || (*redacted == Some(true)
                                && thinking_signature.as_ref().is_some_and(|s| !s.is_empty()))
                    }
                    AssistantPart::ToolCall { .. } => true,
                }) {
                    return Err(invalid(
                        "Pi empty assistant requires valid source-bound redacted thinking",
                    ));
                }
            }
        }
        request.options.session_id = Some(types::text_hash(&request.session_identity));
        request.options.reasoning = self.config.reasoning.clone();
        request.options.cache_retention = self.config.cache_retention.clone();
        request.options.tool_choice = self.config.tool_choice.clone();
        let mut url = endpoint(&self.base, "messages")?;
        if self.config.debug {
            url.query_pairs_mut().append_pair("debug", "1");
        }
        let body = serde_json::to_vec(&request).map_err(|_| invalid("invalid Pi request"))?;
        Ok(ProviderHttpRequest::new(
            Method::POST,
            url,
            checked_headers(&self.key)?,
            body,
            ProviderDecoder::Pi(PiDecoder::new(source, request.model)),
        ))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum NativeBlock {
    Text {
        segments: Vec<Value>,
        signature: Option<String>,
    },
    Thinking {
        segments: Vec<Value>,
        signature: Option<String>,
        redacted: Option<bool>,
    },
    Tool {
        index: usize,
        signature: Option<String>,
        namespace: Option<String>,
    },
}
fn restore_blocks(
    v: &Value,
    text: &str,
    thinking: &str,
    calls: &[PiToolCall],
) -> Result<Vec<AssistantPart>> {
    let blocks: Vec<NativeBlock> =
        serde_json::from_value(v.clone()).map_err(|_| invalid("invalid Pi native blocks"))?;
    let mut out = Vec::new();
    let mut c_ranges = Vec::new();
    let mut r_ranges = Vec::new();
    let mut tools = HashSet::new();
    for b in blocks {
        match b {
            NativeBlock::Text {
                segments,
                signature,
            } => {
                let t = restore_segments(&segments, text, &mut c_ranges)?;
                out.push(AssistantPart::Text {
                    text: t,
                    text_signature: signature,
                });
            }
            NativeBlock::Thinking {
                segments,
                signature,
                redacted,
            } => {
                let t = restore_segments(&segments, thinking, &mut r_ranges)?;
                out.push(AssistantPart::Thinking {
                    thinking: t,
                    thinking_signature: signature,
                    redacted,
                });
            }
            NativeBlock::Tool {
                index,
                signature,
                namespace,
            } => {
                if !tools.insert(index) {
                    return Err(invalid("duplicate Pi native tool index"));
                }
                let mut call = calls
                    .get(index)
                    .ok_or_else(|| invalid("invalid Pi native tool index"))?
                    .clone();
                call.thought_signature = signature;
                call.namespace = namespace;
                out.push(AssistantPart::ToolCall { call });
            }
        }
    }
    validate_ranges(c_ranges, text.len())?;
    validate_ranges(r_ranges, thinking.len())?;
    if tools.len() != calls.len() {
        return Err(invalid("Pi native tool coverage mismatch"));
    }
    Ok(out)
}
fn restore_segments(v: &[Value], text: &str, ranges: &mut Vec<(usize, usize)>) -> Result<String> {
    let mut s = String::new();
    for v in v {
        let t = segment(v, text)?;
        let a = v["offset"].as_u64().unwrap() as usize;
        ranges.push((a, a + t.len()));
        s.push_str(t);
    }
    Ok(s)
}
fn validate_ranges(mut ranges: Vec<(usize, usize)>, len: usize) -> Result<()> {
    ranges.sort_unstable();
    let mut end = 0;
    for (a, b) in ranges {
        if a != end {
            return Err(invalid("Pi native segment coverage mismatch"));
        }
        end = b;
    }
    if end != len {
        return Err(invalid("Pi native segment coverage mismatch"));
    }
    Ok(())
}
enum BlockKind {
    Unsupported,
    Text,
    Thinking,
    Tool,
}
struct Block {
    kind: BlockKind,
    closed: bool,
    text: String,
    segments: Vec<Value>,
    signature: Option<String>,
    redacted: Option<bool>,
    call: Option<PiToolCall>,
    tool_index: Option<usize>,
}
pub(crate) struct PiDecoder {
    pub(crate) diagnostics: crate::types::SharedDecoderDiagnostics,
    sse: RawSse,
    source: Source,
    model: String,
    started: bool,
    terminal: bool,
    blocks: Vec<Block>,
    content: String,
    reasoning: String,
    calls: Vec<InferenceToolCall>,
}
impl PiDecoder {
    fn new(source: Source, model: String) -> Self {
        Self {
            diagnostics: Default::default(),
            sse: RawSse::default(),
            source,
            model,
            started: false,
            terminal: false,
            blocks: vec![],
            content: String::new(),
            reasoning: String::new(),
            calls: vec![],
        }
    }
    fn report(&self, subject: &str) {
        types::report_provider_diagnostic(
            &self.diagnostics,
            format!("pi:{subject}"),
            format!("unconverted Pi behavior: {subject}; continuing supported output"),
        );
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) -> Result<Vec<ProviderFragment>> {
        let events = self.sse.push(bytes, false)?;
        self.events(events)
    }
    pub(crate) fn finish(mut self) -> Result<Vec<ProviderFragment>> {
        let events = self.sse.push(&[], true)?;
        let out = self.events(events)?;
        if !self.terminal {
            return Err(types::incomplete("Pi stream missing terminal event"));
        }
        Ok(out)
    }
    fn events(&mut self, events: Vec<Value>) -> Result<Vec<ProviderFragment>> {
        let mut out = Vec::new();
        for e in events {
            let kind = event_str(&e, "type")?;
            if !matches!(
                kind,
                "start"
                    | "done"
                    | "error"
                    | "text_start"
                    | "thinking_start"
                    | "toolcall_start"
                    | "text_delta"
                    | "thinking_delta"
                    | "toolcall_delta"
                    | "text_end"
                    | "thinking_end"
                    | "toolcall_end"
            ) {
                self.report(&format!("event={}", types::protocol_diagnostic_name(kind)));
                if !self.terminal {
                    if let Some(index) = e["contentIndex"]
                        .as_u64()
                        .filter(|index| *index < 256)
                        .map(|index| index as usize)
                    {
                        if kind.ends_with("_start") && index == self.blocks.len() {
                            self.blocks.push(Block {
                                kind: BlockKind::Unsupported,
                                closed: false,
                                text: String::new(),
                                segments: vec![],
                                signature: None,
                                redacted: None,
                                call: None,
                                tool_index: None,
                            });
                        } else if kind.ends_with("_end") {
                            if let Some(block) = self
                                .blocks
                                .get_mut(index)
                                .filter(|block| matches!(block.kind, BlockKind::Unsupported))
                            {
                                block.closed = true;
                            }
                        }
                    }
                }
                continue;
            }
            if self.terminal {
                return Err(decode("Pi event after terminal event"));
            }
            if kind == "start" {
                if self.started || !self.blocks.is_empty() {
                    return Err(decode("duplicate Pi start"));
                }
                self.started = true;
                continue;
            }
            if kind == "done" || kind == "error" {
                let usage: Usage = serde_json::from_value(e["usage"].clone())
                    .map_err(|_| decode("invalid Pi usage"))?;
                let input = usage
                    .input
                    .checked_add(usage.cache_read)
                    .and_then(|n| n.checked_add(usage.cache_write))
                    .ok_or_else(|| decode("Pi usage overflow"))?;
                out.push(ProviderFragment::Usage(InferenceUsage {
                    input_tokens: input,
                    output_tokens: usage.output,
                    cache_hit_tokens: Some(usage.cache_read),
                }));
                if kind == "error" {
                    self.terminal = true;
                    return Err(InferenceError::new(
                        match event_str(&e, "reason")? {
                            "aborted" => InferenceErrorKind::Cancelled,
                            "error" => InferenceErrorKind::ResponseInvalid,
                            _ => return Err(decode("invalid Pi error reason")),
                        },
                        e.get("errorMessage")
                            .and_then(Value::as_str)
                            .unwrap_or("Pi stream failed"),
                    ));
                }
                if self
                    .blocks
                    .iter()
                    .any(|b| !matches!(b.kind, BlockKind::Unsupported) && !b.closed)
                {
                    return Err(decode("Pi done with unclosed blocks"));
                }
                self.calls = self
                    .blocks
                    .iter()
                    .filter_map(|b| b.call.as_ref())
                    .map(|c| InferenceToolCall {
                        id: c.id.clone(),
                        name: c.name.clone(),
                        arguments: c.arguments.clone(),
                    })
                    .collect();
                let reason = match event_str(&e, "reason")? {
                    "stop" => InferenceStopReason::Completed,
                    "length" => InferenceStopReason::Length,
                    "toolUse" => InferenceStopReason::ToolCalls,
                    _ => return Err(decode("invalid Pi done reason")),
                };
                if reason == InferenceStopReason::ToolCalls && self.calls.is_empty() {
                    return Err(decode("Pi toolUse without tool call"));
                }
                let mut metadata = AssistantMetadata::initial(&self.model, !self.calls.is_empty());
                metadata.usage = usage;
                metadata.stop_reason = event_str(&e, "reason")?.into();
                metadata.response_id = optional_string(&e, "responseId")?;
                metadata.response_model = optional_string(&e, "responseModel")?;
                metadata.provider_thinking_level = optional_string(&e, "providerThinkingLevel")?;
                if let Some(r) = e.get("rewrite") {
                    let mut supported = r.clone();
                    let fields = supported
                        .as_object_mut()
                        .ok_or_else(|| decode("invalid Pi rewrite"))?;
                    if fields.keys().any(|key| {
                        !matches!(
                            key.as_str(),
                            "policyId"
                                | "policyVersion"
                                | "changed"
                                | "tokenCountChange"
                                | "messageCountChange"
                                | "systemPromptChanged"
                        )
                    }) {
                        self.report("additional rewrite metadata fields");
                        fields.retain(|key, _| {
                            matches!(
                                key.as_str(),
                                "policyId"
                                    | "policyVersion"
                                    | "changed"
                                    | "tokenCountChange"
                                    | "messageCountChange"
                                    | "systemPromptChanged"
                            )
                        });
                    }
                    let rewrite: Rewrite = serde_json::from_value(supported)
                        .map_err(|_| decode("invalid Pi rewrite"))?;
                    metadata.diagnostics = Some(vec![RewriteDiagnostic {
                        kind: "pi_messages_rewrite".into(),
                        timestamp: 0,
                        details: rewrite,
                    }]);
                }
                let native = self
                    .blocks
                    .iter()
                    .filter(|block| !matches!(block.kind, BlockKind::Unsupported))
                    .map(|b| match b.kind {
                        BlockKind::Unsupported => unreachable!(),
                        BlockKind::Text => NativeBlock::Text {
                            segments: b.segments.clone(),
                            signature: b.signature.clone(),
                        },
                        BlockKind::Thinking => NativeBlock::Thinking {
                            segments: b.segments.clone(),
                            signature: b.signature.clone(),
                            redacted: b.redacted,
                        },
                        BlockKind::Tool => {
                            let c = b.call.as_ref().unwrap();
                            NativeBlock::Tool {
                                index: b.tool_index.unwrap(),
                                signature: c.thought_signature.clone(),
                                namespace: c.namespace.clone(),
                            }
                        }
                    })
                    .collect::<Vec<_>>();
                let mut ext =
                    self.source
                        .envelope(&self.content, &self.reasoning, self.calls.clone());
                ext.insert("blocks".into(), serde_json::to_value(native).unwrap());
                ext.insert("metadata".into(), serde_json::to_value(metadata).unwrap());
                out.push(ProviderFragment::Extension(ext));
                out.push(ProviderFragment::Finished(reason));
                self.terminal = true;
                continue;
            }
            let index = e["contentIndex"]
                .as_u64()
                .filter(|i| *i < 256)
                .ok_or_else(|| decode("invalid Pi contentIndex"))? as usize;
            if kind.ends_with("_start") {
                if index != self.blocks.len() {
                    return Err(decode("Pi block start index must be next index"));
                }
                let (block_kind, call, tool_index) = match kind {
                    "text_start" => (BlockKind::Text, None, None),
                    "thinking_start" => (BlockKind::Thinking, None, None),
                    "toolcall_start" => {
                        let id = event_str(&e, "id")?;
                        let name = event_str(&e, "toolName")?;
                        if id.is_empty()
                            || name.is_empty()
                            || self
                                .blocks
                                .iter()
                                .filter_map(|b| b.call.as_ref())
                                .any(|c| c.id == id)
                        {
                            return Err(decode("invalid or duplicate Pi tool call"));
                        }
                        let ti = self
                            .blocks
                            .iter()
                            .filter(|b| matches!(b.kind, BlockKind::Tool))
                            .count();
                        out.push(ProviderFragment::ToolCallDelta {
                            index: ti,
                            id: Some(id.into()),
                            name: Some(name.into()),
                            arguments: String::new(),
                        });
                        (
                            BlockKind::Tool,
                            Some(PiToolCall {
                                id: id.into(),
                                name: name.into(),
                                arguments: json!({}),
                                thought_signature: None,
                                namespace: None,
                                arguments_error: None,
                            }),
                            Some(ti),
                        )
                    }
                    _ => return Err(decode("unknown Pi block start")),
                };
                self.blocks.push(Block {
                    kind: block_kind,
                    closed: false,
                    text: String::new(),
                    segments: vec![],
                    signature: None,
                    redacted: None,
                    call,
                    tool_index,
                });
                continue;
            }
            if self
                .blocks
                .get(index)
                .is_some_and(|block| matches!(block.kind, BlockKind::Unsupported))
            {
                self.report(&format!(
                    "event={} for unsupported block",
                    types::protocol_diagnostic_name(kind)
                ));
                continue;
            }
            let block = self
                .blocks
                .get_mut(index)
                .ok_or_else(|| decode("Pi event for nonexistent block"))?;
            if block.closed {
                return Err(decode("Pi event for closed block"));
            }
            match (&block.kind, kind) {
                (BlockKind::Text, "text_delta") | (BlockKind::Thinking, "thinking_delta") => {
                    let text = event_str(&e, "delta")?;
                    let thinking = matches!(block.kind, BlockKind::Thinking);
                    append_text(
                        block,
                        text,
                        thinking,
                        &mut self.content,
                        &mut self.reasoning,
                        &mut out,
                    );
                }
                (BlockKind::Text, "text_end") | (BlockKind::Thinking, "thinking_end") => {
                    let complete = event_str(&e, "content")?;
                    let suffix = complete
                        .strip_prefix(&block.text)
                        .ok_or_else(|| decode("Pi end content disagrees with streamed content"))?
                        .to_owned();
                    let thinking = matches!(block.kind, BlockKind::Thinking);
                    if !suffix.is_empty() {
                        append_text(
                            block,
                            &suffix,
                            thinking,
                            &mut self.content,
                            &mut self.reasoning,
                            &mut out,
                        );
                    }
                    block.signature = optional_string(&e, "contentSignature")?;
                    block.redacted = e
                        .get("redacted")
                        .map(|v| {
                            v.as_bool()
                                .ok_or_else(|| decode("invalid Pi redacted flag"))
                        })
                        .transpose()?;
                    block.closed = true;
                }
                (BlockKind::Tool, "toolcall_delta") => {
                    let text = event_str(&e, "delta")?;
                    block.text.push_str(text);
                    out.push(ProviderFragment::ToolCallDelta {
                        index: block.tool_index.unwrap(),
                        id: None,
                        name: None,
                        arguments: text.into(),
                    });
                }
                (BlockKind::Tool, "toolcall_end") => {
                    let mut wire = e["toolCall"].clone();
                    if wire["type"] != "toolCall" {
                        return Err(decode("invalid Pi completed tool type"));
                    }
                    wire.as_object_mut()
                        .ok_or_else(|| decode("invalid Pi completed tool"))?
                        .remove("type");
                    let fields = wire.as_object_mut().unwrap();
                    if fields.keys().any(|key| {
                        !matches!(
                            key.as_str(),
                            "id" | "name"
                                | "arguments"
                                | "thoughtSignature"
                                | "namespace"
                                | "argumentsError"
                        )
                    }) {
                        types::report_provider_diagnostic(
                            &self.diagnostics,
                            "pi.tool.fields".into(),
                            "unconverted Pi tool metadata fields; continuing supported output"
                                .into(),
                        );
                        fields.retain(|key, _| {
                            matches!(
                                key.as_str(),
                                "id" | "name"
                                    | "arguments"
                                    | "thoughtSignature"
                                    | "namespace"
                                    | "argumentsError"
                            )
                        });
                    }
                    let call: PiToolCall = serde_json::from_value(wire)
                        .map_err(|_| decode("invalid Pi completed tool"))?;
                    let initial = block.call.as_ref().unwrap();
                    if call.id != initial.id
                        || call.name != initial.name
                        || !call.arguments.is_object()
                        || call.arguments_error.is_some()
                    {
                        return Err(decode("Pi completed tool disagrees with start"));
                    }
                    if block.text.is_empty() {
                        let args = call.arguments.to_string();
                        out.push(ProviderFragment::ToolCallDelta {
                            index: block.tool_index.unwrap(),
                            id: None,
                            name: None,
                            arguments: args,
                        });
                    } else {
                        let args: Value = serde_json::from_str(&block.text)
                            .map_err(|_| decode("Pi incomplete streamed tool arguments"))?;
                        if args != call.arguments {
                            return Err(decode("Pi completed tool arguments disagree with stream"));
                        }
                    }
                    self.calls.push(InferenceToolCall {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        arguments: call.arguments.clone(),
                    });
                    block.call = Some(call);
                    block.closed = true;
                }
                _ => return Err(decode("Pi event block type mismatch")),
            }
        }
        Ok(out)
    }
}
fn append_text(
    block: &mut Block,
    text: &str,
    thinking: bool,
    content: &mut String,
    reasoning: &mut String,
    out: &mut Vec<ProviderFragment>,
) {
    let target = if thinking { reasoning } else { content };
    if let Some(last) = block.segments.last_mut().filter(|last| {
        last["offset"]
            .as_u64()
            .unwrap()
            .checked_add(last["length"].as_u64().unwrap())
            == Some(target.len() as u64)
    }) {
        last["length"] = Value::from(last["length"].as_u64().unwrap() + text.len() as u64);
    } else {
        block
            .segments
            .push(json!({"offset":target.len(),"length":text.len()}));
    }
    target.push_str(text);
    block.text.push_str(text);
    out.push(if thinking {
        ProviderFragment::Reasoning(text.into())
    } else {
        ProviderFragment::Content(text.into())
    });
}
fn optional_string(v: &Value, key: &str) -> Result<Option<String>> {
    v.get(key)
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| decode("invalid optional event string"))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inference_core::InferenceParameters;
    fn domain(messages: Vec<InferenceMessage>) -> DomainRequest {
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages,
            tools: vec![],
            config: InferenceParameters {
                model: "pi-model".into(),
                temperature: Some(0.5),
                max_output_tokens: Some(100),
                top_p: None,
                stop: vec![],
            },
            session_extension: Some("stable-session".into()),
        }
    }
    fn user() -> InferenceMessage {
        InferenceMessage::User {
            extension: None,
            content: "hello".into(),
            data: vec![],
        }
    }
    fn adapter(cfg: Option<&Value>) -> Pi<PiMessagesRequest> {
        Pi::new(ProviderRouteInput {
            base_url: &Url::parse("https://example.test/gateway/").unwrap(),
            api_key: "test-key",
            provider_config: cfg,
            thinking: None,
            reasoning_effort: None,
        })
        .unwrap()
    }
    fn source(d: &DomainRequest) -> Source {
        let mut source = Source::new(
            "pi",
            "pi_messages",
            &d.config.model,
            &adapter(None).base,
            &types::message_prefixes(&d.messages, &d.tools).1,
        );
        let a = adapter(None);
        source.bind(&a.key, &a.config).unwrap();
        source
    }
    fn event(v: Value) -> Vec<u8> {
        format!("data: {v}\r\n\r\n").into_bytes()
    }
    fn usage() -> Value {
        json!({"input":2,"output":3,"cacheRead":5,"cacheWrite":7,"totalTokens":17,"reasoning":1,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}})
    }
    fn done() -> Value {
        json!({"type":"done","reason":"stop","usage":usage(),"responseId":"r1","responseModel":"backend-model","providerThinkingLevel":"high"})
    }
    #[test]
    fn unknown_indexed_blocks_and_events_report_without_corrupting_known_indices() {
        let d = domain(vec![user()]);
        let mut decoder = PiDecoder::new(source(&d), d.config.model);
        let diagnostics = decoder.diagnostics.clone();
        let mut fragments = Vec::new();
        for value in [
            json!({"type":"future_event","data":"private-payload"}),
            json!({"type":"start"}),
            json!({"type":"audio_start","contentIndex":0}),
            json!({"type":"audio_delta","contentIndex":0,"data":"private-audio"}),
            json!({"type":"text_start","contentIndex":1}),
            json!({"type":"text_delta","contentIndex":1,"delta":"OK"}),
            json!({"type":"text_end","contentIndex":1,"content":"OK"}),
            done(),
            json!({"type":"future_trailer"}),
        ] {
            fragments.extend(decoder.push(&event(value)).unwrap());
        }
        fragments.extend(decoder.finish().unwrap());
        assert!(fragments
            .iter()
            .any(|fragment| matches!(fragment, ProviderFragment::Content(text) if text == "OK")));
        assert!(matches!(
            fragments.last(),
            Some(ProviderFragment::Finished(InferenceStopReason::Completed))
        ));
        let reports = diagnostics.lock().unwrap().drain(true);
        assert_eq!(reports.len(), 4);
        assert!(!reports.join(" ").contains("private-"));
        for fragment in fragments {
            if let ProviderFragment::Extension(extension) = fragment {
                assert!(!serde_json::to_string(&extension)
                    .unwrap()
                    .contains("private-"));
            }
        }
    }

    #[test]
    fn unsupported_media_becomes_text_in_place_for_users_and_tools() {
        let data = vec![
            InferenceMedia {
                media_type: "audio/wav".into(),
                data: "UklGRiQAAABXQVZFZm10IA==".into(),
            },
            InferenceMedia {
                media_type: "image/png".into(),
                data: "iVBORw0KGgo=".into(),
            },
            InferenceMedia {
                media_type: "video/webm".into(),
                data: "GkXfo4dCgoR3ZWJt".into(),
            },
            InferenceMedia {
                media_type: "application/pdf".into(),
                data: "JVBERi0xLjcKJSVFT0YK".into(),
            },
        ];
        let messages = vec![
            InferenceMessage::User {
                extension: None,
                content: String::new(),
                data: data.clone(),
            },
            InferenceMessage::Assistant {
                extension: None,
                content: None,
                reasoning: None,
                tool_calls: vec![inference_core::InferenceToolCall {
                    id: "call".into(),
                    name: "lookup".into(),
                    arguments: json!({}),
                }],
            },
            InferenceMessage::Tool {
                extension: None,
                call_id: "call".into(),
                content: String::new(),
                data,
                failed: false,
            },
        ];
        let request = PiMessagesRequest::try_from(domain(messages)).unwrap();
        let http = adapter(None).process_request(request).unwrap();
        let wire: Value = serde_json::from_slice(&http.body).unwrap();
        let messages = &wire["context"]["messages"];
        let parts = &messages[0]["content"];
        assert_eq!(parts, &messages[2]["content"]);
        assert_eq!(
            parts[1],
            json!({"type":"image","mimeType":"image/png","data":"iVBORw0KGgo="})
        );
        assert_eq!(parts.as_array().unwrap().len(), 4);
        for (index, mime) in [(0, "audio/wav"), (2, "video/webm"), (3, "application/pdf")] {
            assert_eq!(
                parts[index],
                json!({"type":"text","text":format!("[Attachment omitted: {mime} is unsupported on this pi-messages route.]")})
            );
        }
    }

    #[test]
    fn actual_request_transcript_media_association_and_stable_cache() {
        let mut d = domain(vec![
            user(),
            InferenceMessage::Assistant {
                extension: None,
                reasoning: Some("thought".into()),
                content: Some("answer".into()),
                tool_calls: vec![InferenceToolCall {
                    id: "call".into(),
                    name: "f".into(),
                    arguments: json!({"x":1}),
                }],
            },
            InferenceMessage::Tool {
                extension: None,
                call_id: "call".into(),
                content: "result".into(),
                data: vec![InferenceMedia {
                    media_type: "image/png".into(),
                    data: "iVBORw0KGgo=".into(),
                }],
                failed: true,
            },
        ]);
        d.tools.push(inference_core::InferenceToolDefinition {
            name: "f".into(),
            description: "Function".into(),
            input_schema: json!({"type":"object"}),
        });
        let cfg =
            json!({"reasoning":"high","cache_retention":"long","debug":true,"tool_choice":"auto"});
        let a = adapter(Some(&cfg));
        let first = a
            .process_request(PiMessagesRequest::try_from(d.clone()).unwrap())
            .unwrap();
        let second = a
            .process_request(PiMessagesRequest::try_from(d).unwrap())
            .unwrap();
        assert_eq!(first.body, second.body);
        assert_eq!(
            first.url.as_str(),
            "https://example.test/gateway/messages?debug=1"
        );
        assert_eq!(
            first.headers[reqwest::header::AUTHORIZATION],
            "Bearer test-key"
        );
        let v: Value = serde_json::from_slice(&first.body).unwrap();
        assert_eq!(v["context"]["messages"][0]["role"], "system");
        assert_eq!(v["context"]["messages"][0]["toolsAdded"][0]["name"], "f");
        let assistant = &v["context"]["messages"][2];
        assert_eq!(assistant["role"], "assistant");
        assert_eq!(assistant["api"], "pi-messages");
        assert_eq!(assistant["timestamp"], 0);
        assert_eq!(assistant["usage"]["totalTokens"], 0);
        assert_eq!(assistant["content"][0]["thinking"], "thought");
        assert_eq!(assistant["content"][2]["id"], "call");
        let tool = &v["context"]["messages"][3];
        assert_eq!(tool["role"], "toolResult");
        assert_eq!(tool["toolName"], "f");
        assert_eq!(tool["toolCallId"], "call");
        assert_eq!(tool["isError"], true);
        assert_eq!(tool["content"][1]["mimeType"], "image/png");
        assert_eq!(
            v["options"]["sessionId"],
            types::text_hash("stable-test-session")
        );
        assert_eq!(v["options"]["maxTokens"], 100);
        assert_eq!(v["options"]["cacheRetention"], "long");
    }
    #[test]
    fn fragmented_end_suffix_signatures_native_replay_and_source_guards() {
        let d = domain(vec![user()]);
        let mut dec = PiDecoder::new(source(&d), d.config.model.clone());
        let events = vec![
            json!({"type":"start"}),
            json!({"type":"text_start","contentIndex":0}),
            json!({"type":"text_delta","contentIndex":0,"delta":"你"}),
            json!({"type":"text_end","contentIndex":0,"content":"你好","contentSignature":"text-signature"}),
            json!({"type":"thinking_start","contentIndex":1}),
            json!({"type":"thinking_delta","contentIndex":1,"delta":"reason"}),
            json!({"type":"thinking_end","contentIndex":1,"content":"reason","contentSignature":"opaque-signature","redacted":true}),
            done(),
        ];
        let mut fragments = Vec::new();
        for v in events {
            for b in event(v) {
                fragments.extend(dec.push(&[b]).unwrap());
            }
        }
        fragments.extend(dec.finish().unwrap());
        assert!(fragments.iter().any(|f|matches!(f,ProviderFragment::Usage(u) if u.input_tokens==14&&u.output_tokens==3&&u.cache_hit_tokens==Some(5))));
        let text = fragments
            .iter()
            .filter_map(|f| {
                if let ProviderFragment::Content(t) = f {
                    Some(t.as_str())
                } else {
                    None
                }
            })
            .collect::<String>();
        assert_eq!(text, "你好");
        let ext = fragments
            .into_iter()
            .find_map(|f| {
                if let ProviderFragment::Extension(e) = f {
                    Some(e)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(!serde_json::to_string(&ext).unwrap().contains("\"reason\""));
        let mut replay = d;
        replay.messages.push(InferenceMessage::Assistant {
            extension: Some(ext),
            content: Some("你好".into()),
            reasoning: Some("reason".into()),
            tool_calls: vec![],
        });
        let body = adapter(None)
            .process_request(PiMessagesRequest::try_from(replay.clone()).unwrap())
            .unwrap()
            .body;
        let v: Value = serde_json::from_slice(&body).unwrap();
        let assistant = &v["context"]["messages"][1];
        assert_eq!(assistant["content"][0]["textSignature"], "text-signature");
        assert_eq!(
            assistant["content"][1]["thinkingSignature"],
            "opaque-signature"
        );
        assert_eq!(assistant["content"][1]["redacted"], true);
        assert_eq!(assistant["responseId"], "r1");
        assert_eq!(assistant["responseModel"], "backend-model");
        assert_eq!(assistant["usage"]["cacheWrite"], 7);
        if let InferenceMessage::Assistant { content, .. } = &mut replay.messages[1] {
            *content = Some("changed".into());
        }
        let body = adapter(None)
            .process_request(PiMessagesRequest::try_from(replay).unwrap())
            .unwrap()
            .body;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert!(v["context"]["messages"][1]["content"][0]
            .get("thinkingSignature")
            .is_none());
        assert!(v["context"]["messages"][1].get("responseId").is_none());
    }
    #[test]
    fn tools_accept_end_only_json_and_validate_incremental_json() {
        for incremental in [false, true] {
            let d = domain(vec![user()]);
            let mut dec = PiDecoder::new(source(&d), d.config.model);
            dec.push(&event(
                json!({"type":"toolcall_start","contentIndex":0,"id":"c1","toolName":"f"}),
            ))
            .unwrap();
            if incremental {
                dec.push(&event(
                    json!({"type":"toolcall_delta","contentIndex":0,"delta":"{\"x\":1}"}),
                ))
                .unwrap();
            }
            let fragments=dec.push(&event(json!({"type":"toolcall_end","contentIndex":0,"toolCall":{"type":"toolCall","id":"c1","name":"f","arguments":{"x":1},"thoughtSignature":"sig"}}))).unwrap();
            if !incremental {
                assert!(fragments.iter().any(|f|matches!(f,ProviderFragment::ToolCallDelta{arguments,..} if arguments=="{\"x\":1}")));
            }
            let mut terminal = done();
            terminal["reason"] = json!("toolUse");
            dec.push(&event(terminal)).unwrap();
            dec.finish().unwrap();
        }
        let d = domain(vec![user()]);
        let mut dec = PiDecoder::new(source(&d), d.config.model);
        dec.push(&event(
            json!({"type":"toolcall_start","contentIndex":0,"id":"c1","toolName":"f"}),
        ))
        .unwrap();
        dec.push(&event(
            json!({"type":"toolcall_delta","contentIndex":0,"delta":"{}"}),
        ))
        .unwrap();
        assert!(dec.push(&event(json!({"type":"toolcall_end","contentIndex":0,"toolCall":{"type":"toolCall","id":"c1","name":"f","arguments":{"different":1}}}))).is_err());
    }
    #[test]
    fn reject_missing_terminal_closed_mismatched_blocks_and_conflicting_end() {
        let d = domain(vec![user()]);
        let mut dec = PiDecoder::new(source(&d), d.config.model.clone());
        dec.push(b"data: [DONE]\n\n").unwrap();
        assert!(dec.finish().is_err());
        for invalid_event in [
            json!({"type":"text_start","contentIndex":1}),
            json!({"type":"text_start","contentIndex":-1}),
            json!({"type":"text_start","contentIndex":256}),
        ] {
            let mut dec = PiDecoder::new(source(&d), d.config.model.clone());
            assert!(dec.push(&event(invalid_event)).is_err());
        }
        let mut dec = PiDecoder::new(source(&d), d.config.model.clone());
        dec.push(&event(json!({"type":"text_start","contentIndex":0})))
            .unwrap();
        assert!(dec
            .push(&event(
                json!({"type":"thinking_delta","contentIndex":0,"delta":"x"})
            ))
            .is_err());
        let mut dec = PiDecoder::new(source(&d), d.config.model.clone());
        dec.push(&event(json!({"type":"text_start","contentIndex":0})))
            .unwrap();
        dec.push(&event(
            json!({"type":"text_delta","contentIndex":0,"delta":"abc"}),
        ))
        .unwrap();
        assert!(dec
            .push(&event(
                json!({"type":"text_end","contentIndex":0,"content":"xyz"})
            ))
            .is_err());
        let mut dec = PiDecoder::new(source(&d), d.config.model.clone());
        dec.push(&event(json!({"type":"text_start","contentIndex":0})))
            .unwrap();
        dec.push(&event(
            json!({"type":"text_end","contentIndex":0,"content":"abc"}),
        ))
        .unwrap();
        assert!(dec
            .push(&event(
                json!({"type":"text_delta","contentIndex":0,"delta":"x"})
            ))
            .is_err());
        let mut dec = PiDecoder::new(source(&d), d.config.model);
        let e=dec.push(&event(json!({"type":"error","reason":"aborted","usage":usage(),"errorMessage":"cancelled"}))).err().unwrap();
        assert_eq!(e.kind, InferenceErrorKind::Cancelled);
    }
    #[test]
    fn unsupported_options_and_unknown_config_are_rejected() {
        let mut d = domain(vec![user()]);
        d.config.top_p = Some(0.5);
        assert!(PiMessagesRequest::try_from(d).is_err());
        let cfg = json!({"body_patch":{"anything":true}});
        assert!(Pi::new(ProviderRouteInput {
            base_url: &Url::parse("https://example.test").unwrap(),
            api_key: "k",
            provider_config: Some(&cfg),
            thinking: None,
            reasoning_effort: None
        })
        .map(|_: Pi<PiMessagesRequest>| ())
        .is_err());
    }
    #[test]
    fn pure_redacted_history_replays_only_with_valid_native_source() {
        let foreign = domain(vec![
            user(),
            InferenceMessage::Assistant {
                extension: Some(json!({"foreign":"opaque"}).as_object().unwrap().clone()),
                content: None,
                reasoning: None,
                tool_calls: vec![],
            },
        ]);
        assert!(adapter(None)
            .process_request(PiMessagesRequest::try_from(foreign).unwrap())
            .is_err());
        let d = domain(vec![user()]);
        let mut dec = PiDecoder::new(source(&d), d.config.model.clone());
        dec.push(&event(json!({"type":"thinking_start","contentIndex":0})))
            .unwrap();
        dec.push(&event(json!({"type":"thinking_end","contentIndex":0,"content":"","contentSignature":"encrypted-signature","redacted":true}))).unwrap();
        let fragments = dec.push(&event(done())).unwrap();
        dec.finish().unwrap();
        let ext = fragments
            .into_iter()
            .find_map(|f| {
                if let ProviderFragment::Extension(e) = f {
                    Some(e)
                } else {
                    None
                }
            })
            .unwrap();
        let mut replay = d;
        replay.messages.push(InferenceMessage::Assistant {
            extension: Some(ext),
            content: None,
            reasoning: None,
            tool_calls: vec![],
        });
        let body = adapter(None)
            .process_request(PiMessagesRequest::try_from(replay.clone()).unwrap())
            .unwrap()
            .body;
        let v: Value = serde_json::from_slice(&body).unwrap();
        let block = &v["context"]["messages"][1]["content"][0];
        assert_eq!(block["thinking"], "");
        assert_eq!(block["thinkingSignature"], "encrypted-signature");
        assert_eq!(block["redacted"], true);
        let mut changed = adapter(None);
        changed.key = "different-key".into();
        assert!(changed
            .process_request(PiMessagesRequest::try_from(replay.clone()).unwrap())
            .is_err());
        let mut changed = adapter(None);
        changed.base = Url::parse("https://other.test").unwrap();
        assert!(changed
            .process_request(PiMessagesRequest::try_from(replay.clone()).unwrap())
            .is_err());
        assert!(adapter(Some(&json!({"reasoning":"high"})))
            .process_request(PiMessagesRequest::try_from(replay.clone()).unwrap())
            .is_err());
        let mut changed = replay.clone();
        changed.config.model = "other-model".into();
        assert!(adapter(None)
            .process_request(PiMessagesRequest::try_from(changed).unwrap())
            .is_err());
        let mut changed = replay.clone();
        if let InferenceMessage::User { content, .. } = &mut changed.messages[0] {
            *content = "changed prefix".into();
        }
        assert!(adapter(None)
            .process_request(PiMessagesRequest::try_from(changed).unwrap())
            .is_err());
        let mut changed = replay.clone();
        changed.tools.push(inference_core::InferenceToolDefinition {
            name: "f".into(),
            description: "Function".into(),
            input_schema: json!({"type":"object"}),
        });
        assert!(adapter(None)
            .process_request(PiMessagesRequest::try_from(changed).unwrap())
            .is_err());
        let mut changed = replay;
        if let InferenceMessage::Assistant {
            extension: Some(e), ..
        } = &mut changed.messages[1]
        {
            e["blocks"][0]["signature"] = Value::Null;
        }
        assert!(adapter(None)
            .process_request(PiMessagesRequest::try_from(changed).unwrap())
            .is_err());
    }
}
