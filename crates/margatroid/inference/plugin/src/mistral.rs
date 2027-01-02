//! Native Mistral chat protocol (pi-ai 1.8.0 mistral-conversations).
use crate::types::{
    self, ChatCompletionsRequest, ChatMessage, ProviderDecoder, ProviderFragment,
    ProviderHttpRequest, ProviderRouteInput,
};
use inference_core::{
    InferenceError, InferenceMessage, InferenceStopReason, InferenceToolCall, InferenceUsage,
};
use reqwest::{
    header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE},
    Method, Url,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, HashMap},
    marker::PhantomData,
};
type Result<T> = std::result::Result<T, InferenceError>;
pub(crate) fn invalid(s: &'static str) -> InferenceError {
    types::invalid(s)
}
pub(crate) fn decode(s: &'static str) -> InferenceError {
    types::decode(s)
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct MistralConfig {
    prompt_mode: Option<PromptMode>,
    reasoning_effort: Option<Effort>,
    cache_retention: Option<CacheRetention>,
    tool_choice: Option<ToolChoice>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum PromptMode {
    Reasoning,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Effort {
    None,
    Low,
    Medium,
    High,
    Max,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum CacheRetention {
    None,
    Short,
    Long,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
enum ToolChoice {
    Mode(ToolMode),
    Function {
        #[serde(rename = "type")]
        kind: FunctionKind,
        function: NamedFunction,
    },
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ToolMode {
    Auto,
    None,
    Any,
    Required,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum FunctionKind {
    Function,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct NamedFunction {
    name: String,
}

pub(crate) struct Mistral<T> {
    base: Url,
    key: String,
    config: MistralConfig,
    marker: PhantomData<T>,
}
impl Mistral<ChatCompletionsRequest> {
    pub(crate) fn new(route: ProviderRouteInput<'_>) -> Result<Self> {
        let mut config: MistralConfig = route
            .provider_config
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| invalid("invalid Mistral provider_config"))?
            .unwrap_or_default();
        if let Some(effort) = route.reasoning_effort {
            if config.reasoning_effort.is_some() {
                return Err(invalid("duplicate Mistral reasoning_effort"));
            }
            config.reasoning_effort = Some(
                serde_json::from_value(json!(effort))
                    .map_err(|_| invalid("unsupported Mistral reasoning effort"))?,
            );
        }
        if let Some(thinking) = route.thinking {
            match thinking {
                "enabled" | "reasoning" => {
                    if config.prompt_mode.is_some() {
                        return Err(invalid("duplicate Mistral prompt_mode"));
                    }
                    config.prompt_mode = Some(PromptMode::Reasoning);
                }
                "disabled" | "off" => (),
                _ => return Err(invalid("unsupported Mistral thinking option")),
            }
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
        mut request: ChatCompletionsRequest,
    ) -> Result<ProviderHttpRequest> {
        request.restrict_media(types::Vendor::Mistral);
        let mut source = Source::new(
            "mistral",
            "chat_completions",
            &request.model,
            &self.base,
            &request.replay_prefix,
        );
        source.bind(&self.key, &self.config)?;
        let mut messages = Vec::new();
        let mut ids = IdMap::default();
        let mut names = HashMap::new();
        // Register calls first, so every result uses exactly the same reversible mapping.
        for msg in &request.messages {
            if let ChatMessage::Assistant(a) = &msg.message {
                for c in &a.tool_calls {
                    let id = str_field(c, "id")?;
                    ids.get(id)?;
                    names.insert(id.to_owned(), str_field(&c["function"], "name")?.to_owned());
                }
            }
        }
        let tool_sources = request
            .messages
            .iter()
            .filter_map(|m| match &m.message {
                ChatMessage::Other(v) if v["role"] == "tool" => Some(m.source_index),
                _ => None,
            })
            .collect::<std::collections::HashSet<_>>();
        let mut tool_media: HashMap<String, Vec<UserPart>> = HashMap::new();
        for msg in &request.messages {
            if let ChatMessage::Other(v) = &msg.message {
                if v["role"] == "user" && tool_sources.contains(&msg.source_index) {
                    let mut current = None;
                    for p in v["content"]
                        .as_array()
                        .ok_or_else(|| invalid("invalid tool image carrier"))?
                    {
                        if let Some(id) = p["text"]
                            .as_str()
                            .and_then(|s| s.strip_prefix("tool_call_id: "))
                        {
                            current = Some(id.to_owned());
                        } else if p["type"] == "image_url" {
                            let id = current
                                .as_ref()
                                .ok_or_else(|| invalid("tool image missing call association"))?;
                            let url = p["image_url"]["url"]
                                .as_str()
                                .ok_or_else(|| invalid("invalid tool image"))?;
                            tool_media
                                .entry(id.clone())
                                .or_default()
                                .push(UserPart::ImageUrl {
                                    image_url: url.into(),
                                });
                        } else if p["type"] == "text" {
                            let id = current
                                .as_ref()
                                .ok_or_else(|| invalid("tool text missing call association"))?;
                            tool_media
                                .entry(id.clone())
                                .or_default()
                                .push(UserPart::Text {
                                    text: str_field(p, "text")?.to_owned(),
                                });
                        } else {
                            return Err(invalid("unexpected synthetic tool media content"));
                        }
                    }
                }
            }
        }
        for msg in &request.messages {
            match &msg.message {
                ChatMessage::Assistant(a) => {
                    let mut content = Vec::new();
                    if let Some(r) = a.reasoning_content.as_ref().filter(|s| !s.is_empty()) {
                        content.push(ContentPart::Thinking {
                            thinking: vec![ThinkingText {
                                kind: TextKind::Text,
                                text: r.clone(),
                            }],
                        });
                    }
                    if let Some(t) = a.content.as_ref().filter(|s| !s.is_empty()) {
                        content.push(ContentPart::Text { text: t.clone() });
                    }
                    let mut calls = Vec::new();
                    for c in &a.tool_calls {
                        calls.push(ToolCall {
                            id: ids.get(str_field(c, "id")?)?,
                            kind: FunctionKind::Function,
                            function: CallFunction {
                                name: str_field(&c["function"], "name")?.into(),
                                arguments: str_field(&c["function"], "arguments")?.into(),
                            },
                        });
                    }
                    if let (Some(ext), Some(guard)) = (&msg.extension, &msg.source_guard) {
                        if source.matches(ext, guard, &msg.source_prefix) {
                            if let Some(parts) = ext.get("parts") {
                                content = restore_parts(
                                    parts,
                                    a.content.as_deref().unwrap_or(""),
                                    a.reasoning_content.as_deref().unwrap_or(""),
                                )?;
                            }
                        }
                    }
                    if a.content.as_ref().is_none_or(String::is_empty)
                        && a.reasoning_content.as_ref().is_none_or(String::is_empty)
                        && calls.is_empty()
                    {
                        return Err(invalid("Mistral cannot encode an empty assistant"));
                    }
                    messages.push(WireMessage::Assistant {
                        content,
                        tool_calls: calls,
                        prefix: false,
                    });
                }
                ChatMessage::Other(v) => match str_field(v, "role")? {
                    "system" => messages.push(WireMessage::System {
                        content: str_field(v, "content")?.into(),
                    }),
                    "user" => {
                        if !tool_sources.contains(&msg.source_index) {
                            messages.push(WireMessage::User {
                                content: user_content(&v["content"])?,
                            });
                        }
                    }
                    "tool" => {
                        let id = str_field(v, "tool_call_id")?;
                        let name = names
                            .get(id)
                            .ok_or_else(|| invalid("Mistral tool result has no associated call"))?
                            .clone();
                        let text = str_field(v, "content")?;
                        let text = if msg.source_failed {
                            format!("[tool error] {text}")
                        } else {
                            text.into()
                        };
                        let mut parts = vec![UserPart::Text { text }];
                        parts.extend(tool_media.remove(id).unwrap_or_default());
                        messages.push(WireMessage::Tool {
                            tool_call_id: ids.get(id)?,
                            name,
                            content: UserContent::Parts(parts),
                        });
                    }
                    _ => return Err(invalid("unsupported Mistral message role")),
                },
            }
        }
        let tools = request
            .tools
            .iter()
            .map(|t| {
                serde_json::from_value::<InputTool>(t.clone())
                    .map(|t| FunctionTool {
                        kind: FunctionKind::Function,
                        function: FunctionDefinition {
                            name: t.function.name,
                            description: t.function.description,
                            parameters: t.function.parameters,
                            strict: false,
                        },
                    })
                    .map_err(|_| invalid("invalid Mistral tool definition"))
            })
            .collect::<Result<Vec<_>>>()?;
        let cache = if self.config.cache_retention == Some(CacheRetention::None) {
            None
        } else {
            Some(types::text_hash(&request.session_identity))
        };
        let wire = WireRequest {
            model: &request.model,
            messages,
            tools,
            stream: true,
            temperature: request.temperature,
            max_tokens: request.max_tokens,
            top_p: request.top_p,
            stop: &request.stop,
            prompt_mode: self.config.prompt_mode.as_ref(),
            reasoning_effort: self.config.reasoning_effort.as_ref(),
            tool_choice: self.config.tool_choice.as_ref(),
            prompt_cache_key: cache.as_deref(),
        };
        let mut headers = checked_headers(&self.key)?;
        if let Some(cache) = cache.as_ref() {
            headers.insert(
                "x-affinity",
                HeaderValue::from_str(cache).map_err(|_| invalid("invalid Mistral affinity"))?,
            );
        }
        let body = serde_json::to_vec(&wire).map_err(|_| invalid("invalid Mistral request"))?;
        Ok(ProviderHttpRequest::new(
            Method::POST,
            endpoint(&self.base, "v1/chat/completions")?,
            headers,
            body,
            ProviderDecoder::Mistral(MistralDecoder::new(source)),
        ))
    }
}

#[derive(Serialize)]
struct WireRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<FunctionTool>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    stop: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_mode: Option<&'a PromptMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'a Effort>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'a ToolChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<&'a str>,
}
#[derive(Serialize)]
#[serde(tag = "role", rename_all = "snake_case")]
enum WireMessage {
    System {
        content: String,
    },
    User {
        content: UserContent,
    },
    Assistant {
        content: Vec<ContentPart>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
        prefix: bool,
    },
    Tool {
        tool_call_id: String,
        name: String,
        content: UserContent,
    },
}
#[derive(Serialize)]
#[serde(untagged)]
enum UserContent {
    Text(String),
    Parts(Vec<UserPart>),
}
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum UserPart {
    Text { text: String },
    ImageUrl { image_url: String },
}
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ContentPart {
    Text { text: String },
    Thinking { thinking: Vec<ThinkingText> },
}
#[derive(Serialize)]
struct ThinkingText {
    #[serde(rename = "type")]
    kind: TextKind,
    text: String,
}
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum TextKind {
    Text,
}
#[derive(Serialize)]
struct ToolCall {
    id: String,
    #[serde(rename = "type")]
    kind: FunctionKind,
    function: CallFunction,
}
#[derive(Serialize)]
struct CallFunction {
    name: String,
    arguments: String,
}
#[derive(Deserialize)]
struct InputTool {
    function: InputFunction,
}
#[derive(Deserialize)]
struct InputFunction {
    name: String,
    #[serde(default)]
    description: String,
    parameters: Value,
}
#[derive(Serialize)]
struct FunctionTool {
    #[serde(rename = "type")]
    kind: FunctionKind,
    function: FunctionDefinition,
}
#[derive(Serialize)]
struct FunctionDefinition {
    name: String,
    description: String,
    parameters: Value,
    strict: bool,
}
fn user_content(v: &Value) -> Result<UserContent> {
    if let Some(s) = v.as_str() {
        return Ok(UserContent::Text(s.into()));
    }
    let mut parts = Vec::new();
    for p in v
        .as_array()
        .ok_or_else(|| invalid("invalid Mistral content"))?
    {
        match p["type"].as_str() {
            Some("text") => parts.push(UserPart::Text {
                text: str_field(p, "text")?.into(),
            }),
            Some("image_url") => parts.push(UserPart::ImageUrl {
                image_url: p["image_url"]
                    .as_str()
                    .or_else(|| p["image_url"]["url"].as_str())
                    .ok_or_else(|| invalid("invalid Mistral image"))?
                    .into(),
            }),
            _ => return Err(invalid("unsupported Mistral content part")),
        }
    }
    Ok(UserContent::Parts(parts))
}
fn str_field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing Mistral request string"))
}
#[derive(Default)]
struct IdMap {
    forward: HashMap<String, String>,
    reverse: HashMap<String, String>,
}
impl IdMap {
    fn get(&mut self, id: &str) -> Result<String> {
        if let Some(v) = self.forward.get(id) {
            return Ok(v.clone());
        }
        let mapped: String = if valid_id(id) {
            id.into()
        } else {
            types::text_hash(id)[..9].into()
        };
        if self.reverse.get(&mapped).is_some_and(|old| old != id) {
            return Err(invalid("Mistral tool id normalization collision"));
        }
        self.reverse.insert(mapped.clone(), id.into());
        self.forward.insert(id.into(), mapped.clone());
        Ok(mapped)
    }
}
fn valid_id(id: &str) -> bool {
    id.len() == 9 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub(crate) fn checked_headers(key: &str) -> Result<HeaderMap> {
    if key.trim().is_empty() {
        return Err(invalid("missing provider API key"));
    }
    let mut h = HeaderMap::new();
    h.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    h.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| invalid("invalid provider API key"))?,
    );
    Ok(h)
}
pub(crate) fn endpoint(base: &Url, path: &str) -> Result<Url> {
    let mut url = base.clone();
    url.set_path(&format!("{}/{}", base.path().trim_end_matches('/'), path));
    url.set_fragment(None);
    Ok(url)
}
#[derive(Clone)]
pub(crate) struct Source {
    provider: String,
    api: String,
    model: String,
    scope: String,
    prefix: String,
}
impl Source {
    pub(crate) fn bind(&mut self, key: &str, config: &impl Serialize) -> Result<()> {
        let identity = serde_json::to_string(&(self.scope.as_str(), key, config))
            .map_err(|_| invalid("invalid native source configuration"))?;
        self.scope = types::text_hash(&identity);
        Ok(())
    }
    pub(crate) fn new(provider: &str, api: &str, model: &str, base: &Url, prefix: &str) -> Self {
        Self {
            provider: provider.into(),
            api: api.into(),
            model: model.into(),
            scope: types::text_hash(base.as_str()),
            prefix: prefix.into(),
        }
    }
    pub(crate) fn matches(&self, e: &Map<String, Value>, guard: &Value, prefix: &str) -> bool {
        e.get("version") == Some(&json!(1))
            && e.get("provider") == Some(&json!(self.provider))
            && e.get("api") == Some(&json!(self.api))
            && e.get("model") == Some(&json!(self.model))
            && e.get("scope") == Some(&json!(self.scope))
            && e.get("prefix") == Some(&json!(prefix))
            && e.get("guard") == Some(guard)
    }
    pub(crate) fn envelope(
        &self,
        content: &str,
        reasoning: &str,
        calls: Vec<InferenceToolCall>,
    ) -> Map<String, Value> {
        let msg = InferenceMessage::Assistant {
            extension: None,
            content: Some(content.into()),
            reasoning: Some(reasoning.into()),
            tool_calls: calls,
        };
        json!({"version":1,"provider":self.provider,"api":self.api,"model":self.model,"scope":self.scope,"prefix":self.prefix,"guard":types::message_guard(&msg)}).as_object().unwrap().clone()
    }
}
// SSE framing is independent of UTF-8 chunk boundaries and preserves multiline data.
#[derive(Default)]
pub(crate) struct RawSse {
    pending: Vec<u8>,
    data: Vec<String>,
    total: usize,
    after_cr: bool,
    seen_line: bool,
}
impl RawSse {
    pub(crate) fn push(&mut self, chunk: &[u8], eof: bool) -> Result<Vec<Value>> {
        self.total = self
            .total
            .checked_add(chunk.len())
            .ok_or_else(|| decode("SSE size overflow"))?;
        if self.total > types::MAX_RESPONSE_BYTES {
            return Err(decode("SSE response exceeds limit"));
        }
        self.pending.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.pending.iter().position(|b| *b == b'\n' || *b == b'\r') {
            let mut line = self.pending.drain(..=pos).collect::<Vec<_>>();
            let separator = line.pop().unwrap();
            if self.after_cr && separator == b'\n' && line.is_empty() {
                self.after_cr = false;
                continue;
            }
            self.after_cr = separator == b'\r';
            self.line(&line, &mut out)?;
        }
        if eof {
            if !self.pending.is_empty() {
                let line = std::mem::take(&mut self.pending);
                self.line(&line, &mut out)?;
            }
            self.line(&[], &mut out)?;
        }
        Ok(out)
    }
    fn line(&mut self, line: &[u8], out: &mut Vec<Value>) -> Result<()> {
        let mut line = std::str::from_utf8(line).map_err(|_| decode("invalid SSE UTF-8"))?;
        if !self.seen_line {
            line = line.strip_prefix('\u{feff}').unwrap_or(line);
            self.seen_line = true;
        }
        if line.is_empty() {
            let data = std::mem::take(&mut self.data).join("\n");
            if !data.trim().is_empty() && data.trim() != "[DONE]" {
                out.push(serde_json::from_str(&data).map_err(|_| decode("invalid SSE JSON"))?);
            }
        } else if let Some(s) = line.strip_prefix("data:") {
            self.data.push(s.strip_prefix(' ').unwrap_or(s).into());
        } else if line == "data" {
            self.data.push(String::new());
        }
        Ok(())
    }
}
#[derive(Default)]
struct StreamCall {
    id: String,
    name: String,
    args: String,
}
pub(crate) struct MistralDecoder {
    pub(crate) diagnostics: crate::types::SharedDecoderDiagnostics,
    sse: RawSse,
    source: Source,
    content: String,
    reasoning: String,
    parts: Vec<Value>,
    calls: BTreeMap<usize, StreamCall>,
    finished: bool,
    response_id: Option<String>,
}
impl MistralDecoder {
    fn new(source: Source) -> Self {
        Self {
            diagnostics: Default::default(),
            sse: RawSse::default(),
            source,
            content: String::new(),
            reasoning: String::new(),
            parts: vec![],
            calls: BTreeMap::new(),
            finished: false,
            response_id: None,
        }
    }
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>> {
        let events = self.sse.push(chunk, false)?;
        self.events(events)
    }
    pub(crate) fn finish(mut self) -> Result<Vec<ProviderFragment>> {
        let events = self.sse.push(&[], true)?;
        let out = self.events(events)?;
        if !self.finished {
            return Err(types::incomplete("Mistral stream missing finish reason"));
        }
        Ok(out)
    }
    fn text(&mut self, text: &str, thinking: bool, out: &mut Vec<ProviderFragment>) {
        let target = if thinking {
            &mut self.reasoning
        } else {
            &mut self.content
        };
        let offset = target.len();
        target.push_str(text);
        self.parts.push(
            json!({"kind":if thinking{"thinking"}else{"text"},"offset":offset,"length":text.len()}),
        );
        out.push(if thinking {
            ProviderFragment::Reasoning(text.into())
        } else {
            ProviderFragment::Content(text.into())
        });
    }
    fn events(&mut self, events: Vec<Value>) -> Result<Vec<ProviderFragment>> {
        let mut out = Vec::new();
        for v in events {
            if v.get("error").is_some_and(|error| !error.is_null()) {
                return Err(decode("Mistral provider reported an error"));
            }
            if v.get("choices").is_none() {
                if let Some(kind) = v.get("type").and_then(Value::as_str) {
                    let name = types::protocol_diagnostic_name(kind);
                    types::report_provider_diagnostic(
                        &self.diagnostics,
                        format!("mistral.event:{name}"),
                        format!("unconverted Mistral event={name}; continuing supported output"),
                    );
                    continue;
                }
            }
            let choices = v["choices"]
                .as_array()
                .ok_or_else(|| decode("invalid Mistral choices"))?;
            if let Some(id) = v.get("id").and_then(Value::as_str) {
                if self.response_id.is_none() {
                    self.response_id = Some(id.into());
                }
            }
            if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
                let input = u
                    .get("prompt_tokens")
                    .map(|_| number(u, "prompt_tokens"))
                    .transpose()?
                    .unwrap_or(0);
                let output = u
                    .get("completion_tokens")
                    .map(|_| number(u, "completion_tokens"))
                    .transpose()?
                    .unwrap_or(0);
                let cached = u
                    .pointer("/prompt_tokens_details/cached_tokens")
                    .or_else(|| u.pointer("/promptTokensDetails/cachedTokens"))
                    .or_else(|| u.pointer("/prompt_token_details/cached_tokens"))
                    .or_else(|| u.pointer("/promptTokenDetails/cachedTokens"))
                    .or_else(|| u.get("num_cached_tokens"))
                    .or_else(|| u.get("numCachedTokens"))
                    .map(|v| {
                        v.as_u64()
                            .ok_or_else(|| decode("invalid Mistral cached usage"))
                    })
                    .transpose()?
                    .unwrap_or(0)
                    .min(input);
                out.push(ProviderFragment::Usage(InferenceUsage {
                    input_tokens: input,
                    output_tokens: output,
                    cache_hit_tokens: Some(cached),
                }));
            }
            let Some(choice) = choices.first() else {
                continue;
            };
            let delta = &choice["delta"];
            if self.finished {
                if delta.as_object().is_some_and(|d| !d.is_empty())
                    || choice.get("finish_reason").is_some_and(|v| !v.is_null())
                {
                    return Err(decode("Mistral content after finish"));
                }
                continue;
            }
            if let Some(content) = delta.get("content").filter(|v| !v.is_null()) {
                if let Some(s) = content.as_str() {
                    self.text(s, false, &mut out);
                } else {
                    for p in content
                        .as_array()
                        .ok_or_else(|| decode("invalid Mistral delta content"))?
                    {
                        match p["type"].as_str() {
                            Some("text") => self.text(event_str(p, "text")?, false, &mut out),
                            Some("thinking") => {
                                for t in p["thinking"]
                                    .as_array()
                                    .ok_or_else(|| decode("invalid Mistral thinking"))?
                                {
                                    self.text(event_str(t, "text")?, true, &mut out);
                                }
                            }
                            Some(kind) => {
                                let name = types::protocol_diagnostic_name(kind);
                                types::report_provider_diagnostic(&self.diagnostics, format!("mistral.content:{name}"), format!("unconverted Mistral content type={name}; continuing supported output"));
                            }
                            None => return Err(decode("invalid Mistral content type")),
                        }
                    }
                }
            }
            if let Some(calls) = delta.get("tool_calls").filter(|v| !v.is_null()) {
                for c in calls
                    .as_array()
                    .ok_or_else(|| decode("invalid Mistral tool calls"))?
                {
                    let i = c["index"]
                        .as_u64()
                        .filter(|i| *i < 256)
                        .ok_or_else(|| decode("invalid Mistral tool index"))?
                        as usize;
                    let call = self.calls.entry(i).or_default();
                    let mut id = None;
                    let mut name = None;
                    if let Some(s) = c.get("id").filter(|v| !v.is_null()) {
                        let s = s
                            .as_str()
                            .ok_or_else(|| decode("invalid Mistral tool id delta"))?;
                        call.id.push_str(s);
                        id = Some(s.into());
                        if call.id.len() > 9 || !call.id.bytes().all(|b| b.is_ascii_alphanumeric())
                        {
                            return Err(decode("invalid Mistral tool id"));
                        }
                    }
                    if let Some(s) = c["function"].get("name").filter(|v| !v.is_null()) {
                        let s = s
                            .as_str()
                            .ok_or_else(|| decode("invalid Mistral tool name delta"))?;
                        call.name.push_str(s);
                        name = Some(s.into());
                    }
                    let args = match c["function"].get("arguments") {
                        None => String::new(),
                        Some(a) if a.is_string() => a.as_str().unwrap().into(),
                        Some(a) if a.is_object() => a.to_string(),
                        _ => return Err(decode("invalid Mistral tool arguments delta")),
                    };
                    call.args.push_str(&args);
                    out.push(ProviderFragment::ToolCallDelta {
                        index: i,
                        id,
                        name,
                        arguments: args,
                    });
                }
            }
            if let Some(reason) = choice.get("finish_reason").filter(|v| !v.is_null()) {
                let reason = match reason.as_str() {
                    Some("stop") => InferenceStopReason::Completed,
                    Some("length" | "model_length") => InferenceStopReason::Length,
                    Some("tool_calls") => InferenceStopReason::ToolCalls,
                    _ => return Err(decode("unsupported Mistral finish reason")),
                };
                let mut calls = Vec::new();
                let mut ids = std::collections::HashSet::new();
                for call in self.calls.values() {
                    if !valid_id(&call.id) || call.name.is_empty() || !ids.insert(&call.id) {
                        return Err(decode("incomplete Mistral tool call"));
                    }
                    let args: Value = serde_json::from_str(&call.args)
                        .map_err(|_| decode("invalid completed Mistral tool JSON"))?;
                    if !args.is_object() {
                        return Err(decode("Mistral tool arguments must be object"));
                    }
                    calls.push(InferenceToolCall {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        arguments: args,
                    });
                }
                if reason == InferenceStopReason::ToolCalls && calls.is_empty() {
                    return Err(decode("Mistral tool finish without calls"));
                }
                let mut ext = self.source.envelope(&self.content, &self.reasoning, calls);
                ext.insert("parts".into(), json!(self.parts));
                if let Some(id) = &self.response_id {
                    ext.insert("response_id".into(), json!(id));
                }
                out.push(ProviderFragment::Extension(ext));
                out.push(ProviderFragment::Finished(reason));
                self.finished = true;
            }
        }
        Ok(out)
    }
}
pub(crate) fn event_str<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v.get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| decode("missing event string"))
}
pub(crate) fn number(v: &Value, k: &str) -> Result<u64> {
    v.get(k)
        .and_then(Value::as_u64)
        .ok_or_else(|| decode("invalid usage count"))
}
pub(crate) fn segment<'a>(v: &Value, text: &'a str) -> Result<&'a str> {
    let a = v["offset"]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| invalid("invalid native segment offset"))?;
    let n = v["length"]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| invalid("invalid native segment length"))?;
    text.get(
        a..a.checked_add(n)
            .ok_or_else(|| invalid("native segment overflow"))?,
    )
    .ok_or_else(|| invalid("invalid native segment range"))
}
fn restore_parts(v: &Value, content: &str, reasoning: &str) -> Result<Vec<ContentPart>> {
    let mut out = Vec::new();
    let mut c = 0;
    let mut r = 0;
    for p in v
        .as_array()
        .ok_or_else(|| invalid("invalid Mistral native parts"))?
    {
        let thinking = match p["kind"].as_str() {
            Some("thinking") => true,
            Some("text") => false,
            _ => return Err(invalid("invalid Mistral native part")),
        };
        let (text, offset) = if thinking {
            (reasoning, &mut r)
        } else {
            (content, &mut c)
        };
        if p["offset"] != json!(*offset) {
            return Err(invalid("noncontiguous Mistral native segment"));
        }
        let s = segment(p, text)?;
        *offset += s.len();
        out.push(if thinking {
            ContentPart::Thinking {
                thinking: vec![ThinkingText {
                    kind: TextKind::Text,
                    text: s.into(),
                }],
            }
        } else {
            ContentPart::Text { text: s.into() }
        });
    }
    if c != content.len() || r != reasoning.len() {
        return Err(invalid("incomplete Mistral native segments"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use inference_core::{DomainRequest, InferenceParameters};
    fn domain(messages: Vec<InferenceMessage>) -> DomainRequest {
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages,
            tools: vec![],
            config: InferenceParameters {
                model: "mistral-model".into(),
                temperature: Some(0.5),
                max_output_tokens: Some(100),
                top_p: Some(0.8),
                stop: vec!["END".into()],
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
    fn adapter(config: Option<&Value>) -> Mistral<ChatCompletionsRequest> {
        Mistral::new(ProviderRouteInput {
            base_url: &Url::parse("https://example.test/gateway/").unwrap(),
            api_key: "test-key",
            provider_config: config,
            thinking: None,
            reasoning_effort: None,
        })
        .unwrap()
    }
    fn event(v: Value) -> Vec<u8> {
        format!("data: {v}\r\n\r\n").into_bytes()
    }
    #[test]
    fn unknown_content_reports_while_known_text_and_finish_remain_usable() {
        let d = domain(vec![user()]);
        let mut decoder = adapter(None)
            .process_request(ChatCompletionsRequest::try_from(d).unwrap())
            .unwrap()
            .decoder;
        let diagnostics = decoder.diagnostics();
        let mut fragments = decoder
            .push(&event(
                json!({"type":"future_event","data":"private-payload"}),
            ))
            .unwrap();
        fragments.extend(decoder.push(&event(json!({"choices":[{"index":0,"delta":{"content":[{"type":"future_media","data":"private-media"},{"type":"text","text":"OK"}]},"finish_reason":"stop"}]}))).unwrap());
        fragments.extend(decoder.finish().unwrap());
        assert!(fragments
            .iter()
            .any(|fragment| matches!(fragment, ProviderFragment::Content(text) if text == "OK")));
        assert!(matches!(
            fragments.last(),
            Some(ProviderFragment::Finished(InferenceStopReason::Completed))
        ));
        let reports = diagnostics.lock().unwrap().drain(true);
        assert_eq!(reports.len(), 2);
        assert!(!reports.join(" ").contains("private-"));
        for fragment in fragments {
            if let ProviderFragment::Extension(extension) = fragment {
                assert!(!serde_json::to_string(&extension)
                    .unwrap()
                    .contains("private-"));
            }
        }
        let mut malformed = adapter(None)
            .process_request(ChatCompletionsRequest::try_from(domain(vec![user()])).unwrap())
            .unwrap()
            .decoder;
        assert!(malformed
            .push(&event(
                json!({"choices":[{"delta":{"content":[{"type":"text","text":17}]}}]})
            ))
            .is_err());
    }

    #[test]
    fn actual_request_native_reasoning_media_tools_and_stable_cache() {
        let call = InferenceToolCall {
            id: "original-call-id".into(),
            name: "inspect".into(),
            arguments: json!({"x":1}),
        };
        let mut d = domain(vec![
            user(),
            InferenceMessage::Assistant {
                extension: None,
                content: Some("answer".into()),
                reasoning: Some("think".into()),
                tool_calls: vec![call],
            },
            InferenceMessage::Tool {
                extension: None,
                call_id: "original-call-id".into(),
                content: "failed output".into(),
                data: vec![inference_core::InferenceMedia {
                    media_type: "image/png".into(),
                    data: "iVBORw0KGgo=".into(),
                }],
                failed: true,
            },
        ]);
        d.tools.push(inference_core::InferenceToolDefinition {
            name: "inspect".into(),
            description: "Inspect".into(),
            input_schema: json!({"type":"object"}),
        });
        let cfg = json!({"prompt_mode":"reasoning","reasoning_effort":"high"});
        let a = adapter(Some(&cfg));
        let first = a
            .process_request(ChatCompletionsRequest::try_from(d.clone()).unwrap())
            .unwrap();
        let second = a
            .process_request(ChatCompletionsRequest::try_from(d).unwrap())
            .unwrap();
        assert_eq!(
            first.url.as_str(),
            "https://example.test/gateway/v1/chat/completions"
        );
        assert_eq!(first.method, Method::POST);
        assert_eq!(first.headers[AUTHORIZATION], "Bearer test-key");
        assert_eq!(first.body, second.body);
        let v: Value = serde_json::from_slice(&first.body).unwrap();
        assert_eq!(v["messages"].as_array().unwrap().len(), 3);
        assert_eq!(v["messages"][1]["content"][0]["type"], "thinking");
        assert_eq!(v["messages"][1]["prefix"], false);
        let id = v["messages"][1]["tool_calls"][0]["id"].as_str().unwrap();
        assert!(valid_id(id));
        assert_eq!(v["messages"][2]["tool_call_id"], id);
        assert_eq!(v["messages"][2]["name"], "inspect");
        assert_eq!(
            v["messages"][2]["content"][1]["image_url"],
            "data:image/png;base64,iVBORw0KGgo="
        );
        assert_eq!(
            v["messages"][2]["content"][0]["text"],
            "[tool error] failed output"
        );
        assert_eq!(v["tools"][0]["function"]["strict"], false);
        assert_eq!(v["top_p"], json!(0.8));
        assert_eq!(v["stop"], json!(["END"]));
        assert_eq!(
            v["prompt_cache_key"].as_str().unwrap(),
            first.headers["x-affinity"].to_str().unwrap()
        );
    }
    #[test]
    fn fragmented_sse_native_order_and_guarded_replay() {
        let d = domain(vec![user()]);
        let request = ChatCompletionsRequest::try_from(d.clone()).unwrap();
        let mut source = Source::new(
            "mistral",
            "chat_completions",
            &request.model,
            &adapter(None).base,
            &request.replay_prefix,
        );
        let a = adapter(None);
        source.bind(&a.key, &a.config).unwrap();
        let mut decoder = MistralDecoder::new(source);
        let mut bytes = event(
            json!({"id":"response-1","choices":[{"delta":{"content":[{"type":"text","text":"你"},{"type":"thinking","thinking":[{"text":"reason"}]},{"type":"text","text":"好"}]},"finish_reason":null}]}),
        );
        bytes.extend(event(json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":3,"prompt_token_details":{"cached_tokens":4}}})));
        bytes.extend_from_slice(b"data: [DONE]\n\n");
        let mut fragments = Vec::new();
        for b in bytes {
            fragments.extend(decoder.push(&[b]).unwrap());
        }
        fragments.extend(decoder.finish().unwrap());
        assert!(fragments.iter().any(|f|matches!(f,ProviderFragment::Usage(u) if u.input_tokens==10&&u.cache_hit_tokens==Some(4))));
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
            reasoning: Some("reason".into()),
            content: Some("你好".into()),
            tool_calls: vec![],
        });
        let body = adapter(None)
            .process_request(ChatCompletionsRequest::try_from(replay.clone()).unwrap())
            .unwrap()
            .body;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["messages"][1]["content"][0]["text"], "你");
        assert_eq!(v["messages"][1]["content"][1]["type"], "thinking");
        assert_eq!(v["messages"][1]["content"][2]["text"], "好");
        if let InferenceMessage::Assistant { content, .. } = &mut replay.messages[1] {
            *content = Some("changed".into());
        }
        let body = adapter(None)
            .process_request(ChatCompletionsRequest::try_from(replay).unwrap())
            .unwrap()
            .body;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["messages"][1]["content"][0]["type"], "thinking");
        assert_eq!(v["messages"][1]["content"][1]["text"], "changed");
    }
    #[test]
    fn sse_requires_finish_and_valid_tool_json() {
        let source = Source::new(
            "mistral",
            "chat_completions",
            "m",
            &Url::parse("https://example.test").unwrap(),
            "p",
        );
        let mut dec = MistralDecoder::new(source.clone());
        dec.push(b"data: [DONE]\n\n").unwrap();
        assert!(dec.finish().is_err());
        for reason in ["error", "content_filter", "future"] {
            let mut dec = MistralDecoder::new(source.clone());
            assert!(dec
                .push(&event(
                    json!({"choices":[{"delta":{},"finish_reason":reason}]})
                ))
                .is_err());
        }
        let mut dec = MistralDecoder::new(source);
        dec.push(&event(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"abc123XYZ","function":{"name":"f","arguments":"{"}}]}}]}))).unwrap();
        assert!(dec
            .push(&event(
                json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]})
            ))
            .is_err());
    }
    #[test]
    fn id_mapping_is_reversible_and_collision_is_explicit() {
        let mut ids = IdMap::default();
        let mapped = ids.get("not nine").unwrap();
        assert_eq!(mapped, ids.get("not nine").unwrap());
        assert!(ids.get(&mapped).is_err());
        assert_eq!(ids.reverse[&mapped], "not nine");
        assert_eq!(IdMap::default().get("abc123XYZ").unwrap(), "abc123XYZ");
    }
    #[test]
    fn native_source_guard_checks_scope_model_api_prefix_tools_and_plaintext() {
        let base = Url::parse("https://example.test").unwrap();
        let source = Source::new(
            "mistral",
            "chat_completions",
            "m",
            &base,
            "prefix-with-tools",
        );
        let ext = source.envelope("text", "thinking", vec![]);
        let guard = ext["guard"].clone();
        assert!(source.matches(&ext, &guard, "prefix-with-tools"));
        for (key, value) in [
            ("provider", json!("pi")),
            ("api", json!("pi_messages")),
            ("model", json!("other")),
            ("scope", json!("other")),
            ("prefix", json!("changed-tools-or-history")),
            ("guard", json!({})),
            ("version", json!(2)),
        ] {
            let mut changed = ext.clone();
            changed.insert(key.into(), value);
            assert!(
                !source.matches(&changed, &guard, "prefix-with-tools"),
                "{key}"
            );
        }
        assert!(!Source::new(
            "mistral",
            "chat_completions",
            "m",
            &Url::parse("https://other.test").unwrap(),
            "prefix-with-tools"
        )
        .matches(&ext, &guard, "prefix-with-tools"));
        assert!(!source.matches(&ext, &guard, "changed-tools-or-history"));
        let mut bound = source.clone();
        bound
            .bind("credential-a", &json!({"reasoning":"high"}))
            .unwrap();
        let ext = bound.envelope("text", "thinking", vec![]);
        for (key, config) in [
            ("credential-b", json!({"reasoning":"high"})),
            ("credential-a", json!({"reasoning":"low"})),
        ] {
            let mut other = source.clone();
            other.bind(key, &config).unwrap();
            assert!(!other.matches(&ext, &guard, "prefix-with-tools"));
        }
        assert!(!serde_json::to_string(&ext)
            .unwrap()
            .contains("credential-a"));
    }
    #[test]
    fn indexed_tool_deltas_keep_incremental_name_and_arguments() {
        let source = Source::new(
            "mistral",
            "chat_completions",
            "m",
            &Url::parse("https://example.test").unwrap(),
            "p",
        );
        let mut dec = MistralDecoder::new(source);
        let mut all=dec.push(&event(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"abc12","function":{"name":"ins","arguments":"{\"x\":"}}]}}]}))).unwrap();
        all.extend(dec.push(&event(json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"3XYZ","function":{"name":"pect","arguments":"1}"}}]},"finish_reason":"tool_calls"}]}))).unwrap());
        all.extend(dec.finish().unwrap());
        assert!(all.iter().any(|f| matches!(
            f,
            ProviderFragment::Finished(InferenceStopReason::ToolCalls)
        )));
        let ext = all
            .into_iter()
            .find_map(|f| {
                if let ProviderFragment::Extension(e) = f {
                    Some(e)
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(ext["guard"]["calls"][0]["id"], "abc123XYZ");
        assert_eq!(ext["guard"]["calls"][0]["name"], "inspect");
    }
    #[test]
    fn raw_sse_accepts_all_line_endings_and_multiline_data() {
        for newline in ["\r", "\n", "\r\n"] {
            let bytes=format!("\u{feff}: comment{newline}event: ignored{newline}data: {{{newline}data: \"text\":\"你好\"}}{newline}{newline}data: [DONE]{newline}{newline}");
            let mut sse = RawSse::default();
            let mut out = Vec::new();
            for b in bytes.bytes() {
                out.extend(sse.push(&[b], false).unwrap());
            }
            out.extend(sse.push(&[], true).unwrap());
            assert_eq!(out, vec![json!({"text":"你好"})]);
        }
        let mut sse = RawSse::default();
        assert!(sse.push(b"data: \xff\n\n", false).is_err());
    }
    #[test]
    fn parallel_tool_images_rejoin_the_original_call() {
        let mut messages = vec![
            user(),
            InferenceMessage::Assistant {
                extension: None,
                content: None,
                reasoning: None,
                tool_calls: vec![
                    InferenceToolCall {
                        id: "first-call".into(),
                        name: "f".into(),
                        arguments: json!({}),
                    },
                    InferenceToolCall {
                        id: "second-call".into(),
                        name: "g".into(),
                        arguments: json!({}),
                    },
                ],
            },
        ];
        for (id, text) in [("first-call", "one"), ("second-call", "two")] {
            messages.push(InferenceMessage::Tool {
                extension: None,
                call_id: id.into(),
                content: text.into(),
                data: vec![inference_core::InferenceMedia {
                    media_type: "image/png".into(),
                    data: "iVBORw0KGgo=".into(),
                }],
                failed: false,
            });
        }
        let body = adapter(None)
            .process_request(ChatCompletionsRequest::try_from(domain(messages)).unwrap())
            .unwrap()
            .body;
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["messages"].as_array().unwrap().len(), 4);
        for (i, name, text) in [(2, "f", "one"), (3, "g", "two")] {
            assert_eq!(v["messages"][i]["name"], name);
            assert_eq!(v["messages"][i]["content"][0]["text"], text);
            assert_eq!(
                v["messages"][i]["content"][1]["image_url"],
                "data:image/png;base64,iVBORw0KGgo="
            );
        }
    }
    #[test]
    fn foreign_opaque_metadata_cannot_make_an_empty_assistant_encodable() {
        let d = domain(vec![
            user(),
            InferenceMessage::Assistant {
                extension: Some(json!({"foreign":"opaque"}).as_object().unwrap().clone()),
                reasoning: None,
                content: None,
                tool_calls: vec![],
            },
        ]);
        assert!(adapter(None)
            .process_request(ChatCompletionsRequest::try_from(d).unwrap())
            .is_err());
    }
}
