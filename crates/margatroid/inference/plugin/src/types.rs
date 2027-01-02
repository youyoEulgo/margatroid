use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use client_core::Clients;
use inference_core::{
    DomainRequest, InferenceError, InferenceErrorKind, InferenceMedia, InferenceMessage,
    InferenceRequest, InferenceResponse, InferenceStopReason, InferenceToolCall, InferenceUsage,
    ModelRoute,
};
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Method, Url};
use sekaio::runtime::RuntimeEventSender;
use sekaio::{Entity, Event, Resource};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

pub(crate) type Result<T, E = InferenceError> = std::result::Result<T, E>;

pub(crate) const MAX_RESPONSE_BYTES: usize = 128 * 1024 * 1024;
pub(crate) const MAX_CONFIG_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const FRAGMENT_CAPACITY: usize = 32;

// Request-local diagnostics stay outside domain content and response metadata.
#[derive(Default)]
pub(crate) struct DecoderDiagnostics {
    pending: Vec<String>,
    reported: HashSet<String>,
    repeated: u64,
}

pub(crate) type SharedDecoderDiagnostics = Arc<Mutex<DecoderDiagnostics>>;

impl DecoderDiagnostics {
    pub(crate) fn report(&mut self, key: String, message: String) {
        if self.reported.contains(&key) || self.reported.len() >= 32 {
            self.repeated = self.repeated.saturating_add(1);
            return;
        }
        self.reported.insert(key);
        self.pending.push(message);
    }

    pub(crate) fn drain(&mut self, finished: bool) -> Vec<String> {
        let mut messages = std::mem::take(&mut self.pending);
        if finished && self.repeated > 0 {
            messages.push(format!(
                "provider compatibility report: {} additional unknown behaviors coalesced; up to 32 distinct behaviors reported per response",
                std::mem::take(&mut self.repeated)
            ));
        }
        messages
    }
}

pub(crate) fn protocol_diagnostic_name(name: &str) -> &str {
    if !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        name
    } else {
        "<invalid name>"
    }
}

pub(crate) fn report_provider_diagnostic(
    diagnostics: &SharedDecoderDiagnostics,
    key: String,
    message: String,
) {
    diagnostics
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .report(key, message);
}

/// Shares the HTTP client and World event sender used by inference workers.
#[derive(Resource)]
pub struct HttpRuntime {
    pub(crate) client: reqwest::Client,
    pub(crate) world: Arc<RuntimeEventSender>,
}

/// Signals that the World can wake the Agent if the finished request is still current.
#[derive(Clone, Event)]
pub(crate) struct InferenceCleanupFinished {
    pub agent: Entity,
    pub request_id: String,
    pub source: Arc<std::sync::atomic::AtomicBool>,
    pub instance: String,
}

/// Asks the World to apply a session extension only if the request is still current and uncancelled.
#[derive(Clone, Event)]
pub(crate) struct InferenceSessionCommit {
    pub agent: Entity,
    pub instance: String,
    pub request_id: String,
    pub source: Arc<std::sync::atomic::AtomicBool>,
    pub cancel: tokio_util::sync::CancellationToken,
    pub value: String,
    pub reply: sekaio::executor::Reply<Result<()>>,
}

// Persisted session state is interpreted only at this plugin boundary.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SessionSource {
    provider: String,
    api: String,
    model: String,
    scope: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionEnvelope {
    version: u32,
    source: SessionSource,
    value: String,
}
impl SessionSource {
    pub(crate) fn from_route(route: &ModelRoute) -> Self {
        // JSON tuple encoding preserves boundaries; only the digest is persisted.
        let private = serde_json::to_string(&(
            &route.base_url,
            &route.api_key,
            &route.provider_config,
            &route.thinking,
            &route.reasoning_effort,
        ))
        .expect("route fingerprint serialization");
        Self {
            provider: route.provider.clone(),
            api: route.api_type.clone(),
            model: route.model.clone(),
            scope: text_hash(&private),
        }
    }
    pub(crate) fn wrap(&self, value: String) -> String {
        serde_json::to_string(&SessionEnvelope {
            version: 1,
            source: self.clone(),
            value,
        })
        .expect("session envelope serialization")
    }
    pub(crate) fn unwrap(&self, stored: Option<&str>) -> Result<Option<String>> {
        let Some(stored) = stored else {
            return Ok(None);
        };
        let invalid = || {
            InferenceError::new(
                InferenceErrorKind::InvalidRequest,
                "malformed stored inference session envelope",
            )
        };
        let envelope: SessionEnvelope = serde_json::from_str(stored).map_err(|_| invalid())?;
        if envelope.version != 1
            || envelope.source.provider.is_empty()
            || envelope.source.api.is_empty()
            || envelope.source.model.is_empty()
            || envelope.source.scope.len() != 64
            || !envelope
                .source
                .scope
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(invalid());
        }
        Ok((envelope.source == *self).then_some(envelope.value))
    }
}

pub(crate) struct InferenceContext {
    pub request: InferenceRequest,
    pub reply: Option<oneshot::Sender<Result<InferenceResponse>>>,
    pub http_request: Option<ProviderHttpRequest>,
    pub model_config: Option<inference_core::ModelConfigFile>,
    pub tools: Vec<inference_core::InferenceToolDefinition>,
    pub session_extension: Option<String>,
    pub session_identity: String,
    pub session_source: Option<SessionSource>,
    pub agent_instance: String,
    pub world: std::sync::Weak<RuntimeEventSender>,
    pub deadline: tokio::time::Instant,
    pub client: reqwest::Client,
    pub gate: Arc<Mutex<StreamGate>>,
    pub delivery: StreamDelivery,
    #[cfg(test)]
    pub cleanup_gate: Option<(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>,
}

#[derive(Clone)]
pub(crate) struct StreamDelivery {
    pub id: String,
    pub agent: String,
    pub turn: Option<String>,
    pub tag: Option<Value>,
    pub clients: Clients,
    pub diagnostic_storage: Option<storage_core::AgentStorage>,
    pub source_alive: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Default)]
pub(crate) struct StreamGate {
    pub closed: bool,
    pub sequence: u64,
    pub accumulator: ResponseAccumulator,
}
impl StreamGate {
    pub fn close(&mut self) {
        self.closed = true;
    }
}

pub(crate) enum ProviderFragment {
    Content(String),
    Reasoning(String),
    ToolCallDelta {
        index: usize,
        id: Option<String>,
        name: Option<String>,
        arguments: String,
    },
    Usage(InferenceUsage),
    #[allow(dead_code)]
    // Opaque extension channel; current native decoders deliberately leave it unused.
    Extension(serde_json::Map<String, Value>),
    #[allow(dead_code)]
    // Vendor state update channel; no vendor interpretation is enabled in this change.
    SessionExtension(String),
    Finished(InferenceStopReason),
}

#[derive(Default)]
pub(crate) struct ResponseAccumulator {
    pub content: String,
    pub reasoning: String,
    pub calls: BTreeMap<usize, CallBuilder>,
    pub usage: Option<InferenceUsage>,
    pub reason: Option<InferenceStopReason>,
    pub extension: Option<serde_json::Map<String, Value>>,
    pub session_extension: Option<String>,
    pub bytes: usize,
}

#[derive(Default)]
pub(crate) struct CallBuilder {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

// Private vendor replay metadata; only the selected concrete adapter interprets it.
#[derive(Clone)]
pub(crate) struct ReplaySource {
    pub(crate) provider: String,
    pub(crate) api: ApiFormat,
    pub(crate) model: String,
    pub(crate) scope: String,
    pub(crate) prefix: String,
}
impl ReplaySource {
    pub(crate) fn envelope(
        &self,
        guard: Value,
        items: Vec<Value>,
    ) -> serde_json::Map<String, Value> {
        let mut envelope = serde_json::Map::new();
        envelope.insert("version".into(), 1.into());
        envelope.insert("provider".into(), self.provider.clone().into());
        envelope.insert("api".into(), self.api.as_str().into());
        envelope.insert("model".into(), self.model.clone().into());
        envelope.insert("scope".into(), self.scope.clone().into());
        envelope.insert("prefix".into(), self.prefix.clone().into());
        envelope.insert("guard".into(), guard);
        envelope.insert("items".into(), Value::Array(items));
        envelope
    }
    pub(crate) fn matches(
        &self,
        extension: &serde_json::Map<String, Value>,
        guard: &Value,
    ) -> bool {
        extension.get("version") == Some(&json!(1))
            && extension.get("provider") == Some(&json!(self.provider))
            && extension.get("api") == Some(&json!(self.api.as_str()))
            && extension.get("model") == Some(&json!(self.model))
            && extension.get("scope") == Some(&json!(self.scope))
            && extension.get("guard") == Some(guard)
            && extension.get("prefix") == Some(&json!(self.prefix))
    }
}

pub(crate) struct NativeDecoder {
    decoder: FormatDecoder,
    capture: NativeCapture,
}
impl NativeDecoder {
    pub(crate) fn new(
        api: ApiFormat,
        provider: &str,
        model: &str,
        scope: String,
        prefix: String,
    ) -> Self {
        let mut decoder = FormatDecoder::new(api);
        decoder.codex_events = provider == "openai-codex";
        let diagnostics = decoder.diagnostics.clone();
        Self {
            decoder,
            capture: NativeCapture::new(
                ReplaySource {
                    provider: provider.into(),
                    api,
                    model: model.into(),
                    scope,
                    prefix,
                },
                diagnostics,
            ),
        }
    }

    fn push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>> {
        let capture = &mut self.capture;
        let fragments = self
            .decoder
            .push_with(chunk, |kind, value| capture.observe(kind, value))?;
        self.capture.accept(fragments)
    }
    fn finish(mut self) -> Result<Vec<ProviderFragment>> {
        let capture = &mut self.capture;
        let fragments = self
            .decoder
            .finish_with(|kind, value| capture.observe(kind, value))?;
        self.capture.accept(fragments)
    }
}

// Segment boundaries are byte offsets, not provider token boundaries. Only
// merge within the same item/part and never bridge a gap from another stream.
fn append_segment(ranges: &mut Value, start: usize, length: usize) {
    let ranges = ranges
        .as_array_mut()
        .expect("decoder creates the range list");
    if let Some(last) = ranges.last_mut() {
        let offset = last[0].as_u64().unwrap();
        let size = last[1].as_u64().unwrap();
        if offset.checked_add(size) == Some(start as u64) {
            last[1] = Value::from(size + length as u64);
            return;
        }
    }
    ranges.push(json!([start, length]));
}

// Validate each original UTF-8 boundary before merging. A malformed pair must
// never become valid merely because its neighbour fills the rest of a scalar.
fn compact_segments(array: Option<&mut Value>, text: &str, named: bool) {
    let Some(ranges) = array.and_then(Value::as_array_mut) else {
        return;
    };
    if ranges.len() < 2 {
        return;
    }
    let bounds = |v: &Value| -> Option<(usize, usize)> {
        let (start, size) = if named {
            if v.as_object()?.len() != 2 {
                return None;
            }
            (v.get("offset")?, v.get("length")?)
        } else {
            let [start, size] = v.as_array()?.as_slice() else {
                return None;
            };
            (start, size)
        };
        let start = usize::try_from(start.as_u64()?).ok()?;
        let end = start.checked_add(usize::try_from(size.as_u64()?).ok()?)?;
        text.get(start..end)?;
        Some((start, end))
    };
    if !ranges.iter().all(|v| bounds(v).is_some()) {
        return;
    }
    let (mut base, mut end) = bounds(&ranges[0]).unwrap();
    let mut tail = 0;
    for i in 1..ranges.len() {
        let (start, next) = bounds(&ranges[i]).unwrap();
        if start == end {
            let previous = &mut ranges[tail];
            let size = if named {
                &mut previous["length"]
            } else {
                &mut previous[1]
            };
            *size = Value::from(next - base);
        } else {
            tail += 1;
            ranges.swap(tail, i);
            base = start;
        }
        end = next;
    }
    ranges.truncate(tail + 1);
    ranges.shrink_to_fit();
}

// This is an owned projection only. The immutable page, Lua values and WebSocket
// exports retain the exact original extension. Replay still verifies its source.
pub(crate) fn compact_input(message: &mut InferenceMessage) {
    let InferenceMessage::Assistant {
        extension: Some(ext),
        ..
    } = message
    else {
        return;
    };
    if ext.get("version").and_then(Value::as_u64) != Some(1)
        || !["scope", "prefix", "model", "provider"]
            .iter()
            .all(|k| ext.get(*k).is_some_and(Value::is_string))
    {
        return;
    }
    let api = match ext.get("api").and_then(Value::as_str) {
        Some("responses") => ApiFormat::Responses,
        Some("messages") => ApiFormat::Messages,
        Some("converse") => ApiFormat::Converse,
        Some("pi_messages") => ApiFormat::PiMessages,
        _ => return,
    };
    let guard = message_guard(message);
    let InferenceMessage::Assistant {
        extension: Some(ext),
        content,
        reasoning,
        ..
    } = message
    else {
        return;
    };
    if ext.get("guard") != Some(&guard) {
        return;
    }
    let content = content.as_deref().unwrap_or_default();
    let reasoning = reasoning.as_deref().unwrap_or_default();
    if api == ApiFormat::PiMessages {
        if let Some(blocks) = ext.get_mut("blocks").and_then(Value::as_array_mut) {
            for block in blocks {
                let text = match block.get("kind").and_then(Value::as_str) {
                    Some("text") => content,
                    Some("thinking") => reasoning,
                    _ => continue,
                };
                compact_segments(block.get_mut("segments"), text, true);
            }
        }
        return;
    }
    let Some(items) = ext.get_mut("items").and_then(Value::as_array_mut) else {
        return;
    };
    for item in items {
        compact_segments(item.get_mut("content_segments"), content, false);
        compact_segments(item.get_mut("reasoning_segments"), reasoning, false);
        if api == ApiFormat::Responses {
            for (key, text) in [
                ("content_parts", content),
                ("summary_parts", reasoning),
                ("reasoning_parts", reasoning),
            ] {
                if let Some(parts) = item.get_mut(key).and_then(Value::as_object_mut) {
                    for part in parts.values_mut() {
                        compact_segments(part.get_mut("segments"), text, false);
                    }
                }
            }
        }
    }
}

// Count encoded bytes without allocating an equally large scratch buffer.
fn check_metadata(value: &impl Serialize) -> Result<()> {
    struct Budget(usize);
    impl std::io::Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            if self.0 > MAX_MESSAGE_BYTES {
                return Err(std::io::Error::other("metadata limit"));
            }
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut budget = Budget(0);
    serde_json::to_writer(&mut budget, value).map_err(|_| {
        if budget.0 > MAX_MESSAGE_BYTES {
            InferenceError::new(
                InferenceErrorKind::ResponseTooLarge,
                "native replay metadata exceeds budget",
            )
        } else {
            decode("invalid native replay metadata")
        }
    })
}

struct NativeCapture {
    source: ReplaySource,
    diagnostics: SharedDecoderDiagnostics,
    items: BTreeMap<usize, Value>,
    content_bytes: usize,
    reasoning_bytes: usize,
    content_hash: Sha256,
    reasoning_hash: Sha256,
    chat_reasoning: String,
    calls: BTreeMap<usize, (String, String, String)>,
    codex_end_turn: Option<bool>,
}
impl NativeCapture {
    fn new(source: ReplaySource, diagnostics: SharedDecoderDiagnostics) -> Self {
        Self {
            source,
            diagnostics,
            items: BTreeMap::new(),
            content_bytes: 0,
            reasoning_bytes: 0,
            content_hash: Sha256::new(),
            reasoning_hash: Sha256::new(),
            chat_reasoning: String::new(),
            calls: BTreeMap::new(),
            codex_end_turn: None,
        }
    }
    fn observe(&mut self, kind: &str, value: &mut Value) -> Result<bool> {
        if self.source.provider == "openai-codex"
            && self.source.api == ApiFormat::Responses
            && matches!(kind, "response.completed" | "response.incomplete")
        {
            self.codex_end_turn = value["response"]
                .get("end_turn")
                .map(|value| {
                    value
                        .as_bool()
                        .ok_or_else(|| decode("invalid Codex end_turn"))
                })
                .transpose()?;
        }
        if matches!(
            self.source.provider.as_str(),
            "openai" | "azure" | "openai-codex"
        ) && self.source.api == ApiFormat::Responses
            && OpenAi::<ResponsesRequest>::consume_event(kind, value)?
        {
            return Ok(true);
        }
        match self.source.api {
            ApiFormat::Responses => match kind {
                "response.output_item.added" => {
                    let index = event_index(value, "output_index")?;
                    let item = &value["item"];
                    if !supported_response_item(event_string(item, "type")?) {
                        return Ok(false);
                    }
                    validate_native_fields(item, &self.diagnostics)?;
                    let mut native = json!({"type":item["type"],"content_segments":[],"reasoning_segments":[],"content_parts":{},"summary_parts":{},"reasoning_parts":{}});
                    copy_supported_native_fields(
                        item,
                        &mut native,
                        &[
                            "id",
                            "status",
                            "phase",
                            "call_id",
                            "name",
                            "encrypted_content",
                        ],
                    );
                    self.items.insert(index, native);
                }
                "response.output_text.delta"
                | "response.refusal.delta"
                | "response.reasoning_summary_text.delta"
                | "response.reasoning_text.delta" => {
                    let index = event_index(value, "output_index")?;
                    let text = event_string(value, "delta")?;
                    let reasoning = kind.contains("reasoning");
                    if let Some(item) = self.items.get_mut(&index) {
                        let (field, offset) = if reasoning {
                            ("reasoning_segments", &mut self.reasoning_bytes)
                        } else {
                            ("content_segments", &mut self.content_bytes)
                        };
                        append_segment(&mut item[field], *offset, text.len());
                        let (parts, part_index, part_type) = match kind {
                            "response.output_text.delta" => {
                                ("content_parts", value.get("content_index"), "output_text")
                            }
                            "response.refusal.delta" => {
                                ("content_parts", value.get("content_index"), "refusal")
                            }
                            "response.reasoning_summary_text.delta" => {
                                ("summary_parts", value.get("summary_index"), "summary_text")
                            }
                            _ => (
                                "reasoning_parts",
                                value.get("content_index"),
                                "reasoning_text",
                            ),
                        };
                        let part_index = match part_index {
                            Some(value) => value
                                .as_u64()
                                .filter(|index| *index < 256)
                                .ok_or_else(|| decode("invalid native content part index"))?,
                            None => 0,
                        };
                        let part = item[parts]
                            .as_object_mut()
                            .unwrap()
                            .entry(part_index.to_string())
                            .or_insert_with(|| json!({"type":part_type,"segments":[]}));
                        if part["type"] != part_type {
                            return Err(decode("native content part changed type"));
                        }
                        append_segment(&mut part["segments"], *offset, text.len());
                        *offset += text.len();
                        if kind == "response.refusal.delta" {
                            item["refusal"] = json!(true);
                        }
                        if reasoning {
                            item["reasoning_kind"] =
                                json!(if kind == "response.reasoning_text.delta" {
                                    "reasoning_text"
                                } else {
                                    "summary_text"
                                });
                        }
                    }
                }
                "response.output_item.done" => {
                    if !supported_response_item(event_string(&value["item"], "type")?) {
                        return Ok(false);
                    }
                    validate_native_fields(&value["item"], &self.diagnostics)?;
                    if let Some(item) = self.items.get_mut(&event_index(value, "output_index")?) {
                        copy_supported_native_fields(
                            &value["item"],
                            item,
                            &[
                                "id",
                                "status",
                                "phase",
                                "call_id",
                                "name",
                                "encrypted_content",
                            ],
                        );
                    }
                }
                "response.completed" | "response.incomplete" => {
                    if let Some(output) = value["response"]["output"].as_array() {
                        for (index, item) in output.iter().enumerate() {
                            if !supported_response_item(event_string(item, "type")?) {
                                continue;
                            }
                            validate_native_fields(item, &self.diagnostics)?;
                            if let Some(native) = self.items.get_mut(&index) {
                                copy_supported_native_fields(
                                    item,
                                    native,
                                    &[
                                        "id",
                                        "status",
                                        "phase",
                                        "call_id",
                                        "name",
                                        "encrypted_content",
                                    ],
                                );
                            }
                        }
                    }
                }
                _ => (),
            },
            ApiFormat::Messages => match kind {
                "content_block_start" => {
                    let index = event_index(value, "index")?;
                    let block = &value["content_block"];
                    if !supported_messages_block(event_string(block, "type")?) {
                        return Ok(false);
                    }
                    validate_native_fields(block, &self.diagnostics)?;
                    let mut native =
                        json!({"type":block["type"],"content_segments":[],"reasoning_segments":[]});
                    copy_supported_native_fields(
                        block,
                        &mut native,
                        &["signature", "data", "id", "name"],
                    );
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        native["content_segments"] = json!([[self.content_bytes, text.len()]]);
                        self.content_bytes += text.len();
                    }
                    if let Some(text) = block.get("thinking").and_then(Value::as_str) {
                        native["reasoning_segments"] = json!([[self.reasoning_bytes, text.len()]]);
                        self.reasoning_bytes += text.len();
                    }
                    self.items.insert(index, native);
                }
                "content_block_delta" => {
                    if let Some(item) = self.items.get_mut(&event_index(value, "index")?) {
                        let delta = &value["delta"];
                        if !matches!(
                            event_string(delta, "type")?,
                            "text_delta"
                                | "thinking_delta"
                                | "signature_delta"
                                | "input_json_delta"
                        ) {
                            return Ok(false);
                        }
                        validate_native_fields(delta, &self.diagnostics)?;
                        if let Some(signature) = delta.get("signature").and_then(Value::as_str) {
                            match &mut item["signature"] {
                                Value::String(combined) => combined.push_str(signature),
                                slot => *slot = Value::from(signature),
                            }
                        }
                        let text = delta
                            .get("text")
                            .and_then(Value::as_str)
                            .map(|s| (s, false))
                            .or_else(|| {
                                delta
                                    .get("thinking")
                                    .and_then(Value::as_str)
                                    .map(|s| (s, true))
                            });
                        if let Some((text, reasoning)) = text {
                            let (field, offset) = if reasoning {
                                ("reasoning_segments", &mut self.reasoning_bytes)
                            } else {
                                ("content_segments", &mut self.content_bytes)
                            };
                            append_segment(&mut item[field], *offset, text.len());
                            *offset += text.len();
                        }
                    }
                }
                _ => (),
            },
            ApiFormat::ChatCompletions => self.observe_chat(value)?,
            ApiFormat::GenerateContent | ApiFormat::Converse | ApiFormat::PiMessages => {
                return Err(decode("native decoder does not support this API format"));
            }
        }
        check_metadata(&self.items)?;
        Ok(false)
    }
    fn observe_chat(&mut self, value: &mut Value) -> Result<()> {
        let Some(choices) = value.get_mut("choices").and_then(Value::as_array_mut) else {
            return Ok(());
        };
        for choice in choices {
            let delta = if choice.get("delta").is_some() {
                &mut choice["delta"]
            } else {
                &mut choice["message"]
            };
            let Some(delta) = delta.as_object_mut() else {
                continue;
            };
            let (field, original) =
                selected_chat_reasoning(delta)?.unwrap_or(("reasoning_content", ""));
            let original = original.to_owned();
            self.chat_reasoning.push_str(&original);
            if self.chat_reasoning.len() > MAX_MESSAGE_BYTES {
                return Err(InferenceError::new(
                    InferenceErrorKind::ResponseTooLarge,
                    "native reasoning exceeds budget",
                ));
            }
            if !original.is_empty() {
                let item = self
                    .items
                    .entry(0)
                    .or_insert_with(|| json!({"type":"chat","reasoning_field":field,"details":[]}));
                item["reasoning_field"] = json!(field);
            }
            if !original.is_empty() {
                delta.insert("reasoning_content".into(), json!(original));
                delta.remove("reasoning");
                delta.remove("reasoning_text");
            }
            if let Some(opaque) = delta
                .remove("reasoning_opaque")
                .filter(|value| !value.is_null())
            {
                if !opaque.is_string() {
                    return Err(decode("invalid opaque reasoning"));
                }
                let item = self
                    .items
                    .entry(0)
                    .or_insert_with(|| json!({"type":"chat","reasoning_field":field,"details":[]}));
                item["reasoning_opaque"] = opaque;
            }
            if let Some(details) = delta
                .remove("reasoning_details")
                .filter(|value| !value.is_null())
            {
                for detail in details
                    .as_array()
                    .ok_or_else(|| decode("invalid reasoning details"))?
                {
                    let kind = event_string(detail, "type")?;
                    if !matches!(
                        kind,
                        "reasoning.text" | "reasoning.summary" | "reasoning.encrypted"
                    ) {
                        let name = protocol_diagnostic_name(kind);
                        report_provider_diagnostic(&self.diagnostics, format!("chat.reasoning_detail:{name}"), format!("unconverted Chat reasoning detail type={name}; continuing supported output"));
                        continue;
                    }
                    let mut native = json!({"type":kind});
                    for field in ["id", "format", "signature"] {
                        if let Some(value) = detail.get(field).filter(|value| !value.is_null()) {
                            if !value.is_string() {
                                return Err(decode("invalid reasoning detail string field"));
                            }
                            native[field] = value.clone();
                        }
                    }
                    if let Some(index) = detail.get("index").filter(|value| !value.is_null()) {
                        if !index.is_u64() {
                            return Err(decode("invalid reasoning detail index"));
                        }
                        native["index"] = index.clone();
                    }
                    match kind {
                        "reasoning.text" | "reasoning.summary" => {
                            let field = if kind == "reasoning.text" {
                                "text"
                            } else {
                                "summary"
                            };
                            let text = match detail.get(field).filter(|value| !value.is_null()) {
                                Some(value) => value
                                    .as_str()
                                    .ok_or_else(|| decode("invalid reasoning detail text"))?,
                                None if kind == "reasoning.text"
                                    && detail["signature"]
                                        .as_str()
                                        .is_some_and(|signature| !signature.is_empty()) =>
                                {
                                    ""
                                }
                                None => return Err(decode("missing reasoning detail text")),
                            };
                            native["_text"] = json!(text);
                        }
                        "reasoning.encrypted" => {
                            native["data"] = json!(event_string(detail, "data")?);
                        }
                        _ => return Err(decode("unsupported reasoning detail type")),
                    }
                    let item = self.items.entry(0).or_insert_with(
                        || json!({"type":"chat","reasoning_field":field,"details":[]}),
                    );
                    let saved = item["details"].as_array_mut().unwrap();
                    let merge = saved.last_mut().filter(|last| {
                        kind != "reasoning.encrypted"
                            && last["type"] == kind
                            && (last.get("index").is_none()
                                || native.get("index").is_none()
                                || last["index"] == native["index"])
                    });
                    if let Some(last) = merge {
                        if let Value::String(text) = &mut last["_text"] {
                            text.push_str(native["_text"].as_str().unwrap_or(""));
                        }
                        for field in ["id", "format", "index", "signature"] {
                            if last.get(field).is_none_or(Value::is_null) {
                                if let Some(value) = native.get(field) {
                                    last[field] = value.clone();
                                }
                            }
                        }
                    } else {
                        saved.push(native);
                    }
                }
            }
        }
        Ok(())
    }
    fn finish_chat_details(&mut self) -> Result<Vec<ProviderFragment>> {
        let mut fragments = Vec::new();
        if let Some(details) = self
            .items
            .get_mut(&0)
            .and_then(|item| item.get_mut("details"))
            .and_then(Value::as_array_mut)
        {
            for detail in details {
                if let Some(text) = detail.as_object_mut().unwrap().remove("_text") {
                    let text = text
                        .as_str()
                        .ok_or_else(|| decode("invalid pending reasoning detail"))?;
                    let offset = if let Some(offset) = self.chat_reasoning.find(text) {
                        offset
                    } else {
                        let offset = self.chat_reasoning.len();
                        self.chat_reasoning.push_str(text);
                        self.reasoning_hash.update(text.as_bytes());
                        fragments.push(ProviderFragment::Reasoning(text.into()));
                        offset
                    };
                    detail["segments"] = json!([[offset, text.len()]]);
                }
            }
        }
        if self.chat_reasoning.len() > MAX_MESSAGE_BYTES {
            return Err(InferenceError::new(
                InferenceErrorKind::ResponseTooLarge,
                "native reasoning exceeds budget",
            ));
        }
        Ok(fragments)
    }
    fn accept(&mut self, fragments: Vec<ProviderFragment>) -> Result<Vec<ProviderFragment>> {
        let mut output = Vec::with_capacity(fragments.len() + 1);
        for fragment in fragments {
            match &fragment {
                ProviderFragment::Content(text) => self.content_hash.update(text.as_bytes()),
                ProviderFragment::Reasoning(text) => self.reasoning_hash.update(text.as_bytes()),
                ProviderFragment::ToolCallDelta {
                    index,
                    id,
                    name,
                    arguments,
                } => {
                    let entry = self
                        .calls
                        .entry(*index)
                        .or_insert_with(|| (String::new(), String::new(), String::new()));
                    if let Some(id) = id {
                        entry.0 = id.clone();
                    }
                    if let Some(name) = name {
                        entry.1 = name.clone();
                    }
                    entry.2.push_str(arguments);
                    if entry.2.len() > MAX_MESSAGE_BYTES {
                        return Err(InferenceError::new(
                            InferenceErrorKind::ResponseTooLarge,
                            "native tool arguments exceed budget",
                        ));
                    }
                }
                ProviderFragment::Finished(_) => {
                    if self.source.api == ApiFormat::ChatCompletions {
                        output.extend(self.finish_chat_details()?);
                    }
                    let guard = json!({"content":format!("{:x}",self.content_hash.clone().finalize()),"reasoning":format!("{:x}",self.reasoning_hash.clone().finalize()),"calls":self.calls.values().map(|(id,name,arguments)|json!({"id":id,"name":name,"arguments":text_hash(&serde_json::from_str::<Value>(arguments).map(|value|value.to_string()).unwrap_or_else(|_|arguments.clone()))})).collect::<Vec<_>>()});
                    let mut extension = self.source.envelope(
                        guard,
                        std::mem::take(&mut self.items).into_values().collect(),
                    );
                    if let Some(end_turn) = self.codex_end_turn {
                        extension.insert("end_turn".into(), json!(end_turn));
                    }
                    check_metadata(&extension)?;
                    output.push(ProviderFragment::Extension(extension));
                }
                _ => (),
            }
            output.push(fragment);
        }
        Ok(output)
    }
}
#[cfg(test)]
mod range_tests {
    use super::*;
    #[test]
    fn projected_ranges_preserve_gaps_utf8_and_invalid_boundaries() {
        let mut bad = json!([[0, 1], [1, 2]]);
        compact_segments(Some(&mut bad), "字", false);
        assert_eq!(bad, json!([[0, 1], [1, 2]]));
        let mut named = json!([{"offset":0,"length":3},{"offset":3,"length":1}]);
        compact_segments(Some(&mut named), "字a", true);
        assert_eq!(named, json!([{"offset":0,"length":4}]));
        let mut msg = InferenceMessage::Assistant {
            reasoning: Some("字abc".into()),
            content: None,
            tool_calls: vec![],
            extension: None,
        };
        let source = ReplaySource {
            provider: "openai".into(),
            api: ApiFormat::Responses,
            model: "m".into(),
            scope: "s".into(),
            prefix: "p".into(),
        };
        let item = json!({"type":"reasoning","reasoning_segments":[[0,3],[3,1],[5,1]],"summary_parts":{"0":{"type":"summary_text","segments":[[0,3],[3,1],[5,1]]}},"other":[[0,3],[3,1]]});
        let ext = source.envelope(message_guard(&msg), vec![item.clone()]);
        if let InferenceMessage::Assistant { extension, .. } = &mut msg {
            *extension = Some(ext);
        }
        compact_input(&mut msg);
        let InferenceMessage::Assistant {
            extension: Some(ext),
            ..
        } = &msg
        else {
            panic!()
        };
        let reduced = &ext["items"][0];
        assert_eq!(reduced["other"], item["other"]);
        assert_eq!(reduced["reasoning_segments"], json!([[0, 4], [5, 1]]));
        assert_eq!(
            replay_parts(reduced, "summary_parts", "字abc"),
            replay_parts(&item, "summary_parts", "字abc")
        );
        assert!(source.matches(ext, &message_guard(&msg)));
    }
    #[test]
    fn responses_fragmentation_does_not_scale_the_layout() {
        let mut d = NativeDecoder::new(
            ApiFormat::Responses,
            "openai",
            "model",
            String::new(),
            String::new(),
        );
        let c = &mut d.capture;
        c.observe(
            "response.output_item.added",
            &mut json!({"output_index":0,"item":{"type":"message"}}),
        )
        .unwrap();
        for (index, count) in [(0, 4096), (1, 1), (0, 1)] {
            let mut frame = json!({"output_index":0,"content_index":index,"delta":"字"});
            for _ in 0..count {
                c.observe("response.output_text.delta", &mut frame).unwrap();
            }
        }
        let item = &c.items[&0];
        assert_eq!(item["content_segments"], json!([[0, 12294]]));
        assert_eq!(
            item["content_parts"]["0"]["segments"],
            json!([[0, 12288], [12291, 3]])
        );
        let text = "字".repeat(4098);
        let parts = replay_parts(item, "content_parts", &text).unwrap();
        assert_eq!(parts[0]["text"], "字".repeat(4097));
        assert_eq!(parts[1]["text"], "字");
    }
    #[test]
    fn metadata_budget_counts_escaped_json() {
        let text = "\n".repeat((MAX_MESSAGE_BYTES - 2) / 2);
        check_metadata(&text).unwrap();
        assert_eq!(
            check_metadata(&(text + "x")).unwrap_err().kind,
            InferenceErrorKind::ResponseTooLarge
        );
    }
}

fn validate_native_fields(source: &Value, diagnostics: &SharedDecoderDiagnostics) -> Result<()> {
    if !source.is_object() {
        return Err(decode("invalid native content item"));
    }
    for key in [
        "id",
        "status",
        "phase",
        "call_id",
        "name",
        "encrypted_content",
        "signature",
        "data",
    ] {
        if source
            .get(key)
            .is_some_and(|value| !value.is_null() && !value.is_string())
        {
            return Err(decode("invalid native string metadata"));
        }
    }
    for (field, supported) in [
        ("phase", &["commentary", "final_answer"][..]),
        ("status", &["in_progress", "completed", "incomplete"][..]),
    ] {
        if let Some(value) = source
            .get(field)
            .and_then(Value::as_str)
            .filter(|value| !supported.contains(value))
        {
            report_provider_diagnostic(diagnostics, format!("native.{field}"), format!("unconverted provider metadata: {field}=unknown string(bytes={}); omitted from native history metadata; continuing supported output", value.len()));
        }
    }
    Ok(())
}
fn copy_supported_native_fields(source: &Value, target: &mut Value, fields: &[&str]) {
    copy_native_fields(source, target, fields);
    for (field, supported) in [
        ("phase", &["commentary", "final_answer"][..]),
        ("status", &["in_progress", "completed", "incomplete"][..]),
    ] {
        if source
            .get(field)
            .and_then(Value::as_str)
            .is_some_and(|value| !supported.contains(&value))
        {
            target.as_object_mut().unwrap().remove(field);
        }
    }
}

fn copy_native_fields(source: &Value, target: &mut Value, fields: &[&str]) {
    for field in fields {
        if let Some(value) = source.get(*field).filter(|value| !value.is_null()) {
            target[*field] = value.clone();
        }
    }
}
fn replay_text(item: &Value, key: &str, text: &str) -> Option<String> {
    let mut combined = String::new();
    for segment in item[key].as_array()? {
        let offset = usize::try_from(segment[0].as_u64()?).ok()?;
        let length = usize::try_from(segment[1].as_u64()?).ok()?;
        combined.push_str(text.get(offset..offset.checked_add(length)?)?);
    }
    Some(combined)
}

pub(crate) enum ProviderDecoder {
    Google(crate::google::GoogleDecoder),
    Vertex(crate::google::GoogleDecoder),
    Bedrock(crate::bedrock::BedrockDecoder),
    Pi(crate::pi::PiDecoder),
    Mistral(crate::mistral::MistralDecoder),
    AzureResponses(NativeDecoder),
    CodexResponses(NativeDecoder),
    OpenAiResponses(NativeDecoder),
    OpenAiChat(NativeDecoder),
    DeepSeekChat(NativeDecoder),
    DeepSeekResponses(NativeDecoder),
    DeepSeekMessages(NativeDecoder),
    OpenRouterChat(NativeDecoder),
    AnthropicMessages(NativeDecoder),
    OpenRouterResponses(NativeDecoder),
    OpenRouterMessages(NativeDecoder),
}

impl ProviderDecoder {
    pub(crate) fn diagnostics(&self) -> SharedDecoderDiagnostics {
        match self {
            Self::Google(decoder) | Self::Vertex(decoder) => decoder.diagnostics.clone(),
            Self::Bedrock(decoder) => decoder.diagnostics.clone(),
            Self::Pi(decoder) => decoder.diagnostics.clone(),
            Self::Mistral(decoder) => decoder.diagnostics.clone(),
            Self::AzureResponses(decoder)
            | Self::CodexResponses(decoder)
            | Self::OpenAiResponses(decoder)
            | Self::AnthropicMessages(decoder)
            | Self::OpenRouterResponses(decoder)
            | Self::OpenRouterMessages(decoder)
            | Self::OpenAiChat(decoder)
            | Self::DeepSeekChat(decoder)
            | Self::OpenRouterChat(decoder)
            | Self::DeepSeekResponses(decoder)
            | Self::DeepSeekMessages(decoder) => decoder.decoder.diagnostics.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn format(&self) -> ApiFormat {
        match self {
            Self::Google(_) | Self::Vertex(_) => ApiFormat::GenerateContent,
            Self::Bedrock(_) => ApiFormat::Converse,
            Self::Pi(_) => ApiFormat::PiMessages,
            Self::Mistral(_) => ApiFormat::ChatCompletions,
            Self::AzureResponses(decoder)
            | Self::CodexResponses(decoder)
            | Self::OpenAiResponses(decoder)
            | Self::AnthropicMessages(decoder)
            | Self::OpenRouterResponses(decoder)
            | Self::OpenRouterMessages(decoder)
            | Self::OpenAiChat(decoder)
            | Self::DeepSeekChat(decoder)
            | Self::OpenRouterChat(decoder)
            | Self::DeepSeekResponses(decoder)
            | Self::DeepSeekMessages(decoder) => decoder.decoder.format,
        }
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>> {
        match self {
            Self::Google(decoder) | Self::Vertex(decoder) => decoder.push(chunk),
            Self::Bedrock(decoder) => decoder.push(chunk),
            Self::Pi(decoder) => decoder.push(chunk),
            Self::Mistral(decoder) => decoder.push(chunk),
            Self::AzureResponses(decoder)
            | Self::CodexResponses(decoder)
            | Self::OpenAiResponses(decoder)
            | Self::AnthropicMessages(decoder)
            | Self::OpenRouterResponses(decoder)
            | Self::OpenRouterMessages(decoder)
            | Self::OpenAiChat(decoder)
            | Self::DeepSeekChat(decoder)
            | Self::OpenRouterChat(decoder)
            | Self::DeepSeekResponses(decoder)
            | Self::DeepSeekMessages(decoder) => decoder.push(chunk),
        }
    }

    pub(crate) fn finish(self) -> Result<Vec<ProviderFragment>> {
        match self {
            Self::Google(decoder) | Self::Vertex(decoder) => decoder.finish(),
            Self::Bedrock(decoder) => decoder.finish(),
            Self::Pi(decoder) => decoder.finish(),
            Self::Mistral(decoder) => decoder.finish(),
            Self::AzureResponses(decoder)
            | Self::CodexResponses(decoder)
            | Self::OpenAiResponses(decoder)
            | Self::AnthropicMessages(decoder)
            | Self::OpenRouterResponses(decoder)
            | Self::OpenRouterMessages(decoder)
            | Self::OpenAiChat(decoder)
            | Self::DeepSeekChat(decoder)
            | Self::OpenRouterChat(decoder)
            | Self::DeepSeekResponses(decoder)
            | Self::DeepSeekMessages(decoder) => decoder.finish(),
        }
    }
}

// Track the prelude independently of the bounded diagnostic event history. Once
// sealed, no number of queued events can make a stream replaceable again.
#[derive(Clone, Copy, PartialEq)]
enum Prelude {
    Created,
    Queued,
    Sealed,
}

struct ResponseStart {
    at: std::time::Instant,
    id: Option<String>,
    status: Option<String>,
    sequence: Option<u64>,
    fingerprint: [u8; 32],
    prelude: Prelude,
    switched: bool,
}

fn empty_response(response: &Value) -> bool {
    response
        .get("output")
        .is_none_or(|v| v.as_array().is_some_and(Vec::is_empty))
        && response["error"].is_null()
        && response["usage"].is_null()
}

impl ResponseStart {
    fn new(event: &Value) -> Self {
        let response = &event["response"];
        let field = |key: &str| {
            response[key]
                .as_str()
                .filter(|s| protocol_diagnostic_name(s) == *s)
                .map(str::to_owned)
        };
        let id = field("id");
        let status = field("status");
        let sequence = event["sequence_number"].as_u64();
        let valid = id.is_some()
            && event.get("response_id").is_none_or(|v| v.as_str() == id.as_deref())
            && empty_response(response)
            && (response.get("status").is_none()
                || matches!(status.as_deref(), Some("queued" | "in_progress")))
            && (event.get("sequence_number").is_none() || sequence.is_some());
        Self {
            at: std::time::Instant::now(),
            id,
            status,
            sequence,
            fingerprint: Sha256::digest(event.to_string().as_bytes()).into(),
            prelude: if valid {
                Prelude::Created
            } else {
                Prelude::Sealed
            },
            switched: false,
        }
    }

    fn observe(&mut self, kind: &str, event: &Value) -> Result<()> {
        if self.prelude == Prelude::Sealed && !self.switched {
            return Ok(());
        }
        let response = &event["response"];
        let consistent = [response.get("id"), event.get("response_id")]
            .into_iter()
            .flatten()
            .all(|id| id.as_str() == self.id.as_deref());
        if self.switched && !consistent {
            return Err(decode("Responses identity changed after queued handoff"));
        }
        if self.prelude == Prelude::Sealed {
            return Ok(());
        }
        self.prelude = match kind {
            "response.queued"
                if consistent
                    && event.get("response").is_none_or(Value::is_object)
                    && empty_response(response)
                    && (response.get("status").is_none() || response["status"] == "queued") =>
            {
                Prelude::Queued
            }
            // Unindexed keepalives only. Never treat item-bound audio as padding.
            "response.audio.delta"
                if self.prelude == Prelude::Queued
                    && consistent
                    && event["delta"].is_string()
                    && event.as_object().is_some_and(|obj| {
                        obj.keys()
                            .all(|k| matches!(k.as_str(), "type" | "delta" | "sequence_number"))
                    }) =>
            {
                Prelude::Queued
            }
            _ => Prelude::Sealed,
        };
        Ok(())
    }

    fn describe(&self) -> String {
        format!(
            "id={},status={},sequence_number={}",
            self.id.as_deref().unwrap_or("<missing/invalid>"),
            self.status.as_deref().unwrap_or("<missing/invalid>"),
            self.sequence
                .map_or_else(|| "absent".into(), |n| n.to_string())
        )
    }
}

pub(crate) struct FormatDecoder {
    pub format: ApiFormat,
    codex_events: bool,
    recent_response_events: VecDeque<String>,
    response_start: Option<ResponseStart>,
    diagnostics: SharedDecoderDiagnostics,
    pub buffer: Vec<u8>,
    pub data: Vec<u8>,
    pub event: String,
    pub bytes: usize,
    pub started: bool,
    pub terminal: bool,
    pub reason: Option<InferenceStopReason>,
    pub blocks: BTreeMap<usize, BlockState>,
    pub usage: InferenceUsage,
    pub refused: bool,
}

#[derive(Default)]
pub(crate) struct BlockState {
    pub kind: String,
    pub id: String,
    pub name: String,
    pub closed: bool,
    pub text: Sha256,
    pub reasoning: Sha256,
    pub arguments: Sha256,
    pub has_arguments: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelRouteDocument {
    pub models: Vec<ModelRouteConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ModelRouteConfig {
    pub id: String,
    pub model: String,
    pub provider: Vendor,
    pub api_type: ApiFormat,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    pub provider_config: Option<Value>,
    pub context_window: Option<String>,
    pub thinking: Option<String>,
    pub reasoning_effort: Option<String>,
}

pub(crate) struct ProviderRouteInput<'a> {
    pub base_url: &'a Url,
    pub api_key: &'a str,
    pub provider_config: Option<&'a Value>,
    pub thinking: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
}

pub(crate) struct ProviderHttpRequest {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
    pub decoder: ProviderDecoder,
}
impl ProviderHttpRequest {
    pub(crate) fn new(
        method: Method,
        url: Url,
        headers: HeaderMap,
        body: Vec<u8>,
        decoder: ProviderDecoder,
    ) -> Self {
        Self {
            method,
            url,
            headers,
            body,
            decoder,
        }
    }
}

pub(crate) fn invalid(message: &'static str) -> InferenceError {
    InferenceError::new(InferenceErrorKind::InvalidParameters, message)
}
pub(crate) fn decode(message: &'static str) -> InferenceError {
    InferenceError::new(InferenceErrorKind::ResponseInvalid, message)
}
pub(crate) fn incomplete(message: &'static str) -> InferenceError {
    InferenceError::new(InferenceErrorKind::ResponseIncomplete, message)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ApiFormat {
    ChatCompletions,
    Messages,
    Responses,
    GenerateContent,
    Converse,
    PiMessages,
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum ApiRequest {
    ChatCompletions(ChatCompletionsRequest),
    Messages(MessagesRequest),
    Responses(ResponsesRequest),
    GenerateContent(crate::google::GoogleGenerateContentRequest),
    Converse(crate::bedrock::ConverseRequest),
    PiMessages(crate::pi::PiMessagesRequest),
}

impl ApiFormat {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ChatCompletions => "chat_completions",
            Self::Messages => "messages",
            Self::Responses => "responses",
            Self::GenerateContent => "generate_content",
            Self::Converse => "converse",
            Self::PiMessages => "pi_messages",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ApiMessage<T> {
    #[serde(flatten)]
    pub message: T,
    #[serde(skip)]
    pub extension: Option<Arc<serde_json::Map<String, Value>>>,
    #[serde(skip)]
    pub(crate) source_index: usize,
    #[serde(skip)]
    pub(crate) source_guard: Option<Value>,
    #[serde(skip)]
    pub(crate) source_prefix: String,
    #[serde(skip)]
    pub(crate) source_reasoning: Option<String>,
    #[serde(skip)]
    pub(crate) source_failed: bool,
}
impl<T> ApiMessage<T> {
    fn new(message: T, extension: Option<Arc<serde_json::Map<String, Value>>>) -> Self {
        Self {
            message,
            extension,
            source_index: 0,
            source_guard: None,
            source_prefix: String::new(),
            source_reasoning: None,
            source_failed: false,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ChatCompletionsRequest {
    #[serde(skip)]
    pub(crate) session_identity: String,
    #[serde(skip)]
    pub(crate) replay_prefix: String,
    #[serde(skip)]
    #[allow(dead_code)]
    // Carried to concrete processors for opaque vendor use, never emitted as an API field.
    pub(crate) session_extension: Option<String>,
    pub(crate) model: String,
    pub(crate) messages: Vec<ApiMessage<ChatMessage>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) tools: Vec<Value>,
    pub(crate) stream: bool,
    pub(crate) stream_options: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) top_p: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) stop: Vec<String>,
}

fn serialize_messages<S: serde::Serializer>(
    messages: &[ApiMessage<MessagesMessage>],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    let mut output: Vec<Value> = Vec::new();
    for item in messages {
        let value = serde_json::to_value(&item.message).map_err(serde::ser::Error::custom)?;
        if let Some(previous) = output
            .last_mut()
            .filter(|previous| previous["role"] == value["role"])
        {
            let content = value["content"]
                .as_array()
                .ok_or_else(|| serde::ser::Error::custom("invalid Messages content"))?;
            previous["content"]
                .as_array_mut()
                .ok_or_else(|| serde::ser::Error::custom("invalid Messages content"))?
                .extend(content.iter().cloned());
        } else {
            output.push(value);
        }
    }
    output.serialize(serializer)
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct MessagesRequest {
    #[serde(skip)]
    pub(crate) session_identity: String,
    #[serde(skip)]
    replay_prefix: String,
    #[serde(skip)]
    #[allow(dead_code)]
    // Carried to concrete processors for opaque vendor use, never emitted as an API field.
    pub(crate) session_extension: Option<String>,
    pub(crate) model: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) system: Vec<ApiMessage<Value>>,
    #[serde(serialize_with = "serialize_messages")]
    pub(crate) messages: Vec<ApiMessage<MessagesMessage>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) tools: Vec<Value>,
    pub(crate) stream: bool,
    pub(crate) max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) top_p: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) stop_sequences: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ResponsesRequest {
    #[serde(skip)]
    pub(crate) session_identity: String,
    #[serde(skip)]
    pub(crate) replay_prefix: String,
    #[serde(skip)]
    #[allow(dead_code)]
    // Carried to concrete processors for opaque vendor use, never emitted as an API field.
    pub(crate) session_extension: Option<String>,
    pub(crate) model: String,
    #[serde(skip)]
    pub(crate) input: Vec<ApiMessage<ResponsesInput>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) tools: Vec<Value>,
    pub(crate) stream: bool,
    pub(crate) store: bool,
    pub(crate) include: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) top_p: Option<f32>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum ChatMessage {
    Assistant(ChatAssistant),
    Other(Value),
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ChatAssistant {
    role: &'static str,
    pub(crate) content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_opaque: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reasoning_details: Vec<Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) tool_calls: Vec<Value>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum MessagesMessage {
    Assistant(MessagesAssistant),
    Other(Value),
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct MessagesAssistant {
    role: &'static str,
    content: Vec<Value>,
    #[serde(skip)]
    reasoning: Option<String>,
}
#[derive(Clone, Debug)]
pub(crate) enum ResponsesInput {
    Item(Value),
    ReasoningOnly {
        reasoning: String,
        content: Option<String>,
    },
}
#[derive(Serialize)]
struct ResponsesHttpRequest<'a> {
    #[serde(flatten)]
    request: &'a ResponsesRequest,
    input: Vec<Value>,
}

pub(crate) fn validated_message_sizes(message: &InferenceMessage) -> Result<(usize, usize)> {
    if let InferenceMessage::User { data, .. } | InferenceMessage::Tool { data, .. } = message {
        validate_media(data)?;
    }
    let encoded = serde_json::to_vec(message)
        .map_err(|_| invalid("invalid message"))?
        .len();
    let text = match message {
        InferenceMessage::User { content, data, .. } if !data.is_empty() => {
            serde_json::to_vec(&InferenceMessage::User {
                content: content.clone(),
                data: vec![],
                extension: None,
            })
            .map_err(|_| invalid("invalid message"))?
            .len()
        }
        InferenceMessage::Tool { data, .. } if !data.is_empty() => {
            let mut text_only = message.clone();
            if let InferenceMessage::Tool { data, .. } = &mut text_only {
                data.clear();
            }
            serde_json::to_vec(&text_only)
                .map_err(|_| invalid("invalid message"))?
                .len()
        }
        _ => encoded,
    };
    Ok((text, encoded))
}

fn user_content(content: String, data: Vec<InferenceMedia>, format: ApiFormat) -> Result<Value> {
    if !matches!(
        format,
        ApiFormat::ChatCompletions | ApiFormat::Messages | ApiFormat::Responses
    ) {
        return Err(invalid(
            "standard content encoder does not support this API format",
        ));
    }
    if data.is_empty() && format != ApiFormat::Messages {
        return Ok(json!(content));
    }
    let mut parts = Vec::new();
    if !content.is_empty() || data.is_empty() {
        let kind = if format == ApiFormat::Responses {
            "input_text"
        } else {
            "text"
        };
        parts.push(json!({"type":kind,"text":content}));
    }
    for item in data {
        parts.push(media_part(item, format));
    }
    Ok(Value::Array(parts))
}

// Keep media in its original position. A protocol that cannot carry a part must
// not label it as an image, or make the whole saved conversation unusable.
fn media_part(item: InferenceMedia, format: ApiFormat) -> Value {
    let mime = item.media_type.as_str();
    let url = || format!("data:{mime};base64,{}", item.data);
    match (format, mime) {
        (ApiFormat::ChatCompletions, m) if m.starts_with("image/") => {
            json!({"type":"image_url", "image_url":{"url":url()}})
        }
        (ApiFormat::ChatCompletions, m) if m.starts_with("audio/") => {
            let codec = match m {
                "audio/mpeg" => "mp3",
                "audio/mp4" => "m4a",
                _ => &m[6..],
            };
            json!({"type":"input_audio", "input_audio":{"data":item.data,"format":codec}})
        }
        (ApiFormat::ChatCompletions, "application/pdf") => {
            json!({"type":"file","file":{"filename":"attachment.pdf","file_data":url()}})
        }
        (ApiFormat::ChatCompletions, m) if m.starts_with("video/") => {
            json!({"type":"video_url", "video_url":{"url":url()}})
        }
        (ApiFormat::Messages, m) if m.starts_with("image/") || m == "application/pdf" => {
            let kind = if m == "application/pdf" {
                "document"
            } else {
                "image"
            };
            json!({"type":kind,"source":{"type":"base64","media_type":mime,"data":item.data}})
        }
        (ApiFormat::Responses, m) if m.starts_with("image/") => {
            json!({"type":"input_image","image_url":url()})
        }
        (ApiFormat::Responses, m) if m.starts_with("audio/") => {
            json!({"type":"input_audio","audio_url":url()})
        }
        (ApiFormat::Responses, "application/pdf") => {
            json!({"type":"input_file","filename":"attachment.pdf","file_data":url()})
        }
        _ => unavailable_media(mime, format == ApiFormat::Responses),
    }
}

fn unavailable_media(kind: &str, responses: bool) -> Value {
    let text_type = if responses { "input_text" } else { "text" };
    json!({"type":text_type, "text":format!("[Attachment not sent: this route does not support {kind} input.]")})
}

fn selected_chat_reasoning(
    delta: &serde_json::Map<String, Value>,
) -> Result<Option<(&'static str, &str)>> {
    let mut selected = None;
    for field in ["reasoning_content", "reasoning", "reasoning_text"] {
        if let Some(value) = delta.get(field).filter(|value| !value.is_null()) {
            let text = value
                .as_str()
                .ok_or_else(|| decode("invalid Chat reasoning text"))?;
            if selected.is_none() && !text.is_empty() {
                selected = Some((field, text));
            }
        }
    }
    Ok(selected)
}

pub(crate) fn text_hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

pub(crate) fn message_prefixes(
    messages: &[InferenceMessage],
    tools: &[inference_core::InferenceToolDefinition],
) -> (Vec<String>, String) {
    let mut hasher = Sha256::new();
    let tools = serde_json::to_vec(tools).expect("finite validated tools");
    hasher.update((tools.len() as u64).to_be_bytes());
    hasher.update(tools);
    let mut prefixes = Vec::with_capacity(messages.len());
    for message in messages {
        prefixes.push(format!("{:x}", hasher.clone().finalize()));
        // Keep the same JSON Value ordering and null fields as InferenceMessage,
        // without ever materializing the opaque extension.
        let value = match message {
            InferenceMessage::System { content, extension: _ } => {
                json!({"type":"system", "content":content})
            }
            InferenceMessage::User {
                content,
                data,
                extension: _,
            } => {
                json!({"type":"user", "content":content, "data":data})
            }
            InferenceMessage::Assistant {
                reasoning,
                content,
                tool_calls,
                extension: _,
            } => {
                json!({"type":"assistant", "reasoning":reasoning, "content":content, "tool_calls":tool_calls})
            }
            InferenceMessage::Tool {
                call_id,
                content,
                data,
                failed,
                extension: _,
            } => {
                json!({"type":"tool", "call_id":call_id, "content":content, "data":data, "failed":failed})
            }
        };
        let bytes = serde_json::to_vec(&value).expect("finite message");
        hasher.update((bytes.len() as u64).to_be_bytes());
        hasher.update(bytes);
    }
    (prefixes, format!("{:x}", hasher.finalize()))
}

pub(crate) fn message_guard(message: &InferenceMessage) -> Value {
    let (content, reasoning, calls) = match message {
        InferenceMessage::Assistant {content,reasoning,tool_calls,..} => (
            content.as_deref().unwrap_or(""), reasoning.as_deref().unwrap_or(""),
            tool_calls.iter().map(|call|json!({"id":call.id,"name":call.name,"arguments":text_hash(&call.arguments.to_string())})).collect::<Vec<_>>()
        ),
        InferenceMessage::System {content,..} | InferenceMessage::User {content,..} | InferenceMessage::Tool {content,..} => (content.as_str(),"",vec![]),
    };
    json!({"content":text_hash(content),"reasoning":text_hash(reasoning),"calls":calls})
}

fn take_extension(message: &mut InferenceMessage) -> Option<Arc<serde_json::Map<String, Value>>> {
    match message {
        InferenceMessage::System { extension, .. }
        | InferenceMessage::User { extension, .. }
        | InferenceMessage::Assistant { extension, .. }
        | InferenceMessage::Tool { extension, .. } => extension.take().map(Arc::new),
    }
}

fn bind_sources<T>(
    messages: &mut [ApiMessage<T>],
    index: usize,
    guard: Value,
    reasoning: Option<String>,
    prefix: &str,
) {
    for message in messages.iter_mut() {
        message.source_index = index;
    }
    if let Some(first) = messages.first_mut() {
        first.source_guard = Some(guard);
        first.source_prefix = prefix.to_owned();
        first.source_reasoning = reasoning;
    }
}

impl TryFrom<DomainRequest> for ChatCompletionsRequest {
    type Error = InferenceError;
    fn try_from(mut request: DomainRequest) -> Result<Self> {
        normalize(&mut request)?;
        let mut messages = Vec::new();
        let mut pending = HashSet::new();
        let mut media_blocks = Vec::new();
        let (prefixes, replay_prefix) = message_prefixes(&request.messages, &request.tools);
        for (source_index, mut message) in request.messages.into_iter().enumerate() {
            let first = messages.len();
            let guard = message_guard(&message);
            let source_failed = matches!(&message, InferenceMessage::Tool { failed: true, .. });
            let source_reasoning = match &message {
                InferenceMessage::Assistant { reasoning, .. } => reasoning.clone(),
                _ => None,
            };
            let extension = take_extension(&mut message);
            let value = match message {
                InferenceMessage::System { content, .. } => {
                    json!({"role":"system","content":content})
                }
                InferenceMessage::User { content, data, .. } => {
                    json!({"role":"user","content":user_content(content, data, ApiFormat::ChatCompletions)?})
                }
                InferenceMessage::Assistant {
                    reasoning,
                    content,
                    tool_calls,
                    ..
                } => {
                    pending.extend(tool_calls.iter().map(|call| call.id.clone()));
                    messages.push(ApiMessage::new(ChatMessage::Assistant(ChatAssistant {
                        role: "assistant", content, reasoning_content: reasoning, reasoning:None,reasoning_text:None,reasoning_opaque:None,reasoning_details:vec![],
                        tool_calls: tool_calls.into_iter().map(|call|json!({"id":call.id,"type":"function","function":{"name":call.name,"arguments":call.arguments.to_string()}})).collect(),
                    }), extension));
                    bind_sources(
                        &mut messages[first..],
                        source_index,
                        guard,
                        source_reasoning,
                        &prefixes[source_index],
                    );
                    continue;
                }

                InferenceMessage::Tool {
                    call_id,
                    content,
                    data,
                    ..
                } => {
                    pending.remove(&call_id);
                    for item in data {
                        media_blocks
                            .push(json!({"type":"text","text":format!("tool_call_id: {call_id}")}));
                        media_blocks.push(media_part(item, ApiFormat::ChatCompletions));
                    }
                    json!({"role":"tool","tool_call_id":call_id,"content":content})
                }
            };
            messages.push(ApiMessage::new(ChatMessage::Other(value), extension));
            if pending.is_empty() && !media_blocks.is_empty() {
                messages.push(ApiMessage::new(
                    ChatMessage::Other(
                        json!({"role":"user","content":std::mem::take(&mut media_blocks)}),
                    ),
                    None,
                ));
            }
            bind_sources(
                &mut messages[first..],
                source_index,
                guard,
                source_reasoning,
                &prefixes[source_index],
            );
            for message in &mut messages[first..] {
                message.source_failed = source_failed;
            }
        }
        Ok(Self { replay_prefix, session_identity: request.session_identity, session_extension: request.session_extension, model: request.config.model, messages, tools: request.tools.into_iter().map(|tool| json!({"type":"function","function":{"name":tool.name,"description":tool.description,"parameters":tool.input_schema}})).collect(), stream:true, stream_options:json!({"include_usage":true}), temperature:request.config.temperature, max_tokens:request.config.max_output_tokens, top_p:request.config.top_p, stop:request.config.stop })
    }
}

fn merge_message(
    messages: &mut Vec<ApiMessage<MessagesMessage>>,
    role: &str,
    blocks: Vec<Value>,
    extension: Option<Arc<serde_json::Map<String, Value>>>,
) {
    if let Some(last) = messages
        .last_mut()
        .filter(|last| extension.is_none() && last.extension.is_none())
    {
        if let MessagesMessage::Other(value) = &mut last.message {
            if value["role"] == role {
                value["content"].as_array_mut().unwrap().extend(blocks);
                return;
            }
        }
    }
    messages.push(ApiMessage::new(
        MessagesMessage::Other(json!({"role":role,"content":blocks})),
        extension,
    ));
}

impl TryFrom<DomainRequest> for MessagesRequest {
    type Error = InferenceError;
    fn try_from(mut request: DomainRequest) -> Result<Self> {
        normalize(&mut request)?;
        let max_tokens = request
            .config
            .max_output_tokens
            .ok_or_else(|| invalid("Messages requires max_output_tokens"))?;
        if request.config.temperature.is_some_and(|t| t > 1.0) {
            return Err(invalid("Messages temperature must be at most one"));
        }
        let mut system = Vec::new();
        let mut messages = Vec::new();
        let (prefixes, replay_prefix) = message_prefixes(&request.messages, &request.tools);
        for (source_index, mut message) in request.messages.into_iter().enumerate() {
            let first = messages.len();
            let guard = message_guard(&message);
            let source_reasoning = match &message {
                InferenceMessage::Assistant { reasoning, .. } => reasoning.clone(),
                _ => None,
            };
            let extension = take_extension(&mut message);
            match message {
                InferenceMessage::System { content, .. } => {
                    if !messages.is_empty() {
                        return Err(invalid(
                            "Messages cannot preserve interleaved system messages",
                        ));
                    }
                    system.push(ApiMessage::new(
                        json!({"type":"text","text":content}),
                        extension,
                    ));
                }
                InferenceMessage::User { content, data, .. } => merge_message(
                    &mut messages,
                    "user",
                    user_content(content, data, ApiFormat::Messages)?
                        .as_array()
                        .unwrap()
                        .clone(),
                    extension,
                ),
                InferenceMessage::Assistant {
                    reasoning,
                    content,
                    tool_calls,
                    ..
                } => {
                    let mut blocks = Vec::new();
                    if let Some(content) = content.filter(|text| !text.is_empty()) {
                        blocks.push(json!({"type":"text","text":content}));
                    }
                    for call in tool_calls {
                        blocks.push(json!({"type":"tool_use","id":call.id,"name":call.name,"input":call.arguments}));
                    }
                    messages.push(ApiMessage::new(
                        MessagesMessage::Assistant(MessagesAssistant {
                            role: "assistant",
                            content: blocks,
                            reasoning,
                        }),
                        extension,
                    ));
                }
                InferenceMessage::Tool {
                    call_id,
                    content,
                    data,
                    failed,
                    ..
                } => merge_message(
                    &mut messages,
                    "user",
                    vec![
                        json!({"type":"tool_result","tool_use_id":call_id,"content":if data.is_empty() { json!(content) } else { user_content(content, data, ApiFormat::Messages)? },"is_error":failed}),
                    ],
                    extension,
                ),
            }
            bind_sources(
                &mut messages[first..],
                source_index,
                guard,
                source_reasoning,
                &prefixes[source_index],
            );
        }
        Ok(Self { replay_prefix, session_identity: request.session_identity, session_extension: request.session_extension, model:request.config.model,system,messages,tools:request.tools.into_iter().map(|tool| json!({"name":tool.name,"description":tool.description,"input_schema":tool.input_schema})).collect(),stream:true,max_tokens,temperature:request.config.temperature,top_p:request.config.top_p,stop_sequences:request.config.stop })
    }
}

impl TryFrom<DomainRequest> for ResponsesRequest {
    type Error = InferenceError;
    fn try_from(mut request: DomainRequest) -> Result<Self> {
        normalize(&mut request)?;
        if !request.config.stop.is_empty() {
            return Err(invalid("Responses cannot encode stop sequences"));
        }
        let mut input = Vec::new();
        let (prefixes, replay_prefix) = message_prefixes(&request.messages, &request.tools);
        for (source_index, mut message) in request.messages.into_iter().enumerate() {
            let first = input.len();
            let guard = message_guard(&message);
            let source_reasoning = match &message {
                InferenceMessage::Assistant { reasoning, .. } => reasoning.clone(),
                _ => None,
            };
            let extension = take_extension(&mut message);
            match message {
                InferenceMessage::System { content, .. } => {
                    input.push(ApiMessage::new(ResponsesInput::Item(json!({"role":"system","content":content})), extension))
                }
                InferenceMessage::User { content, data, .. } => {
                    input.push(ApiMessage::new(ResponsesInput::Item(json!({"role":"user","content":user_content(content, data, ApiFormat::Responses)?})), extension))
                }
                InferenceMessage::Assistant {
                    reasoning,
                    content,
                    tool_calls,
                    ..
                } => {
                    if content.as_ref().is_none_or(String::is_empty) && tool_calls.is_empty() {
                        input.push(ApiMessage::new(ResponsesInput::ReasoningOnly { reasoning: reasoning.unwrap_or_default(), content }, extension));
                        bind_sources(&mut input[first..], source_index, guard, source_reasoning, &prefixes[source_index]);
                        continue;
                    }
                    // Split items share one immutable extension. The first carries replay guards.
                    if let Some(content) = content.filter(|text|!text.is_empty()) {
                        input.push(ApiMessage::new(ResponsesInput::Item(json!({"role":"assistant","content":[{"type":"output_text","text":content}]})), extension.clone()));
                    }
                    for call in tool_calls {
                        input.push(ApiMessage::new(ResponsesInput::Item(json!({"type":"function_call","call_id":call.id,"name":call.name,"arguments":call.arguments.to_string()})), extension.clone()));
                    }
                }
                InferenceMessage::Tool {
                    call_id,
                    content,
                    data,
                    ..
                } => input.push(ApiMessage::new(ResponsesInput::Item(
                    json!({"type":"function_call_output","call_id":call_id,"output":user_content(content, data, ApiFormat::Responses)?}),
                ), extension)),
            }
            bind_sources(
                &mut input[first..],
                source_index,
                guard,
                source_reasoning,
                &prefixes[source_index],
            );
        }
        Ok(Self { replay_prefix, session_identity: request.session_identity, session_extension: request.session_extension, model:request.config.model,input,tools:request.tools.into_iter().map(|tool| json!({"type":"function","name":tool.name,"description":tool.description,"parameters":tool.input_schema,"strict":false})).collect(),stream:true,store:false,include:vec![],temperature:request.config.temperature,max_output_tokens:request.config.max_output_tokens,top_p:request.config.top_p })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ThinkingMode {
    Enabled,
    Disabled,
    Adaptive,
}
impl ThinkingMode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "enabled" => Some(Self::Enabled),
            "disabled" => Some(Self::Disabled),
            "adaptive" => Some(Self::Adaptive),
            _ => None,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::Disabled => "disabled",
            Self::Adaptive => "adaptive",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Vendor {
    OpenAi,
    Anthropic,
    DeepSeek,
    OpenRouter,
    Azure,
    Codex,
    Google,
    Vertex,
    Bedrock,
    Mistral,
    Pi,
}

impl Vendor {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::DeepSeek => "deepseek",
            Self::OpenRouter => "openrouter",
            Self::Azure => "azure",
            Self::Codex => "codex",
            Self::Google => "google",
            Self::Vertex => "vertex",
            Self::Bedrock => "bedrock",
            Self::Mistral => "mistral",
            Self::Pi => "pi",
        }
    }

    pub(crate) fn supports(self, format: ApiFormat) -> bool {
        matches!(
            (self, format),
            (
                Self::OpenAi,
                ApiFormat::ChatCompletions | ApiFormat::Responses
            ) | (Self::Anthropic, ApiFormat::Messages)
                | (
                    Self::DeepSeek,
                    ApiFormat::ChatCompletions | ApiFormat::Messages | ApiFormat::Responses
                )
                | (
                    Self::OpenRouter,
                    ApiFormat::ChatCompletions | ApiFormat::Responses | ApiFormat::Messages
                )
                | (Self::Azure | Self::Codex, ApiFormat::Responses)
                | (Self::Google | Self::Vertex, ApiFormat::GenerateContent)
                | (Self::Bedrock, ApiFormat::Converse)
                | (Self::Mistral, ApiFormat::ChatCompletions)
                | (Self::Pi, ApiFormat::PiMessages)
        )
    }
}

pub(crate) struct Transport {
    base_url: Url,
    api_key: String,
    reasoning_scope: String,
}

#[derive(Default, Serialize)]
struct OpenAiChatOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
}
#[derive(Default, Serialize)]
struct ResponsesOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ResponseReasoningOptions>,
}
#[derive(Serialize)]
struct ResponseReasoningOptions {
    effort: String,
    summary: &'static str,
}

#[derive(Default, Serialize)]
struct AnthropicOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<AnthropicThinking>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<AnthropicOutputConfig>,
}
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnthropicThinking {
    Enabled {
        budget_tokens: u32,
        display: &'static str,
    },
    Disabled,
    Adaptive {
        display: &'static str,
    },
}
#[derive(Serialize)]
struct AnthropicOutputConfig {
    effort: String,
}

#[derive(Default, Serialize)]
struct DeepSeekOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<ThinkingOption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
}

#[derive(Serialize)]
struct ThinkingOption {
    r#type: &'static str,
}

#[derive(Default, Serialize)]
struct OpenRouterOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<RouterReasoning>,
}

#[derive(Serialize)]
struct RouterReasoning {
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<String>,
}

#[derive(Serialize)]
struct VendorRequest<'a, T, O> {
    #[serde(flatten)]
    request: &'a T,
    #[serde(flatten)]
    options: &'a O,
}

pub(crate) struct OpenAi<T> {
    transport: Transport,
    reasoning_effort: Option<String>,
    request: std::marker::PhantomData<T>,
}

pub(crate) struct Anthropic<T> {
    transport: Transport,
    options: AnthropicOptions,
    request: std::marker::PhantomData<T>,
}

pub(crate) struct DeepSeek<T> {
    transport: Transport,
    options: DeepSeekOptions,
    request: std::marker::PhantomData<T>,
}

pub(crate) struct OpenRouter<T> {
    transport: Transport,
    options: OpenRouterOptions,
    request: std::marker::PhantomData<T>,
}

pub(crate) enum ApiAdapter {
    Google(crate::google::Google<crate::google::GoogleGenerateContentRequest>),
    Vertex(crate::google::Vertex<crate::google::GoogleGenerateContentRequest>),
    Bedrock(crate::bedrock::Bedrock<crate::bedrock::ConverseRequest>),
    Pi(crate::pi::Pi<crate::pi::PiMessagesRequest>),
    Mistral(crate::mistral::Mistral<ChatCompletionsRequest>),
    Azure(crate::responses_providers::Azure<ResponsesRequest>),
    Codex(crate::responses_providers::Codex<ResponsesRequest>),
    OpenAiChat(OpenAi<ChatCompletionsRequest>),
    OpenAiResponses(OpenAi<ResponsesRequest>),
    AnthropicMessages(Anthropic<MessagesRequest>),
    DeepSeekChat(DeepSeek<ChatCompletionsRequest>),
    DeepSeekMessages(DeepSeek<MessagesRequest>),
    DeepSeekResponses(DeepSeek<ResponsesRequest>),
    OpenRouterChat(OpenRouter<ChatCompletionsRequest>),
    OpenRouterResponses(OpenRouter<ResponsesRequest>),
    OpenRouterMessages(OpenRouter<MessagesRequest>),
}

pub(crate) fn build_adapter(
    vendor: Vendor,
    format: ApiFormat,
    route: ProviderRouteInput<'_>,
) -> Result<ApiAdapter> {
    let invalid = |message| InferenceError::new(InferenceErrorKind::InvalidModelRoute, message);
    let route_error = |mut error: InferenceError| {
        error.kind = InferenceErrorKind::InvalidModelRoute;
        error
    };
    if !vendor.supports(format) {
        return Err(invalid("provider does not support the selected API format"));
    }
    if route.api_key.bytes().any(|byte| byte.is_ascii_control()) {
        return Err(invalid(
            "provider API key contains an invalid control character",
        ));
    }
    // Each added vendor owns its typed options, authentication and endpoint validation.
    match (vendor, format) {
        (Vendor::Google, ApiFormat::GenerateContent) => {
            return Ok(ApiAdapter::Google(
                crate::google::Google::new(route).map_err(route_error)?,
            ))
        }
        (Vendor::Vertex, ApiFormat::GenerateContent) => {
            return Ok(ApiAdapter::Vertex(
                crate::google::Vertex::new(route).map_err(route_error)?,
            ))
        }
        (Vendor::Bedrock, ApiFormat::Converse) => {
            return Ok(ApiAdapter::Bedrock(
                crate::bedrock::Bedrock::new(route).map_err(route_error)?,
            ))
        }
        (Vendor::Pi, ApiFormat::PiMessages) => {
            return Ok(ApiAdapter::Pi(
                crate::pi::Pi::new(route).map_err(route_error)?,
            ))
        }
        (Vendor::Mistral, ApiFormat::ChatCompletions) => {
            return Ok(ApiAdapter::Mistral(
                crate::mistral::Mistral::new(route).map_err(route_error)?,
            ))
        }
        (Vendor::Azure, ApiFormat::Responses) => {
            return Ok(ApiAdapter::Azure(
                crate::responses_providers::Azure::new(route).map_err(route_error)?,
            ))
        }
        (Vendor::Codex, ApiFormat::Responses) => {
            return Ok(ApiAdapter::Codex(
                crate::responses_providers::Codex::new(route).map_err(route_error)?,
            ))
        }
        _ => (),
    }
    if route.provider_config.is_some() {
        return Err(invalid("provider_config is unsupported for this provider"));
    }
    if route.api_key.trim().is_empty() {
        return Err(invalid("provider API key is required"));
    }
    let openai_options = vendor == Vendor::OpenAi;
    let router_options = vendor == Vendor::OpenRouter && format == ApiFormat::ChatCompletions;
    let anthropic_options = vendor == Vendor::Anthropic && format == ApiFormat::Messages;
    let deepseek_options = vendor == Vendor::DeepSeek && format == ApiFormat::ChatCompletions;
    if !openai_options
        && !router_options
        && !anthropic_options
        && !deepseek_options
        && (route.thinking.is_some() || route.reasoning_effort.is_some())
    {
        return Err(invalid(
            "thinking options are unsupported for the selected provider/API format",
        ));
    }
    let thinking = route
        .thinking
        .map(|value| ThinkingMode::parse(value).ok_or_else(|| invalid("unsupported thinking mode")))
        .transpose()?;
    if thinking == Some(ThinkingMode::Adaptive) && !anthropic_options {
        return Err(invalid("adaptive thinking requires Anthropic Messages"));
    }
    let reasoning_effort = if openai_options || router_options {
        if route.reasoning_effort.is_some_and(|effort| {
            !matches!(
                effort,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh"
            )
        }) {
            return Err(invalid("unsupported reasoning effort"));
        }
        if thinking == Some(ThinkingMode::Disabled)
            && route
                .reasoning_effort
                .is_some_and(|effort| effort != "none")
        {
            return Err(invalid("disabled thinking conflicts with reasoning effort"));
        }
        route.reasoning_effort.map(str::to_owned)
    } else if anthropic_options {
        if route
            .reasoning_effort
            .is_some_and(|effort| !matches!(effort, "low" | "medium" | "high" | "max"))
        {
            return Err(invalid("unsupported Anthropic reasoning effort"));
        }
        if route.reasoning_effort.is_some() && thinking != Some(ThinkingMode::Adaptive) {
            return Err(invalid(
                "Anthropic reasoning effort requires explicit adaptive thinking",
            ));
        }
        route.reasoning_effort.map(str::to_owned)
    } else {
        match (thinking, route.reasoning_effort) {
            (Some(ThinkingMode::Enabled), Some("high" | "max")) if deepseek_options => {
                route.reasoning_effort.map(str::to_owned)
            }
            (Some(ThinkingMode::Enabled), None) => {
                return Err(invalid(
                    "enabled DeepSeek thinking requires reasoning effort",
                ))
            }
            (_, None) => None,
            _ => {
                return Err(invalid(
                    "DeepSeek reasoning effort requires enabled thinking and high or max",
                ))
            }
        }
    };
    let transport = Transport {
        base_url: route.base_url.clone(),
        api_key: route.api_key.to_owned(),
        reasoning_scope: format!("{:?}:{:?}", route.thinking, route.reasoning_effort),
    };
    let request = std::marker::PhantomData;
    Ok(match (vendor, format) {
        (Vendor::OpenAi, ApiFormat::ChatCompletions) => ApiAdapter::OpenAiChat(OpenAi {
            transport,
            reasoning_effort: match route.thinking {
                Some("disabled") => Some("none".into()),
                Some("enabled") => Some(route.reasoning_effort.unwrap_or("medium").into()),
                _ => route.reasoning_effort.map(str::to_owned),
            },
            request,
        }),
        (Vendor::OpenAi, ApiFormat::Responses) => ApiAdapter::OpenAiResponses(OpenAi {
            transport,
            reasoning_effort: match route.thinking {
                Some("disabled") => Some("none".into()),
                Some("enabled") => Some(route.reasoning_effort.unwrap_or("medium").into()),
                _ => route.reasoning_effort.map(str::to_owned),
            },
            request: std::marker::PhantomData,
        }),
        (Vendor::Anthropic, ApiFormat::Messages) => ApiAdapter::AnthropicMessages(Anthropic {
            transport,
            options: AnthropicOptions {
                thinking: thinking.map(|mode| match mode {
                    ThinkingMode::Enabled => AnthropicThinking::Enabled {
                        budget_tokens: 1024,
                        display: "summarized",
                    },
                    ThinkingMode::Disabled => AnthropicThinking::Disabled,
                    ThinkingMode::Adaptive => AnthropicThinking::Adaptive {
                        display: "summarized",
                    },
                }),
                output_config: reasoning_effort.map(|effort| AnthropicOutputConfig { effort }),
            },
            request: std::marker::PhantomData,
        }),
        (Vendor::DeepSeek, ApiFormat::ChatCompletions) => ApiAdapter::DeepSeekChat(DeepSeek {
            transport,
            options: DeepSeekOptions {
                thinking: thinking.map(|mode| ThinkingOption {
                    r#type: mode.as_str(),
                }),
                reasoning_effort,
            },
            request,
        }),
        (Vendor::DeepSeek, ApiFormat::Messages) => ApiAdapter::DeepSeekMessages(DeepSeek {
            transport,
            options: DeepSeekOptions::default(),
            request: std::marker::PhantomData,
        }),
        (Vendor::DeepSeek, ApiFormat::Responses) => ApiAdapter::DeepSeekResponses(DeepSeek {
            transport,
            options: DeepSeekOptions::default(),
            request: std::marker::PhantomData,
        }),
        (Vendor::OpenRouter, ApiFormat::ChatCompletions) => {
            ApiAdapter::OpenRouterChat(OpenRouter {
                transport,
                options: OpenRouterOptions {
                    reasoning: if thinking.is_some() || reasoning_effort.is_some() {
                        Some(RouterReasoning {
                            enabled: thinking.map(|mode| mode == ThinkingMode::Enabled),
                            effort: reasoning_effort,
                        })
                    } else {
                        None
                    },
                },
                request,
            })
        }
        (Vendor::OpenRouter, ApiFormat::Responses) => ApiAdapter::OpenRouterResponses(OpenRouter {
            transport,
            options: OpenRouterOptions::default(),
            request: std::marker::PhantomData,
        }),
        (Vendor::OpenRouter, ApiFormat::Messages) => ApiAdapter::OpenRouterMessages(OpenRouter {
            transport,
            options: OpenRouterOptions::default(),
            request: std::marker::PhantomData,
        }),
        _ => return Err(invalid("provider does not support the selected API format")),
    })
}

impl ApiAdapter {
    pub(crate) fn encode(&self, request: DomainRequest) -> Result<ApiRequest> {
        match self {
            Self::Google(_) | Self::Vertex(_) => {
                Ok(ApiRequest::GenerateContent(request.try_into()?))
            }
            Self::Bedrock(_) => Ok(ApiRequest::Converse(request.try_into()?)),
            Self::Pi(_) => Ok(ApiRequest::PiMessages(request.try_into()?)),
            Self::OpenAiChat(_)
            | Self::DeepSeekChat(_)
            | Self::OpenRouterChat(_)
            | Self::Mistral(_) => Ok(ApiRequest::ChatCompletions(request.try_into()?)),
            Self::AnthropicMessages(_)
            | Self::DeepSeekMessages(_)
            | Self::OpenRouterMessages(_) => Ok(ApiRequest::Messages(request.try_into()?)),
            Self::Azure(_)
            | Self::Codex(_)
            | Self::OpenAiResponses(_)
            | Self::DeepSeekResponses(_)
            | Self::OpenRouterResponses(_) => Ok(ApiRequest::Responses(request.try_into()?)),
        }
    }

    pub(crate) fn process_request(&self, request: ApiRequest) -> Result<ProviderHttpRequest> {
        match (self, request) {
            (Self::Google(handler), ApiRequest::GenerateContent(request)) => {
                handler.process_request(request)
            }
            (Self::Vertex(handler), ApiRequest::GenerateContent(request)) => {
                handler.process_request(request)
            }
            (Self::Bedrock(handler), ApiRequest::Converse(request)) => {
                handler.process_request(request)
            }
            (Self::Pi(handler), ApiRequest::PiMessages(request)) => {
                handler.process_request(request)
            }
            (Self::Mistral(handler), ApiRequest::ChatCompletions(request)) => {
                handler.process_request(request)
            }
            (Self::Azure(handler), ApiRequest::Responses(request)) => {
                handler.process_request(request)
            }
            (Self::Codex(handler), ApiRequest::Responses(request)) => {
                handler.process_request(request)
            }
            (Self::OpenAiChat(handler), ApiRequest::ChatCompletions(request)) => {
                handler.process(request)
            }
            (Self::OpenAiResponses(handler), ApiRequest::Responses(request)) => {
                handler.process(request)
            }
            (Self::AnthropicMessages(handler), ApiRequest::Messages(request)) => {
                handler.process(request)
            }
            (Self::DeepSeekChat(handler), ApiRequest::ChatCompletions(request)) => {
                handler.process(request)
            }
            (Self::DeepSeekMessages(handler), ApiRequest::Messages(request)) => {
                handler.process(request)
            }
            (Self::DeepSeekResponses(handler), ApiRequest::Responses(request)) => {
                handler.process(request)
            }
            (Self::OpenRouterChat(handler), ApiRequest::ChatCompletions(request)) => {
                handler.process(request)
            }
            (Self::OpenRouterResponses(handler), ApiRequest::Responses(request)) => {
                handler.process(request)
            }
            (Self::OpenRouterMessages(handler), ApiRequest::Messages(request)) => {
                handler.process(request)
            }
            _ => Err(invalid(
                "request format does not match the selected API adapter",
            )),
        }
    }
}

fn replay_parts(item: &Value, key: &str, text: &str) -> Option<Vec<Value>> {
    let mut parts = item[key]
        .as_object()?
        .iter()
        .map(|(index, part)| Some((index.parse::<usize>().ok()?, part)))
        .collect::<Option<Vec<_>>>()?;
    parts.sort_by_key(|(index, _)| *index);
    parts
        .into_iter()
        .map(|(_, part)| {
            let text = replay_text(part, "segments", text)?;
            Some(if part["type"] == "refusal" {
                json!({"type":"refusal","refusal":text})
            } else if part["type"] == "output_text" {
                json!({"type":"output_text","text":text,"annotations":[]})
            } else {
                json!({"type":part["type"],"text":text})
            })
        })
        .collect()
}

pub(crate) fn response_input(
    request: &ResponsesRequest,
    source: &ReplaySource,
) -> Result<Vec<Value>> {
    let mut output = Vec::new();
    let mut position = 0;
    while position < request.input.len() {
        let first = position;
        let index = request.input[first].source_index;
        while position < request.input.len() && request.input[position].source_index == index {
            position += 1;
        }
        let group = &request.input[first..position];
        let extension = group[0].extension.as_ref();
        let guard = group[0].source_guard.as_ref();
        let mut content = String::new();
        let mut reasoning = String::new();
        let mut calls = BTreeMap::new();
        for item in group {
            if let Some(text) = &item.source_reasoning {
                reasoning.push_str(text);
            }
            match &item.message {
                ResponsesInput::Item(value) if value["role"] == "assistant" => {
                    for part in value["content"].as_array().into_iter().flatten() {
                        if let Some(text) = part["text"].as_str() {
                            content.push_str(text);
                        }
                    }
                }
                ResponsesInput::Item(value) if value["type"] == "function_call" => {
                    calls.insert(
                        value["call_id"].as_str().unwrap_or("").to_owned(),
                        value.clone(),
                    );
                }
                _ => (),
            }
        }
        if let (Some(extension), Some(guard)) = (extension, guard) {
            if (ReplaySource {
                prefix: group[0].source_prefix.clone(),
                ..source.clone()
            })
            .matches(extension, guard)
            {
                if let Some(items) = extension.get("items").and_then(Value::as_array) {
                    let mut replay = Vec::new();
                    let mut valid = true;
                    for item in items {
                        let mut native = json!({"type":item["type"]});
                        copy_native_fields(
                            item,
                            &mut native,
                            &[
                                "id",
                                "status",
                                "phase",
                                "call_id",
                                "name",
                                "encrypted_content",
                            ],
                        );
                        match item["type"].as_str() {
                            Some("message") => {
                                let Some(text) = replay_text(item, "content_segments", &content)
                                else {
                                    valid = false;
                                    break;
                                };
                                native["role"] = json!("assistant");
                                native["status"] = json!("completed");
                                native["content"] = if let Some(parts) =
                                    replay_parts(item, "content_parts", &content)
                                {
                                    json!(parts)
                                } else if item["refusal"] == true {
                                    json!([{"type":"refusal","refusal":text}])
                                } else {
                                    json!([{"type":"output_text","text":text,"annotations":[]}])
                                };
                            }
                            Some("reasoning") => {
                                let Some(text) =
                                    replay_text(item, "reasoning_segments", &reasoning)
                                else {
                                    valid = false;
                                    break;
                                };
                                if item.get("summary_parts").is_some() {
                                    native["summary"] =
                                        json!(replay_parts(item, "summary_parts", &reasoning)
                                            .ok_or_else(|| invalid(
                                                "invalid native summary layout"
                                            ))?);
                                    if item["reasoning_parts"]
                                        .as_object()
                                        .is_some_and(|parts| !parts.is_empty())
                                    {
                                        native["content"] = json!(replay_parts(
                                            item,
                                            "reasoning_parts",
                                            &reasoning
                                        )
                                        .ok_or_else(|| invalid(
                                            "invalid native reasoning layout"
                                        ))?);
                                    }
                                } else if item["reasoning_kind"] == "reasoning_text" {
                                    native["content"] =
                                        json!([{"type":"reasoning_text","text":text}]);
                                    native["summary"] = json!([]);
                                } else {
                                    native["summary"] = if text.is_empty() {
                                        json!([])
                                    } else {
                                        json!([{"type":"summary_text","text":text}])
                                    };
                                }
                            }
                            Some("function_call") => {
                                let Some(call) =
                                    item["call_id"].as_str().and_then(|id| calls.get(id))
                                else {
                                    valid = false;
                                    break;
                                };
                                native["arguments"] = call["arguments"].clone();
                                native["name"] = call["name"].clone();
                            }
                            _ => {
                                valid = false;
                                break;
                            }
                        }
                        replay.push(native);
                    }
                    if valid && !replay.is_empty() {
                        if !replay.iter().any(responses_item_has_content) {
                            return Err(invalid(
                                "Responses native assistant replay has no expressible content",
                            ));
                        }
                        output.extend(replay);
                        continue;
                    }
                }
            }
        }
        for item in group {
            let mut value = match &item.message {
                ResponsesInput::Item(value) => value.clone(),
                ResponsesInput::ReasoningOnly { content, reasoning } => {
                    if content.as_ref().is_none_or(String::is_empty) {
                        return Err(invalid(if reasoning.is_empty() {
                            "Responses cannot encode empty assistant history without matching native metadata"
                        } else {
                            "Responses cannot encode reasoning-only assistant history without matching native metadata"
                        }));
                    }
                    json!({"role":"assistant","content":content.as_deref().unwrap_or("")})
                }
            };
            if value["role"] == "assistant" && value["content"].is_array() {
                value["type"] = json!("message");
                value["status"] = json!("completed");
                value["id"] = json!(format!("msg_margatroid_{index}"));
                for part in value["content"].as_array_mut().unwrap() {
                    part["annotations"] = json!([]);
                }
            }
            output.push(value);
        }
    }
    Ok(output)
}

fn responses_item_has_content(item: &Value) -> bool {
    let nonempty = |value: &Value| value.as_str().is_some_and(|text| !text.is_empty());
    match item["type"].as_str() {
        Some("function_call") => true,
        Some("reasoning") => {
            nonempty(&item["encrypted_content"])
                || ["summary", "content"].iter().any(|field| {
                    item[*field]
                        .as_array()
                        .is_some_and(|parts| parts.iter().any(|part| nonempty(&part["text"])))
                })
        }
        Some("message") => item["content"].as_array().is_some_and(|parts| {
            parts
                .iter()
                .any(|part| nonempty(&part["text"]) || nonempty(&part["refusal"]))
        }),
        _ => false,
    }
}

fn validate_messages_assistant(assistant: &MessagesAssistant) -> Result<()> {
    let nonempty = |value: &Value| value.as_str().is_some_and(|text| !text.is_empty());
    if assistant
        .content
        .iter()
        .any(|part| match part["type"].as_str() {
            Some("text") => nonempty(&part["text"]),
            Some("tool_use") => true,
            Some("thinking") => nonempty(&part["signature"]),
            Some("redacted_thinking") => nonempty(&part["data"]),
            _ => false,
        })
    {
        Ok(())
    } else {
        Err(invalid("Messages provider cannot encode an assistant without content or matching native metadata"))
    }
}

fn restore_anthropic_message(
    message: &mut ApiMessage<MessagesMessage>,
    source: &ReplaySource,
) -> Result<()> {
    let MessagesMessage::Assistant(assistant) = &mut message.message else {
        return Ok(());
    };
    let valid = message
        .extension
        .as_ref()
        .zip(message.source_guard.as_ref())
        .filter(|(extension, guard)| {
            ReplaySource {
                prefix: message.source_prefix.clone(),
                ..source.clone()
            }
            .matches(extension, guard)
        });
    let Some((extension, _)) = valid else {
        if assistant.content.is_empty()
            && assistant
                .reasoning
                .as_ref()
                .is_some_and(|text| !text.is_empty())
        {
            return Err(invalid("Messages provider cannot encode reasoning-only assistant history without a matching thinking signature"));
        }
        return validate_messages_assistant(assistant);
    };
    let Some(items) = extension.get("items").and_then(Value::as_array) else {
        return Err(invalid("invalid native Messages replay layout"));
    };
    let content = assistant
        .content
        .iter()
        .filter_map(|part| part["text"].as_str())
        .collect::<String>();
    let reasoning = assistant.reasoning.as_deref().unwrap_or("");
    let calls = assistant
        .content
        .iter()
        .filter(|part| part["type"] == "tool_use")
        .map(|part| (part["id"].as_str().unwrap_or(""), part))
        .collect::<BTreeMap<_, _>>();
    let mut restored = Vec::new();
    for item in items {
        let native = match item["type"].as_str() {
            Some("text") => {
                json!({"type":"text","text":replay_text(item,"content_segments",&content).ok_or_else(||invalid("invalid native text replay range"))?})
            }
            Some("thinking") => {
                let signature = item["signature"]
                    .as_str()
                    .filter(|signature| !signature.is_empty())
                    .ok_or_else(|| invalid("native thinking signature is missing"))?;
                json!({"type":"thinking","thinking":replay_text(item,"reasoning_segments",reasoning).ok_or_else(||invalid("invalid native thinking replay range"))?,"signature":signature})
            }
            Some("redacted_thinking") => {
                let data = item["data"]
                    .as_str()
                    .filter(|data| !data.is_empty())
                    .ok_or_else(|| invalid("native redacted thinking data is missing"))?;
                json!({"type":"redacted_thinking","data":data})
            }
            Some("tool_use") => calls
                .get(item["id"].as_str().unwrap_or(""))
                .ok_or_else(|| invalid("native tool replay association missing"))?
                .to_owned()
                .clone(),
            _ => return Err(invalid("unsupported native Messages replay block")),
        };
        restored.push(native);
    }
    assistant.content = restored;
    validate_messages_assistant(assistant)
}

fn validate_chat_assistant(assistant: &ChatAssistant) -> Result<()> {
    if assistant
        .content
        .as_ref()
        .is_some_and(|text| !text.is_empty())
        || !assistant.tool_calls.is_empty()
        || [
            &assistant.reasoning_content,
            &assistant.reasoning,
            &assistant.reasoning_text,
            &assistant.reasoning_opaque,
        ]
        .iter()
        .any(|value| value.as_ref().is_some_and(|text| !text.is_empty()))
        || assistant.reasoning_details.iter().any(|detail| {
            ["text", "summary", "signature", "data"]
                .iter()
                .any(|field| detail[*field].as_str().is_some_and(|text| !text.is_empty()))
        })
    {
        Ok(())
    } else {
        Err(invalid(
            "Chat provider cannot encode an assistant without content or matching native metadata",
        ))
    }
}

fn restore_chat_message(
    message: &mut ApiMessage<ChatMessage>,
    source: &ReplaySource,
) -> Result<()> {
    let ChatMessage::Assistant(assistant) = &mut message.message else {
        return Ok(());
    };
    let Some((extension, guard)) = message
        .extension
        .as_ref()
        .zip(message.source_guard.as_ref())
    else {
        return Ok(());
    };
    let source = ReplaySource {
        prefix: message.source_prefix.clone(),
        ..source.clone()
    };
    if !source.matches(extension, guard) {
        return Ok(());
    };
    let Some(native) = extension
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| items.iter().find(|item| item["type"] == "chat"))
    else {
        return Ok(());
    };
    let reasoning = assistant.reasoning_content.as_deref().unwrap_or("");
    for detail in native["details"].as_array().into_iter().flatten() {
        let mut value = json!({"type":detail["type"]});
        copy_native_fields(
            detail,
            &mut value,
            &["id", "format", "index", "signature", "data"],
        );
        match detail["type"].as_str() {
            Some("reasoning.text") => {
                value["text"] = json!(replay_text(detail, "segments", reasoning)
                    .ok_or_else(|| invalid("invalid native reasoning detail range"))?)
            }
            Some("reasoning.summary") => {
                value["summary"] = json!(replay_text(detail, "segments", reasoning)
                    .ok_or_else(|| invalid("invalid native reasoning summary range"))?)
            }
            Some("reasoning.encrypted") => {
                if !detail["data"].as_str().is_some_and(|data| !data.is_empty()) {
                    return Err(invalid("native encrypted reasoning data is missing"));
                }
            }
            _ => return Err(invalid("unsupported native reasoning detail")),
        }
        assistant.reasoning_details.push(value);
    }
    assistant.reasoning_opaque = native
        .get("reasoning_opaque")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if native["reasoning_field"] == "reasoning" {
        assistant.reasoning = assistant.reasoning_content.take();
    }
    if native["reasoning_field"] == "reasoning_text" {
        assistant.reasoning_text = assistant.reasoning_content.take();
    }
    Ok(())
}

fn cache_key(session: Option<&str>) -> Option<String> {
    session.map(text_hash)
}
fn bind_openai_cache(request: &mut ProviderHttpRequest, key: Option<&str>) -> Result<()> {
    if let Some(key) = key {
        let value = HeaderValue::from_str(key).map_err(|_| invalid("invalid cache identity"))?;
        request.headers.insert("session_id", value.clone());
        request.headers.insert("x-client-request-id", value);
    }
    Ok(())
}

impl ChatCompletionsRequest {
    // User parts and deferred tool media share the same representation. OpenRouter
    // accepts the full set; other adapters narrow it before final serialization.
    pub(crate) fn restrict_media(&mut self, vendor: Vendor) {
        for message in &mut self.messages {
            let ChatMessage::Other(value) = &mut message.message else {
                continue;
            };
            let Some(parts) = value.get_mut("content").and_then(Value::as_array_mut) else {
                continue;
            };
            for part in parts {
                let kind = match part["type"].as_str() {
                    Some("video_url") => "video",
                    Some("input_audio")
                        if vendor != Vendor::OpenAi
                            || !matches!(
                                part["input_audio"]["format"].as_str(),
                                Some("mp3" | "wav")
                            ) =>
                    {
                        "audio"
                    }
                    Some("file") if vendor != Vendor::OpenAi => "PDF",
                    _ => continue,
                };
                *part = unavailable_media(kind, false);
            }
        }
    }
}

impl OpenAi<ChatCompletionsRequest> {
    fn process(&self, mut request: ChatCompletionsRequest) -> Result<ProviderHttpRequest> {
        request.restrict_media(Vendor::OpenAi);
        let source = ReplaySource {
            provider: "openai".into(),
            api: ApiFormat::ChatCompletions,
            model: request.model.clone(),
            scope: self.transport.scope(),
            prefix: request.replay_prefix.clone(),
        };
        for message in &mut request.messages {
            restore_chat_message(message, &source)?;
            if let ChatMessage::Assistant(assistant) = &mut message.message {
                if assistant.content.as_ref().is_none_or(String::is_empty)
                    && assistant.tool_calls.is_empty()
                {
                    return Err(invalid(
                        "OpenAI Chat Completions cannot encode reasoning-only assistant history",
                    ));
                }
                if assistant.reasoning_details.is_empty()
                    && assistant.reasoning_opaque.is_none()
                    && assistant.reasoning.is_none()
                    && assistant.reasoning_text.is_none()
                {
                    assistant.reasoning_content = None;
                }
            }
        }
        debug_assert_eq!(request.replay_prefix.len(), 64);
        let key = cache_key(Some(&request.session_identity));
        let options = OpenAiChatOptions {
            prompt_cache_key: key.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
        };
        let mut outbound = self.transport.prepare(
            &VendorRequest {
                request: &request,
                options: &options,
            },
            "/chat/completions",
            false,
            ProviderDecoder::OpenAiChat(NativeDecoder::new(
                ApiFormat::ChatCompletions,
                "openai",
                &request.model,
                self.transport.scope(),
                request.replay_prefix.clone(),
            )),
        )?;
        bind_openai_cache(&mut outbound, key.as_deref())?;
        Ok(outbound)
    }
}

impl OpenAi<ResponsesRequest> {
    fn consume_event(kind: &str, value: &Value) -> Result<bool> {
        match kind {
            "response.metadata" => {
                if !value["metadata"].is_object() || event_string(value, "response_id")?.is_empty()
                {
                    return Err(decode("invalid OpenAI Responses metadata event"));
                }
                Ok(true)
            }
            "error" | "response.failed" => {
                let failure = if kind == "response.failed" {
                    &value["response"]["error"]
                } else if value["error"].is_object() {
                    &value["error"]
                } else {
                    value
                };
                let mut message = format!("provider reported stream failure ({kind})");
                for field in ["code", "message"] {
                    if let Some(text) = failure[field].as_str().filter(|text| !text.is_empty()) {
                        message.push_str(": ");
                        message.push_str(text);
                    }
                }
                let mut details = serde_json::Map::new();
                for (name, field) in [
                    ("provider_code", "code"),
                    ("provider_type", "type"),
                    ("request_id", "request_id"),
                ] {
                    if field == "type" && kind == "error" && !value["error"].is_object() {
                        continue;
                    }
                    if let Some(text) = failure[field].as_str().filter(|text| !text.is_empty()) {
                        details.insert(name.into(), json!(text));
                    }
                }
                if !details.contains_key("request_id") {
                    if let Some(text) = value["request_id"].as_str().filter(|text| !text.is_empty())
                    {
                        details.insert("request_id".into(), json!(text));
                    }
                }
                // Prefer the specific code over a potentially broader error type.
                let retryable = matches!(
                    details
                        .get("provider_code")
                        .or_else(|| details.get("provider_type"))
                        .and_then(Value::as_str),
                    Some(
                        "server_is_overloaded"
                            | "slow_down"
                            | "rate_limit_exceeded"
                            | "server_error"
                            | "temporarily_unavailable"
                            | "upstream_error"
                            | "stream_read_error"
                    )
                );
                details.insert("retryable".into(), json!(retryable));
                let mut failure = InferenceError::new(InferenceErrorKind::ProviderError, message);
                failure.details = Some(Value::Object(details));
                Err(failure)
            }
            _ => Ok(false),
        }
    }

    fn process(&self, mut request: ResponsesRequest) -> Result<ProviderHttpRequest> {
        let source = ReplaySource {
            provider: "openai".into(),
            api: ApiFormat::Responses,
            model: request.model.clone(),
            scope: self.transport.scope(),
            prefix: request.replay_prefix.clone(),
        };
        let input = response_input(&request, &source)?;
        let key = cache_key(Some(&request.session_identity));
        request.include = vec!["reasoning.encrypted_content".into()];
        let options = ResponsesOptions {
            prompt_cache_key: key.clone(),
            reasoning: self
                .reasoning_effort
                .clone()
                .map(|effort| ResponseReasoningOptions {
                    effort,
                    summary: "auto",
                }),
        };
        let mut outbound = self.transport.prepare(
            &VendorRequest {
                request: &ResponsesHttpRequest {
                    request: &request,
                    input,
                },
                options: &options,
            },
            "/responses",
            false,
            ProviderDecoder::OpenAiResponses(NativeDecoder::new(
                ApiFormat::Responses,
                "openai",
                &request.model,
                self.transport.scope(),
                request.replay_prefix.clone(),
            )),
        )?;
        bind_openai_cache(&mut outbound, key.as_deref())?;
        Ok(outbound)
    }
}

impl MessagesRequest {
    fn merge_adjacent_assistants(&mut self) {
        let mut messages: Vec<ApiMessage<MessagesMessage>> = Vec::new();
        for message in std::mem::take(&mut self.messages) {
            if message.extension.is_none() {
                if let MessagesMessage::Assistant(assistant) = &message.message {
                    if let Some(previous) = messages
                        .last_mut()
                        .filter(|previous| previous.extension.is_none())
                    {
                        if let MessagesMessage::Assistant(previous) = &mut previous.message {
                            previous.content.extend(assistant.content.clone());
                            continue;
                        }
                    }
                }
            }
            messages.push(message);
        }
        self.messages = messages;
    }
}

impl Anthropic<MessagesRequest> {
    fn process(&self, mut request: MessagesRequest) -> Result<ProviderHttpRequest> {
        if matches!(
            self.options.thinking,
            Some(AnthropicThinking::Enabled { .. })
        ) && request.max_tokens <= 1024
        {
            return Err(invalid(
                "enabled Anthropic thinking requires max_output_tokens greater than 1024",
            ));
        }
        let source = ReplaySource {
            provider: "anthropic".into(),
            api: ApiFormat::Messages,
            model: request.model.clone(),
            scope: self.transport.scope(),
            prefix: request.replay_prefix.clone(),
        };
        for message in &mut request.messages {
            restore_anthropic_message(message, &source)?;
        }
        request.merge_adjacent_assistants();
        if let Some(system) = request.system.last_mut() {
            system.message["cache_control"] = json!({"type":"ephemeral"});
        }
        if let Some(tool) = request.tools.last_mut() {
            tool["cache_control"] = json!({"type":"ephemeral"});
        }
        if let Some(last) = request.messages.iter_mut().rev().find(
            |item| matches!(&item.message,MessagesMessage::Other(value)if value["role"]=="user"),
        ) {
            if let MessagesMessage::Other(value) = &mut last.message {
                if let Some(block) = value["content"]
                    .as_array_mut()
                    .and_then(|parts| parts.last_mut())
                {
                    block["cache_control"] = json!({"type":"ephemeral"});
                }
            }
        }
        self.transport.prepare(
            &VendorRequest {
                request: &request,
                options: &self.options,
            },
            "/messages",
            true,
            ProviderDecoder::AnthropicMessages(NativeDecoder::new(
                ApiFormat::Messages,
                "anthropic",
                &request.model,
                self.transport.scope(),
                request.replay_prefix.clone(),
            )),
        )
    }
}

impl DeepSeek<ChatCompletionsRequest> {
    fn process(&self, mut request: ChatCompletionsRequest) -> Result<ProviderHttpRequest> {
        request.restrict_media(Vendor::DeepSeek);
        let disabled = self
            .options
            .thinking
            .as_ref()
            .is_some_and(|option| option.r#type == "disabled");
        let source = ReplaySource {
            provider: "deepseek".into(),
            api: ApiFormat::ChatCompletions,
            model: request.model.clone(),
            scope: self.transport.scope(),
            prefix: request.replay_prefix.clone(),
        };
        for message in &mut request.messages {
            restore_chat_message(message, &source)?;
            if let ChatMessage::Assistant(assistant) = &mut message.message {
                if assistant.reasoning.is_some() || assistant.reasoning_text.is_some() {
                    continue;
                }
                assistant.reasoning_content = if !disabled || !assistant.tool_calls.is_empty() {
                    Some(assistant.reasoning_content.take().unwrap_or_default())
                } else {
                    None
                };
            }
        }
        for message in &request.messages {
            if let ChatMessage::Assistant(assistant) = &message.message {
                validate_chat_assistant(assistant)?;
            }
        }
        self.transport.prepare(
            &VendorRequest {
                request: &request,
                options: &self.options,
            },
            "/chat/completions",
            false,
            ProviderDecoder::DeepSeekChat(NativeDecoder::new(
                ApiFormat::ChatCompletions,
                "deepseek",
                &request.model,
                self.transport.scope(),
                request.replay_prefix.clone(),
            )),
        )
    }
}

fn omit_documents(value: &mut Value) {
    let Some(parts) = value.get_mut("content").and_then(Value::as_array_mut) else {
        return;
    };
    for part in parts {
        match part["type"].as_str() {
            Some("document") => *part = unavailable_media("PDF", false),
            Some("tool_result") => omit_documents(part),
            _ => (),
        }
    }
}

impl DeepSeek<MessagesRequest> {
    fn process(&self, mut request: MessagesRequest) -> Result<ProviderHttpRequest> {
        let source = ReplaySource {
            provider: "deepseek".into(),
            api: ApiFormat::Messages,
            model: request.model.clone(),
            scope: self.transport.scope(),
            prefix: request.replay_prefix.clone(),
        };
        for message in &mut request.messages {
            if let MessagesMessage::Other(value) = &mut message.message {
                omit_documents(value);
            }
            restore_anthropic_message(message, &source)?;
        }
        request.merge_adjacent_assistants();
        self.transport.prepare(
            &request,
            "/messages",
            true,
            ProviderDecoder::DeepSeekMessages(NativeDecoder::new(
                ApiFormat::Messages,
                "deepseek",
                &request.model,
                self.transport.scope(),
                request.replay_prefix.clone(),
            )),
        )
    }
}

impl DeepSeek<ResponsesRequest> {
    fn process(&self, request: ResponsesRequest) -> Result<ProviderHttpRequest> {
        let source = ReplaySource {
            provider: "deepseek".into(),
            api: ApiFormat::Responses,
            model: request.model.clone(),
            scope: self.transport.scope(),
            prefix: request.replay_prefix.clone(),
        };
        let mut input = response_input(&request, &source)?;
        for item in &mut input {
            for key in ["content", "output"] {
                let Some(parts) = item.get_mut(key).and_then(Value::as_array_mut) else {
                    continue;
                };
                for part in parts {
                    match part["type"].as_str() {
                        Some("input_audio") => *part = unavailable_media("audio", true),
                        Some("input_file") => *part = unavailable_media("PDF", true),
                        _ => (),
                    }
                }
            }
        }
        self.transport.prepare(
            &ResponsesHttpRequest {
                request: &request,
                input,
            },
            "/responses",
            false,
            ProviderDecoder::DeepSeekResponses(NativeDecoder::new(
                ApiFormat::Responses,
                "deepseek",
                &request.model,
                self.transport.scope(),
                request.replay_prefix.clone(),
            )),
        )
    }
}

impl OpenRouter<ChatCompletionsRequest> {
    fn process(&self, mut request: ChatCompletionsRequest) -> Result<ProviderHttpRequest> {
        let source = ReplaySource {
            provider: "openrouter".into(),
            api: ApiFormat::ChatCompletions,
            model: request.model.clone(),
            scope: self.transport.scope(),
            prefix: request.replay_prefix.clone(),
        };
        for message in &mut request.messages {
            restore_chat_message(message, &source)?;
            if let ChatMessage::Assistant(assistant) = &message.message {
                validate_chat_assistant(assistant)?;
            }
        }
        let key = cache_key(Some(&request.session_identity));
        let mut outbound = self.transport.prepare(
            &VendorRequest {
                request: &request,
                options: &self.options,
            },
            "/chat/completions",
            false,
            ProviderDecoder::OpenRouterChat(NativeDecoder::new(
                ApiFormat::ChatCompletions,
                "openrouter",
                &request.model,
                self.transport.scope(),
                request.replay_prefix.clone(),
            )),
        )?;
        if let Some(key) = key {
            outbound.headers.insert(
                "x-session-id",
                HeaderValue::from_str(&key).map_err(|_| invalid("invalid cache identity"))?,
            );
        }
        Ok(outbound)
    }
}

impl OpenRouter<ResponsesRequest> {
    fn process(&self, mut request: ResponsesRequest) -> Result<ProviderHttpRequest> {
        let source = ReplaySource {
            provider: "openrouter".into(),
            api: ApiFormat::Responses,
            model: request.model.clone(),
            scope: self.transport.scope(),
            prefix: request.replay_prefix.clone(),
        };
        let input = response_input(&request, &source)?;
        let key = cache_key(Some(&request.session_identity));
        request.include = vec!["reasoning.encrypted_content".into()];
        let options = ResponsesOptions {
            prompt_cache_key: key.clone(),
            reasoning: None,
        };
        let mut outbound = self.transport.prepare(
            &VendorRequest {
                request: &ResponsesHttpRequest {
                    request: &request,
                    input,
                },
                options: &options,
            },
            "/responses",
            false,
            ProviderDecoder::OpenRouterResponses(NativeDecoder::new(
                ApiFormat::Responses,
                "openrouter",
                &request.model,
                self.transport.scope(),
                request.replay_prefix.clone(),
            )),
        )?;
        if let Some(key) = key {
            outbound.headers.insert(
                "x-session-id",
                HeaderValue::from_str(&key).map_err(|_| invalid("invalid cache identity"))?,
            );
        }
        Ok(outbound)
    }
}
impl OpenRouter<MessagesRequest> {
    fn process(&self, mut request: MessagesRequest) -> Result<ProviderHttpRequest> {
        let source = ReplaySource {
            provider: "openrouter".into(),
            api: ApiFormat::Messages,
            model: request.model.clone(),
            scope: self.transport.scope(),
            prefix: request.replay_prefix.clone(),
        };
        for message in &mut request.messages {
            restore_anthropic_message(message, &source)?;
        }
        request.merge_adjacent_assistants();
        if let Some(system) = request.system.last_mut() {
            system.message["cache_control"] = json!({"type":"ephemeral"});
        }
        if let Some(tool) = request.tools.last_mut() {
            tool["cache_control"] = json!({"type":"ephemeral"});
        }
        if let Some(message) = request.messages.iter_mut().rev().find(
            |item| matches!(&item.message,MessagesMessage::Other(value)if value["role"]=="user"),
        ) {
            if let MessagesMessage::Other(value) = &mut message.message {
                if let Some(block) = value["content"]
                    .as_array_mut()
                    .and_then(|parts| parts.last_mut())
                {
                    block["cache_control"] = json!({"type":"ephemeral"});
                }
            }
        }
        let mut outbound = self.transport.prepare(
            &request,
            "/messages",
            true,
            ProviderDecoder::OpenRouterMessages(NativeDecoder::new(
                ApiFormat::Messages,
                "openrouter",
                &request.model,
                self.transport.scope(),
                request.replay_prefix.clone(),
            )),
        )?;
        if let Some(key) = cache_key(Some(&request.session_identity)) {
            outbound.headers.insert(
                "x-session-id",
                HeaderValue::from_str(&key).map_err(|_| invalid("invalid cache identity"))?,
            );
        }
        Ok(outbound)
    }
}

impl Transport {
    fn scope(&self) -> String {
        let mut hash = Sha256::new();
        for field in [
            self.base_url.as_str(),
            self.api_key.as_str(),
            self.reasoning_scope.as_str(),
        ] {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field.as_bytes());
        }
        format!("{:x}", hash.finalize())
    }

    fn prepare<T: Serialize>(
        &self,
        request: &T,
        suffix: &str,
        messages_auth: bool,
        decoder: ProviderDecoder,
    ) -> Result<ProviderHttpRequest> {
        let url = Url::parse(&format!(
            "{}{}",
            self.base_url.as_str().trim_end_matches('/'),
            suffix
        ))
        .map_err(|_| {
            InferenceError::new(
                InferenceErrorKind::InvalidRequest,
                "provider endpoint is invalid",
            )
        })?;
        let mut headers = HeaderMap::new();
        let header_error = |_| {
            InferenceError::new(
                InferenceErrorKind::InvalidRequest,
                "provider authorization header is invalid",
            )
        };
        if messages_auth {
            headers.insert(
                "x-api-key",
                HeaderValue::from_str(&self.api_key).map_err(header_error)?,
            );
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        } else {
            headers.insert(
                AUTHORIZATION,
                HeaderValue::from_str(&format!("Bearer {}", self.api_key)).map_err(header_error)?,
            );
        }
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        let body = serde_json::to_vec(request).map_err(|_| {
            InferenceError::new(
                InferenceErrorKind::InvalidRequest,
                "provider request could not be encoded",
            )
        })?;

        Ok(ProviderHttpRequest::new(
            Method::POST,
            url,
            headers,
            body,
            decoder,
        ))
    }
}

pub(crate) fn normalize(request: &mut DomainRequest) -> Result<()> {
    let parameters = &request.config;
    if parameters.model.trim().is_empty()
        || parameters.model.len() > 256
        || parameters.model.chars().any(char::is_control)
        || parameters
            .temperature
            .is_some_and(|value| !value.is_finite() || !(0.0..=2.0).contains(&value))
        || parameters
            .top_p
            .is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value))
        || parameters.max_output_tokens == Some(0)
        || parameters.stop.len() > 64
        || parameters
            .stop
            .iter()
            .any(|value| value.is_empty() || value.len() > 256)
    {
        return Err(invalid("invalid inference parameters"));
    }
    if request.messages.is_empty() || request.messages.len() > 4096 {
        return Err(invalid("message count outside limits"));
    }
    let mut names = HashSet::new();
    for tool in &request.tools {
        if tool.name.is_empty()
            || tool.name.len() > 64
            || !tool
                .name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            || !names.insert(&tool.name)
            || !tool.input_schema.is_object()
            || tool.description.trim().is_empty()
        {
            return Err(InferenceError::new(
                InferenceErrorKind::InvalidToolDefinition,
                "invalid tool definition",
            ));
        }
    }
    let mut pending = HashSet::new();
    let mut seen = HashSet::new();
    for message in &request.messages {
        validated_message_sizes(message)?;
        match message {
            InferenceMessage::Assistant {
                content,
                reasoning,
                tool_calls,
                extension,
            } => {
                if !pending.is_empty()
                    || (content.as_ref().is_none_or(String::is_empty)
                        && reasoning.as_ref().is_none_or(String::is_empty)
                        && tool_calls.is_empty()
                        && extension.as_ref().is_none_or(serde_json::Map::is_empty))
                {
                    return Err(InferenceError::new(
                        InferenceErrorKind::InvalidMessages,
                        "invalid assistant history",
                    ));
                }
                if tool_calls.len() > 256 {
                    return Err(invalid("too many tool calls"));
                }
                for call in tool_calls {
                    if call.id.is_empty()
                        || call.id.len() > 256
                        || call.name.is_empty()
                        || call.name.len() > 64
                        || !seen.insert(call.id.clone())
                        || !call.arguments.is_object()
                    {
                        return Err(InferenceError::new(
                            InferenceErrorKind::InvalidMessages,
                            "invalid tool call history",
                        ));
                    }
                    pending.insert(call.id.clone());
                }
            }
            InferenceMessage::Tool { call_id, .. } => {
                if !pending.remove(call_id) {
                    return Err(InferenceError::new(
                        InferenceErrorKind::InvalidMessages,
                        "tool result has no matching pending call",
                    ));
                }
            }
            _ if !pending.is_empty() => {
                return Err(InferenceError::new(
                    InferenceErrorKind::InvalidMessages,
                    "tool result batch interrupted",
                ));
            }
            _ => {}
        }
    }
    if !pending.is_empty() {
        return Err(InferenceError::new(
            InferenceErrorKind::InvalidMessages,
            "tool results missing",
        ));
    }
    Ok(())
}

pub(crate) fn validate_media(data: &[InferenceMedia]) -> Result<()> {
    margatroid_message::validate_media(data)
        .map_err(|message| InferenceError::new(InferenceErrorKind::InvalidMessages, message))
}

pub(crate) fn build_request(
    mut input: DomainRequest,
    route: &ModelRoute,
) -> Result<ProviderHttpRequest> {
    input.session_extension =
        SessionSource::from_route(route).unwrap(input.session_extension.as_deref())?;
    let base_url = Url::parse(&route.base_url).map_err(|_| {
        InferenceError::new(InferenceErrorKind::InvalidModelRoute, "invalid base URL")
    })?;
    let vendor = serde_json::from_value::<Vendor>(json!(route.provider)).map_err(|_| {
        InferenceError::new(
            InferenceErrorKind::UnsupportedFormat,
            "unsupported provider",
        )
    })?;
    let format = serde_json::from_value::<ApiFormat>(json!(route.api_type)).map_err(|_| {
        InferenceError::new(
            InferenceErrorKind::UnsupportedFormat,
            "unsupported API format",
        )
    })?;
    let adapter = build_adapter(
        vendor,
        format,
        ProviderRouteInput {
            base_url: &base_url,
            api_key: &route.api_key,
            provider_config: route.provider_config.as_ref(),
            thinking: route.thinking.as_deref(),
            reasoning_effort: route.reasoning_effort.as_deref(),
        },
    )?;
    let request = adapter.process_request(adapter.encode(input)?)?;
    Ok(request)
}

impl ResponseAccumulator {
    pub fn accept(&mut self, fragment: ProviderFragment) -> Result<Option<(bool, String)>> {
        let size = match &fragment {
            ProviderFragment::Content(value)
            | ProviderFragment::Reasoning(value)
            | ProviderFragment::SessionExtension(value) => value.len(),
            ProviderFragment::Extension(value) => serde_json::to_vec(value)
                .map_err(|_| decode("invalid response extension"))?
                .len(),
            ProviderFragment::ToolCallDelta {
                id,
                name,
                arguments,
                ..
            } => id
                .as_ref()
                .map_or(0, String::len)
                .saturating_add(name.as_ref().map_or(0, String::len))
                .saturating_add(arguments.len()),
            _ => 0,
        };
        self.bytes = self
            .bytes
            .checked_add(size)
            .filter(|&bytes| bytes <= MAX_RESPONSE_BYTES)
            .ok_or_else(|| {
                InferenceError::new(
                    InferenceErrorKind::ResponseTooLarge,
                    "accepted response exceeds budget",
                )
            })?;
        match fragment {
            ProviderFragment::Content(value) => {
                self.content.push_str(&value);
                Ok(Some((false, value)))
            }
            ProviderFragment::Reasoning(value) => {
                self.reasoning.push_str(&value);
                Ok(Some((true, value)))
            }
            ProviderFragment::ToolCallDelta {
                index,
                id,
                name,
                arguments,
            } => {
                if index >= 256 {
                    return Err(decode("tool call index exceeds limit"));
                }
                let call = self.calls.entry(index).or_default();
                if let Some(id) = id {
                    call.id.push_str(&id);
                }
                if let Some(name) = name {
                    call.name.push_str(&name);
                }
                call.arguments.push_str(&arguments);
                if call.id.len() > 256
                    || call.name.len() > 64
                    || call.arguments.len() > MAX_MESSAGE_BYTES
                {
                    return Err(InferenceError::new(
                        InferenceErrorKind::ResponseTooLarge,
                        "tool call exceeds budget",
                    ));
                }
                Ok(None)
            }
            ProviderFragment::Extension(extension) => {
                self.extension = Some(extension);
                Ok(None)
            }
            ProviderFragment::SessionExtension(extension) => {
                self.session_extension = Some(extension);
                Ok(None)
            }
            ProviderFragment::Usage(usage) => {
                self.usage = Some(usage);
                Ok(None)
            }
            ProviderFragment::Finished(reason) => {
                if self.reason.replace(reason).is_some() {
                    return Err(decode("duplicate accepted terminal"));
                }
                Ok(None)
            }
        }
    }

    pub fn response(self) -> Result<InferenceResponse> {
        let reason = self
            .reason
            .ok_or_else(|| incomplete("stream lacks accepted terminal"))?;
        let mut seen = HashSet::new();
        let calls = self
            .calls
            .into_values()
            .map(|call| {
                let arguments = serde_json::from_str::<Value>(&call.arguments)
                    .map_err(|_| incomplete("incomplete tool arguments"))?;
                if call.id.is_empty() {
                    return Err(incomplete("tool call has empty id"));
                }
                if call.name.is_empty() {
                    return Err(incomplete("tool call has empty name"));
                }
                if !seen.insert(call.id.clone()) {
                    return Err(InferenceError::new(
                        InferenceErrorKind::ResponseIncomplete,
                        format!("duplicate tool call id={}", tool_call_diagnostic(&call.id)),
                    ));
                }
                if !arguments.is_object() {
                    return Err(incomplete("tool call arguments must be an object"));
                }
                Ok(InferenceToolCall {
                    id: call.id,
                    name: call.name,
                    arguments,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if reason == InferenceStopReason::ToolCalls && calls.is_empty() {
            return Err(incomplete("tool terminal has no calls"));
        }
        if self.content.is_empty()
            && calls.is_empty()
            && !matches!(
                reason,
                InferenceStopReason::Length | InferenceStopReason::ContentFilter
            )
        {
            return Err(incomplete("response has no content or tool calls"));
        }
        Ok(InferenceResponse {
            content: (!self.content.is_empty()).then_some(self.content),
            reasoning: (!self.reasoning.is_empty()).then_some(self.reasoning),
            tool_calls: calls,
            extension: self.extension,
            session_extension: self.session_extension,
            usage: self.usage,
            stop_reason: reason,
        })
    }
}

fn tool_call_diagnostic(value: &str) -> String {
    const MAX_ESCAPED_BYTES: usize = 128;
    let mut escaped = String::from("\"");
    for character in value.chars() {
        let part = character.escape_debug().to_string();
        if escaped.len() + part.len() > MAX_ESCAPED_BYTES - 4 {
            escaped.push_str("...");
            break;
        }
        escaped.push_str(&part);
    }
    escaped.push('"');
    escaped
}

#[cfg(test)]
#[path = "../tests/internal/call_validation.rs"]
mod call_validation_tests;

fn event_string<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .ok_or_else(|| decode("missing event string field"))
}

fn event_index(value: &Value, key: &str) -> Result<usize> {
    value[key]
        .as_u64()
        .filter(|&index| index < 256)
        .map(|index| index as usize)
        .ok_or_else(|| decode("missing or invalid event index"))
}

fn supported_messages_block(kind: &str) -> bool {
    matches!(kind, "text" | "thinking" | "redacted_thinking" | "tool_use")
}

fn known_messages_event(kind: &str) -> bool {
    matches!(
        kind,
        "ping"
            | "message_start"
            | "content_block_start"
            | "content_block_delta"
            | "content_block_stop"
            | "message_delta"
            | "message_stop"
            | "error"
    )
}

fn supported_response_item(kind: &str) -> bool {
    matches!(kind, "message" | "reasoning" | "function_call")
}

fn known_responses_event(kind: &str) -> bool {
    matches!(
        kind,
        "response.created"
            | "response.queued"
            | "response.in_progress"
            | "response.output_item.added"
            | "response.output_item.done"
            | "response.output_text.delta"
            | "response.output_text.done"
            | "response.refusal.delta"
            | "response.refusal.done"
            | "response.reasoning_summary_text.delta"
            | "response.reasoning_summary_text.done"
            | "response.reasoning_text.delta"
            | "response.reasoning_text.done"
            | "response.function_call_arguments.delta"
            | "response.function_call_arguments.done"
            | "response.completed"
            | "response.incomplete"
            | "response.content_part.added"
            | "response.content_part.done"
            | "response.reasoning_summary_part.added"
            | "response.reasoning_summary_part.done"
            | "response.metadata"
            | "response.done"
            | "response.failed"
            | "error"
    )
}

fn responses_event_name(kind: &str) -> &str {
    if kind.len() <= 128
        && kind.starts_with("response.")
        && kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    {
        kind
    } else {
        "<invalid event name>"
    }
}

fn hash_matches(hash: &Sha256, text: &str) -> bool {
    hash.clone().finalize() == Sha256::digest(text.as_bytes())
}

fn stop_reason(format: ApiFormat, value: &str) -> Result<InferenceStopReason> {
    match (format, value) {
        (ApiFormat::ChatCompletions, "stop")
        | (ApiFormat::Messages, "end_turn" | "stop_sequence") => Ok(InferenceStopReason::Completed),
        (ApiFormat::ChatCompletions, "tool_calls") | (ApiFormat::Messages, "tool_use") => {
            Ok(InferenceStopReason::ToolCalls)
        }
        (ApiFormat::ChatCompletions, "length")
        | (ApiFormat::Messages, "max_tokens" | "model_context_window_exceeded")
        | (ApiFormat::Responses, "max_output_tokens" | "model_context_window_exceeded") => {
            Ok(InferenceStopReason::Length)
        }
        (ApiFormat::ChatCompletions, "content_filter")
        | (ApiFormat::Messages, "refusal")
        | (ApiFormat::Responses, "content_filter") => Ok(InferenceStopReason::ContentFilter),
        _ => Err(decode("unsupported stop reason for API format")),
    }
}

impl FormatDecoder {
    pub fn new(format: ApiFormat) -> Self {
        Self {
            format,
            codex_events: false,
            recent_response_events: VecDeque::new(),
            response_start: None,
            diagnostics: Arc::default(),
            buffer: vec![],
            data: vec![],
            event: String::new(),
            bytes: 0,
            started: false,
            terminal: false,
            reason: None,
            blocks: BTreeMap::new(),
            usage: InferenceUsage {
                input_tokens: 0,
                output_tokens: 0,
                cache_hit_tokens: None,
            },
            refused: false,
        }
    }

    #[cfg(test)]
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>> {
        self.push_with(chunk, |_, _| Ok(false))
    }

    fn push_with(
        &mut self,
        chunk: &[u8],
        mut consume_event: impl FnMut(&str, &mut Value) -> Result<bool>,
    ) -> Result<Vec<ProviderFragment>> {
        self.validate_format()?;
        self.bytes = self.bytes.saturating_add(chunk.len());
        if self.bytes > MAX_RESPONSE_BYTES {
            return Err(InferenceError::new(
                InferenceErrorKind::ResponseTooLarge,
                "provider response exceeds budget",
            ));
        }
        self.buffer.extend_from_slice(chunk);
        let mut output = Vec::new();
        while let Some(index) = self.buffer.iter().position(|&byte| byte == b'\n') {
            let line = self.buffer.drain(..=index).collect::<Vec<_>>();
            output.extend(self.line_with(&line[..line.len() - 1], &mut consume_event)?);
        }
        if self.buffer.len().saturating_add(self.data.len()) > MAX_MESSAGE_BYTES {
            return Err(InferenceError::new(
                InferenceErrorKind::ResponseTooLarge,
                "SSE event exceeds budget",
            ));
        }
        Ok(output)
    }

    #[cfg(test)]
    pub fn finish(self) -> Result<Vec<ProviderFragment>> {
        self.finish_with(|_, _| Ok(false))
    }

    fn finish_with(
        mut self,
        mut consume_event: impl FnMut(&str, &mut Value) -> Result<bool>,
    ) -> Result<Vec<ProviderFragment>> {
        self.validate_format()?;
        let mut output = Vec::new();
        if !self.buffer.is_empty() {
            let line = std::mem::take(&mut self.buffer);
            output.extend(self.line_with(&line, &mut consume_event)?);
        }
        output.extend(self.dispatch_with(&mut consume_event)?);
        if !self.terminal {
            return Err(incomplete("provider stream ended without terminal event"));
        }
        Ok(output)
    }

    fn line_with(
        &mut self,
        line: &[u8],
        consume_event: &mut dyn FnMut(&str, &mut Value) -> Result<bool>,
    ) -> Result<Vec<ProviderFragment>> {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            return self.dispatch_with(consume_event);
        }
        if line.starts_with(b":") {
            return Ok(vec![]);
        }
        if let Some(data) = line.strip_prefix(b"data:") {
            if !self.data.is_empty() {
                self.data.push(b'\n');
            }
            self.data
                .extend_from_slice(data.strip_prefix(b" ").unwrap_or(data));
        } else if let Some(event) = line.strip_prefix(b"event:") {
            self.event = std::str::from_utf8(event.strip_prefix(b" ").unwrap_or(event))
                .map_err(|_| decode("invalid SSE event name"))?
                .to_owned();
        }
        if self.data.len().saturating_add(self.event.len()) > MAX_MESSAGE_BYTES {
            return Err(InferenceError::new(
                InferenceErrorKind::ResponseTooLarge,
                "SSE event exceeds budget",
            ));
        }
        Ok(vec![])
    }

    fn dispatch_with(
        &mut self,
        consume_event: &mut dyn FnMut(&str, &mut Value) -> Result<bool>,
    ) -> Result<Vec<ProviderFragment>> {
        let data = std::mem::take(&mut self.data);
        let event = std::mem::take(&mut self.event);
        if data.is_empty() {
            return Ok(vec![]);
        }
        if self.terminal && self.format == ApiFormat::ChatCompletions {
            return Err(decode("data after provider terminal"));
        }
        if self.format == ApiFormat::ChatCompletions && data == b"[DONE]" {
            if !self.started {
                return Err(incomplete("Chat DONE before a choice"));
            }
            let reason = self
                .reason
                .clone()
                .ok_or_else(|| incomplete("Chat DONE lacks finish_reason"))?;
            self.terminal = true;
            return Ok(vec![ProviderFragment::Finished(reason)]);
        }
        let mut value: Value =
            serde_json::from_slice(&data).map_err(|_| decode("invalid provider SSE JSON"))?;
        if self.format == ApiFormat::ChatCompletions {
            if consume_event("chat.completion.chunk", &mut value)? {
                return Ok(vec![]);
            }
            return self.chat_event(&value);
        }
        let mut kind = event_string(&value, "type")?.to_owned();
        if !event.is_empty() && event != kind {
            return Err(decode("SSE event and payload type disagree"));
        }
        if self.format == ApiFormat::Responses {
            let name = responses_event_name(&kind);
            if self.recent_response_events.back().map(String::as_str) != Some(name) {
                if self.recent_response_events.len() == 8 {
                    self.recent_response_events.pop_front();
                }
                self.recent_response_events.push_back(name.to_owned());
            }
        }
        if self.terminal {
            if self.format == ApiFormat::Responses && !known_responses_event(&kind) {
                self.report_response_behavior(&kind, &value, "unknown event after terminal");
                return Ok(vec![]);
            }
            if self.format == ApiFormat::Messages && !known_messages_event(&kind) {
                self.report_messages_behavior(&kind, "unknown event after terminal");
                return Ok(vec![]);
            }
            return Err(decode("data after provider terminal"));
        }
        if self.codex_events && kind == "response.done" {
            kind = match value["response"]["status"].as_str() {
                Some("completed") => "response.completed",
                Some("incomplete") => "response.incomplete",
                Some("failed" | "cancelled") => return Err(decode("Codex response failed")),
                _ => return Err(decode("invalid Codex terminal status")),
            }
            .into();
            value["type"] = json!(kind);
        }
        // A provider can reject a request before creating a response. Preserve its
        // typed error details through the selected vendor's policy in that case.
        if matches!(kind.as_str(), "error" | "response.failed") && consume_event(&kind, &mut value)?
        {
            return Ok(vec![]);
        }
        if self.format == ApiFormat::Responses && !self.started && kind != "response.created" {
            if !known_responses_event(&kind)
                || matches!(kind.as_str(), "response.queued" | "response.in_progress")
            {
                self.report_response_behavior(&kind, &value, "event before response.created");
                return Ok(vec![]);
            }
            return Err(decode("Responses event before response.created"));
        }
        // Observe even provider-consumed metadata: it binds the stream to its ID.
        if kind != "response.created" {
            if let Some(start) = &mut self.response_start {
                start.observe(&kind, &value)?;
            }
        }
        if consume_event(&kind, &mut value)? {
            return Ok(vec![]);
        }
        if kind == "error" || kind == "response.failed" {
            return Err(decode("provider reported stream failure"));
        }
        match self.format {
            ApiFormat::Messages => self.messages_event(&kind, &value),
            ApiFormat::Responses => self.responses_event(&kind, &value),
            ApiFormat::ChatCompletions => Err(decode("Chat event reached non-Chat dispatch")),
            ApiFormat::GenerateContent | ApiFormat::Converse | ApiFormat::PiMessages => {
                Err(decode("standard decoder does not support this API format"))
            }
        }
    }

    fn validate_format(&self) -> Result<()> {
        match self.format {
            ApiFormat::ChatCompletions | ApiFormat::Messages | ApiFormat::Responses => Ok(()),
            ApiFormat::GenerateContent | ApiFormat::Converse | ApiFormat::PiMessages => {
                Err(decode("standard decoder does not support this API format"))
            }
        }
    }

    fn chat_event(&mut self, value: &Value) -> Result<Vec<ProviderFragment>> {
        if value.get("error").is_some() {
            return Err(decode("provider reported Chat error"));
        }
        let mut output = Vec::new();
        if let Some(usage) = value.get("usage").filter(|usage| !usage.is_null()) {
            let input_tokens = usage
                .get("prompt_tokens")
                .or_else(|| usage.get("input_tokens"))
                .and_then(Value::as_u64)
                .ok_or_else(|| decode("invalid input token usage"))?;
            let output_tokens = usage
                .get("completion_tokens")
                .or_else(|| usage.get("output_tokens"))
                .and_then(Value::as_u64)
                .ok_or_else(|| decode("invalid output token usage"))?;
            let cached = usage
                .pointer("/prompt_tokens_details/cached_tokens")
                .or_else(|| usage.pointer("/input_tokens_details/cached_tokens"))
                .or_else(|| usage.get("prompt_cache_hit_tokens"));
            let cache_hit_tokens = cached
                .map(|value| value.as_u64().ok_or_else(|| decode("invalid cache usage")))
                .transpose()?;
            output.push(ProviderFragment::Usage(InferenceUsage {
                input_tokens,
                output_tokens,
                cache_hit_tokens,
            }));
        }
        let choices = value["choices"]
            .as_array()
            .ok_or_else(|| decode("Chat choices missing"))?;
        if choices.len() > 1 {
            return Err(decode("multiple Chat choices unsupported"));
        }
        for choice in choices {
            if choice
                .get("index")
                .is_some_and(|index| index.as_u64() != Some(0))
            {
                return Err(decode("unexpected Chat choice index"));
            }
            self.started = true;
            if let Some(previous) = &self.reason {
                let delta = choice.get("delta").or_else(|| choice.get("message"));
                let empty_delta = delta.is_some_and(|delta| {
                    delta.as_object().is_some_and(|fields| {
                        fields.iter().all(|(key, value)| match key.as_str() {
                            "content" | "reasoning" | "reasoning_content" => {
                                value.is_null() || value.as_str() == Some("")
                            }
                            "role" => value.is_null() || value.as_str() == Some("assistant"),
                            "tool_calls" => {
                                value.is_null() || value.as_array().is_some_and(Vec::is_empty)
                            }
                            _ => value.is_null(),
                        })
                    })
                });
                let repeated_reason = choice
                    .get("finish_reason")
                    .filter(|value| !value.is_null())
                    .map(|value| {
                        stop_reason(
                            ApiFormat::ChatCompletions,
                            value
                                .as_str()
                                .ok_or_else(|| decode("invalid finish_reason"))?,
                        )
                    })
                    .transpose()?;
                if !empty_delta || repeated_reason.is_some_and(|reason| reason != *previous) {
                    return Err(decode("Chat choice after finish_reason"));
                }
                continue;
            }
            let delta = choice
                .get("delta")
                .or_else(|| choice.get("message"))
                .ok_or_else(|| decode("Chat delta missing"))?;
            if let Some((_, text)) = selected_chat_reasoning(
                delta
                    .as_object()
                    .ok_or_else(|| decode("invalid Chat delta"))?,
            )? {
                output.push(ProviderFragment::Reasoning(text.to_owned()));
            }
            if let Some(text) = delta.get("content").filter(|value| !value.is_null()) {
                output.push(ProviderFragment::Content(
                    text.as_str()
                        .ok_or_else(|| decode("invalid Chat text"))?
                        .to_owned(),
                ));
            }
            if let Some(calls) = delta.get("tool_calls").filter(|value| !value.is_null()) {
                for call in calls
                    .as_array()
                    .ok_or_else(|| decode("invalid tool call deltas"))?
                {
                    let index = event_index(call, "index")?;
                    let id = call
                        .get("id")
                        .map(|value| {
                            value
                                .as_str()
                                .map(str::to_owned)
                                .ok_or_else(|| decode("invalid tool call id"))
                        })
                        .transpose()?;
                    let function = call.get("function");
                    let name = function
                        .and_then(|value| value.get("name"))
                        .map(|value| {
                            value
                                .as_str()
                                .map(str::to_owned)
                                .ok_or_else(|| decode("invalid tool name"))
                        })
                        .transpose()?;
                    let arguments = function
                        .and_then(|value| value.get("arguments"))
                        .map(|value| {
                            value
                                .as_str()
                                .map(str::to_owned)
                                .ok_or_else(|| decode("invalid tool arguments delta"))
                        })
                        .transpose()?
                        .unwrap_or_default();
                    output.push(ProviderFragment::ToolCallDelta {
                        index,
                        id,
                        name,
                        arguments,
                    });
                }
            }
            if let Some(reason) = choice.get("finish_reason").filter(|value| !value.is_null()) {
                self.reason = Some(stop_reason(
                    ApiFormat::ChatCompletions,
                    reason
                        .as_str()
                        .ok_or_else(|| decode("invalid finish_reason"))?,
                )?);
            }
        }
        Ok(output)
    }

    fn messages_usage(&mut self, value: &Value) -> Result<ProviderFragment> {
        if !value.is_object() {
            return Err(decode("Messages usage missing"));
        }
        let mut input_changed = false;
        if let Some(input) = value.get("input_tokens") {
            self.usage.input_tokens = input
                .as_u64()
                .ok_or_else(|| decode("invalid input usage"))?;
            input_changed = true;
        }
        if let Some(output) = value.get("output_tokens") {
            self.usage.output_tokens = output
                .as_u64()
                .ok_or_else(|| decode("invalid output usage"))?;
        }
        if let Some(cached) = value.get("cache_read_input_tokens") {
            self.usage.cache_hit_tokens = Some(
                cached
                    .as_u64()
                    .ok_or_else(|| decode("invalid cache usage"))?,
            );
        }
        if input_changed {
            let created = value
                .get("cache_creation_input_tokens")
                .map(|value| {
                    value
                        .as_u64()
                        .ok_or_else(|| decode("invalid cache creation usage"))
                })
                .transpose()?
                .unwrap_or(0);
            self.usage.input_tokens = self
                .usage
                .input_tokens
                .checked_add(self.usage.cache_hit_tokens.unwrap_or(0))
                .and_then(|value| value.checked_add(created))
                .ok_or_else(|| decode("token usage overflow"))?;
        }
        Ok(ProviderFragment::Usage(self.usage.clone()))
    }

    fn report_messages_behavior(&self, kind: &str, subject: &str) {
        let name = protocol_diagnostic_name(kind);
        report_provider_diagnostic(&self.diagnostics, format!("messages:{name}:{subject}"), format!("unconverted Messages behavior: {subject}; event={name}; continuing supported output"));
    }

    fn messages_event(&mut self, kind: &str, value: &Value) -> Result<Vec<ProviderFragment>> {
        if !known_messages_event(kind) {
            self.report_messages_behavior(kind, "unknown event");
            return Ok(vec![]);
        }
        if kind == "ping" {
            return Ok(vec![]);
        }
        if kind == "message_start" {
            if self.started
                || value["message"]["role"] != "assistant"
                || !value["message"]["content"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
            {
                return Err(decode("invalid Messages start"));
            }
            self.started = true;
            return Ok(vec![self.messages_usage(&value["message"]["usage"])?]);
        }
        if !self.started {
            return Err(decode("Messages event before start"));
        }
        match kind {
            "content_block_start" => {
                if self.reason.is_some() {
                    return Err(decode("content after message_delta"));
                }
                let index = event_index(value, "index")?;
                let block = &value["content_block"];
                let kind = event_string(block, "type")?.to_owned();
                let mut state = BlockState {
                    kind: kind.clone(),
                    ..Default::default()
                };
                let mut output = Vec::new();
                match kind.as_str() {
                    "text" => output.push(ProviderFragment::Content(
                        event_string(block, "text")?.to_owned(),
                    )),
                    "thinking" => {
                        let thinking = event_string(block, "thinking")?;
                        output.push(ProviderFragment::Reasoning(thinking.to_owned()));
                    }
                    "redacted_thinking" => {
                        event_string(block, "data")?;
                    }
                    "tool_use" => {
                        state.id = event_string(block, "id")?.to_owned();
                        state.name = event_string(block, "name")?.to_owned();
                        if !block["input"].is_object() {
                            return Err(decode("invalid Messages tool input"));
                        }
                        let arguments = if block["input"] == json!({}) {
                            String::new()
                        } else {
                            state.has_arguments = true;
                            block["input"].to_string()
                        };
                        output.push(ProviderFragment::ToolCallDelta {
                            index,
                            id: Some(state.id.clone()),
                            name: Some(state.name.clone()),
                            arguments,
                        });
                    }
                    _ => {
                        self.report_messages_behavior(
                            "content_block_start",
                            &format!("unsupported block type={}", protocol_diagnostic_name(&kind)),
                        );
                        state.kind = protocol_diagnostic_name(&kind).to_owned();
                    }
                }
                if self.blocks.insert(index, state).is_some() {
                    return Err(decode("duplicate Messages block"));
                }
                Ok(output)
            }
            "content_block_delta" => {
                let index = event_index(value, "index")?;
                let declared = self
                    .blocks
                    .get(&index)
                    .ok_or_else(|| decode("delta for unknown Messages block"))?;
                if declared.closed {
                    return Err(decode("delta for closed Messages block"));
                }
                let delta_kind = event_string(&value["delta"], "type")?;
                if !matches!(
                    delta_kind,
                    "text_delta" | "thinking_delta" | "signature_delta" | "input_json_delta"
                ) || self
                    .blocks
                    .get(&index)
                    .is_some_and(|block| !supported_messages_block(&block.kind))
                {
                    self.report_messages_behavior(
                        kind,
                        &format!(
                            "unsupported delta type={}",
                            protocol_diagnostic_name(delta_kind)
                        ),
                    );
                    return Ok(vec![]);
                }
                let state = self
                    .blocks
                    .get_mut(&index)
                    .ok_or_else(|| decode("delta for unknown Messages block"))?;
                if state.closed {
                    return Err(decode("delta for closed Messages block"));
                }
                let delta = &value["delta"];
                match (event_string(delta, "type")?, state.kind.as_str()) {
                    ("text_delta", "text") => Ok(vec![ProviderFragment::Content(
                        event_string(delta, "text")?.to_owned(),
                    )]),
                    ("thinking_delta", "thinking") => {
                        let text = event_string(delta, "thinking")?;
                        Ok(vec![ProviderFragment::Reasoning(text.to_owned())])
                    }
                    ("signature_delta", "thinking") => {
                        event_string(delta, "signature")?;
                        Ok(vec![])
                    }
                    ("input_json_delta", "tool_use") => {
                        state.has_arguments = true;
                        Ok(vec![ProviderFragment::ToolCallDelta {
                            index,
                            id: None,
                            name: None,
                            arguments: event_string(delta, "partial_json")?.to_owned(),
                        }])
                    }
                    _ => Err(decode("Messages delta does not match block type")),
                }
            }
            "content_block_stop" => {
                let index = event_index(value, "index")?;
                let state = self
                    .blocks
                    .get_mut(&index)
                    .ok_or_else(|| decode("stop for unknown Messages block"))?;
                if state.closed {
                    return Err(decode("duplicate Messages block stop"));
                }
                state.closed = true;
                if state.kind == "tool_use" && !state.has_arguments {
                    return Ok(vec![ProviderFragment::ToolCallDelta {
                        index,
                        id: None,
                        name: None,
                        arguments: "{}".into(),
                    }]);
                }
                Ok(vec![])
            }
            "message_delta" => {
                if self.reason.is_some()
                    || self
                        .blocks
                        .values()
                        .any(|block| supported_messages_block(&block.kind) && !block.closed)
                {
                    return Err(decode("message_delta before block completion or duplicate"));
                }
                self.reason = Some(stop_reason(
                    ApiFormat::Messages,
                    event_string(&value["delta"], "stop_reason")?,
                )?);
                Ok(vec![self.messages_usage(&value["usage"])?])
            }
            "message_stop" => {
                if self
                    .blocks
                    .values()
                    .any(|block| supported_messages_block(&block.kind) && !block.closed)
                {
                    return Err(incomplete("Messages terminal with open blocks"));
                }
                let reason = self
                    .reason
                    .clone()
                    .ok_or_else(|| incomplete("Messages terminal without stop_reason"))?;
                self.terminal = true;
                Ok(vec![ProviderFragment::Finished(reason)])
            }
            _ => Err(decode("unsupported Messages event")),
        }
    }

    fn report_response_behavior(&self, kind: &str, value: &Value, subject: &str) {
        let fields = [
            "sequence_number",
            "output_index",
            "content_index",
            "item_id",
            "delta",
            "audio",
            "transcript",
            "text",
            "response",
            "item",
            "part",
        ]
        .map(|key| {
            let shape = match value.get(key) {
                None => "absent".to_owned(),
                Some(Value::Null) => "null".to_owned(),
                Some(Value::Bool(_)) => "bool".to_owned(),
                Some(Value::Number(_)) => "number".to_owned(),
                Some(Value::String(text)) => format!("string(bytes={})", text.len()),
                Some(Value::Array(items)) => format!("array(len={})", items.len()),
                Some(Value::Object(fields)) => format!("object(len={})", fields.len()),
            };
            format!("{key}={shape}")
        })
        .join(",");
        let mut messages = 0;
        let mut reasoning = 0;
        let mut calls = 0;
        let mut open = 0;
        for block in self.blocks.values() {
            match block.kind.as_str() {
                "message" => messages += 1,
                "reasoning" => reasoning += 1,
                "function_call" => calls += 1,
                _ => {}
            }
            open += usize::from(!block.closed);
        }
        report_provider_diagnostic(
            &self.diagnostics,
            format!("{}:{subject}", responses_event_name(kind)),
            format!(
                "unconverted Responses behavior: {subject}; event={}; recent=[{}]; output_items(message={messages},reasoning={reasoning},function_call={calls},open={open}); fields=[{fields}]; continuing supported output",
                responses_event_name(kind),
                self.recent_response_events.iter().map(String::as_str).collect::<Vec<_>>().join(",")
            ),
        );
    }

    fn response_created(&mut self, value: &Value) -> Result<()> {
        let mut next = ResponseStart::new(value);
        let Some(first) = &self.response_start else {
            self.response_start = Some(next);
            self.started = true;
            return Ok(());
        };
        let safe = self.blocks.is_empty()
            && first.prelude != Prelude::Sealed
            && next.prelude != Prelude::Sealed;
        let replay = safe && first.fingerprint == next.fingerprint;
        let handoff = safe
            && first.prelude == Prelude::Queued
            && first.id != next.id
            && first.status.as_deref() == Some("queued")
            && next.status.as_deref() == Some("in_progress");
        let action = if replay {
            "ignore_replay"
        } else if handoff {
            "queued_handoff"
        } else {
            "reject"
        };
        let recent = self
            .recent_response_events
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(",");
        let calls = self.blocks.values().any(|b| b.kind == "function_call");
        let text = self
            .blocks
            .values()
            .any(|b| b.kind == "message" && !hash_matches(&b.text, ""));
        let reasoning = self.blocks.values().any(|b| {
            b.kind == "reasoning" && (!hash_matches(&b.text, "") || !hash_matches(&b.reasoning, ""))
        });
        report_provider_diagnostic(
            &self.diagnostics,
            format!("duplicate response.created:{action}"),
            format!(
                "duplicate response.created; action={action}; first=[{}]; next=[{}]; elapsed_ms={}; \
                 recent=[{recent}]; output_items={}; text={text}; reasoning={reasoning}; function_call={calls}",
                first.describe(), next.describe(), first.at.elapsed().as_millis(), self.blocks.len(),
            ),
        );
        if handoff {
            next.switched = true;
            next.prelude = Prelude::Sealed;
            self.response_start = Some(next);
        } else if !replay {
            return Err(decode("duplicate response.created"));
        }
        Ok(())
    }

    fn responses_event(&mut self, kind: &str, value: &Value) -> Result<Vec<ProviderFragment>> {
        if kind == "response.created" {
            self.response_created(value)?;
            return Ok(vec![]);
        }
        match kind {
            "response.queued" | "response.in_progress" => Ok(vec![]),
            "response.output_item.added" => {
                let index = event_index(value, "output_index")?;
                let item = &value["item"];
                let kind = event_string(item, "type")?;
                if !supported_response_item(kind) {
                    if self.blocks.contains_key(&index) {
                        return Err(decode("duplicate Responses output index"));
                    }
                    self.report_response_behavior(
                        "response.output_item.added",
                        value,
                        &format!(
                            "unsupported output item type={}",
                            protocol_diagnostic_name(kind)
                        ),
                    );
                    self.blocks.insert(
                        index,
                        BlockState {
                            kind: protocol_diagnostic_name(kind).to_owned(),
                            ..Default::default()
                        },
                    );
                    return Ok(vec![]);
                }
                if item
                    .get("content")
                    .is_some_and(|parts| !parts.as_array().is_some_and(Vec::is_empty))
                    || item
                        .get("summary")
                        .is_some_and(|parts| !parts.as_array().is_some_and(Vec::is_empty))
                {
                    return Err(decode("initial output item bypasses streamed deltas"));
                }
                let mut state = BlockState {
                    kind: kind.to_owned(),
                    ..Default::default()
                };
                let mut output = Vec::new();
                if kind == "reasoning" {
                    state.id = event_string(item, "id")?.to_owned();
                }
                if kind == "function_call" {
                    state.id = event_string(item, "call_id")?.to_owned();
                    state.name = event_string(item, "name")?.to_owned();
                    let arguments = event_string(item, "arguments")?.to_owned();
                    state.arguments.update(arguments.as_bytes());
                    output.push(ProviderFragment::ToolCallDelta {
                        index,
                        id: Some(state.id.clone()),
                        name: Some(state.name.clone()),
                        arguments,
                    });
                }
                if self.blocks.insert(index, state).is_some() {
                    return Err(decode("duplicate Responses output index"));
                }
                Ok(output)
            }
            "response.output_text.delta"
            | "response.refusal.delta"
            | "response.reasoning_summary_text.delta"
            | "response.reasoning_text.delta" => {
                let index = event_index(value, "output_index")?;
                if self
                    .blocks
                    .get(&index)
                    .is_some_and(|block| !supported_response_item(&block.kind))
                {
                    self.report_response_behavior(kind, value, "delta for unsupported output item");
                    return Ok(vec![]);
                }
                let block = self
                    .blocks
                    .get_mut(&index)
                    .ok_or_else(|| decode("delta for unknown Responses item"))?;
                let reasoning = kind.contains("reasoning");
                if block.closed
                    || (reasoning && block.kind != "reasoning")
                    || (!reasoning && block.kind != "message")
                {
                    return Err(decode("Responses text delta does not match item"));
                }
                let text = event_string(value, "delta")?;
                if kind == "response.reasoning_text.delta" {
                    block.reasoning.update(text.as_bytes());
                } else {
                    block.text.update(text.as_bytes());
                }
                if kind == "response.refusal.delta" {
                    self.refused = true;
                }
                Ok(vec![if reasoning {
                    ProviderFragment::Reasoning(text.to_owned())
                } else {
                    ProviderFragment::Content(text.to_owned())
                }])
            }
            "response.function_call_arguments.delta" => {
                let index = event_index(value, "output_index")?;
                if self
                    .blocks
                    .get(&index)
                    .is_some_and(|block| !supported_response_item(&block.kind))
                {
                    self.report_response_behavior(kind, value, "delta for unsupported output item");
                    return Ok(vec![]);
                }
                let block = self
                    .blocks
                    .get_mut(&index)
                    .ok_or_else(|| decode("arguments for unknown Responses item"))?;
                if block.closed || block.kind != "function_call" {
                    return Err(decode("Responses arguments do not match item"));
                }
                let arguments = event_string(value, "delta")?.to_owned();
                block.arguments.update(arguments.as_bytes());
                Ok(vec![ProviderFragment::ToolCallDelta {
                    index,
                    id: None,
                    name: None,
                    arguments,
                }])
            }
            "response.function_call_arguments.done" => {
                let index = event_index(value, "output_index")?;
                if self
                    .blocks
                    .get(&index)
                    .is_some_and(|block| !supported_response_item(&block.kind))
                {
                    self.report_response_behavior(
                        kind,
                        value,
                        "completion for unsupported output item",
                    );
                    return Ok(vec![]);
                }
                let block = self
                    .blocks
                    .get(&event_index(value, "output_index")?)
                    .ok_or_else(|| decode("arguments done for unknown item"))?;
                if block.closed
                    || block.kind != "function_call"
                    || !hash_matches(&block.arguments, event_string(value, "arguments")?)
                {
                    return Err(decode("Responses completed arguments disagree with deltas"));
                }
                Ok(vec![])
            }
            "response.output_item.done" => {
                let index = event_index(value, "output_index")?;
                let item = &value["item"];
                let item_kind = event_string(item, "type")?;
                if !supported_response_item(item_kind) {
                    self.report_response_behavior(
                        kind,
                        value,
                        &format!(
                            "unsupported output item type={}",
                            protocol_diagnostic_name(item_kind)
                        ),
                    );
                    if let Some(block) = self.blocks.get_mut(&index) {
                        if supported_response_item(&block.kind) {
                            return Err(decode("Responses item changed to unsupported type"));
                        }
                        block.closed = true;
                    }
                    return Ok(vec![]);
                }
                let block = self
                    .blocks
                    .get_mut(&index)
                    .ok_or_else(|| decode("completion for unknown Responses item"))?;
                if block.closed || item["type"] != block.kind {
                    return Err(decode("invalid Responses item completion"));
                }
                if block.kind == "function_call"
                    && (item["call_id"] != block.id
                        || item["name"] != block.name
                        || !hash_matches(&block.arguments, event_string(item, "arguments")?))
                {
                    return Err(decode("Responses completed call disagrees with deltas"));
                }
                let mut unsupported_parts = Vec::new();
                if block.kind == "message" || block.kind == "reasoning" {
                    let channels = if block.kind == "message" {
                        vec![("content", &block.text)]
                    } else {
                        vec![("summary", &block.text), ("content", &block.reasoning)]
                    };
                    for (channel, streamed) in channels {
                        let mut digest = Sha256::new();
                        if let Some(parts) = item.get(channel) {
                            for part in parts
                                .as_array()
                                .ok_or_else(|| decode("invalid completed content parts"))?
                            {
                                let field = match (
                                    block.kind.as_str(),
                                    channel,
                                    event_string(part, "type")?,
                                ) {
                                    ("message", "content", "output_text")
                                    | ("reasoning", "summary", "summary_text")
                                    | ("reasoning", "content", "reasoning_text") => "text",
                                    ("message", "content", "refusal") => "refusal",
                                    (_, _, part_kind)
                                        if matches!(
                                            part_kind,
                                            "output_text"
                                                | "refusal"
                                                | "summary_text"
                                                | "reasoning_text"
                                        ) =>
                                    {
                                        return Err(decode(
                                            "Responses content part does not match item",
                                        ));
                                    }
                                    (_, _, part_kind) => {
                                        unsupported_parts.push((
                                            protocol_diagnostic_name(part_kind).to_owned(),
                                            part,
                                        ));
                                        continue;
                                    }
                                };
                                digest.update(event_string(part, field)?.as_bytes());
                            }
                        }
                        if digest.finalize() != streamed.clone().finalize() {
                            return Err(decode("completed Responses text disagrees with deltas"));
                        }
                    }
                }
                block.closed = true;
                if block.kind == "reasoning" && item["id"] != block.id {
                    return Err(decode("reasoning item identity changed"));
                }
                for (part_kind, part) in unsupported_parts {
                    self.report_response_behavior(
                        kind,
                        part,
                        &format!("unsupported content part type={part_kind}"),
                    );
                }
                Ok(vec![])
            }
            "response.completed" | "response.incomplete" => {
                if let Some(items) = value["response"]["output"].as_array() {
                    for item in items {
                        let item_kind = event_string(item, "type")?;
                        if !supported_response_item(item_kind) {
                            self.report_response_behavior(
                                kind,
                                item,
                                &format!(
                                    "unsupported terminal output item type={}",
                                    protocol_diagnostic_name(item_kind)
                                ),
                            );
                            continue;
                        }
                        for channel in ["content", "summary"] {
                            if let Some(parts) = item[channel].as_array() {
                                for part in parts {
                                    let part_kind = event_string(part, "type")?;
                                    if !matches!(
                                        part_kind,
                                        "output_text"
                                            | "refusal"
                                            | "summary_text"
                                            | "reasoning_text"
                                    ) {
                                        self.report_response_behavior(
                                            kind,
                                            part,
                                            &format!(
                                                "unsupported terminal content part type={}",
                                                protocol_diagnostic_name(part_kind)
                                            ),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                if self
                    .blocks
                    .values()
                    .any(|block| supported_response_item(&block.kind) && !block.closed)
                {
                    return Err(incomplete("Responses terminal has open output items"));
                }
                let response = &value["response"];
                let expected = if kind == "response.completed" {
                    "completed"
                } else {
                    "incomplete"
                };
                if response["status"] != expected {
                    return Err(decode("Responses terminal status mismatch"));
                }
                let reason = if kind == "response.incomplete" {
                    stop_reason(
                        ApiFormat::Responses,
                        event_string(&response["incomplete_details"], "reason")?,
                    )?
                } else if self.refused {
                    InferenceStopReason::ContentFilter
                } else if self
                    .blocks
                    .values()
                    .any(|block| block.kind == "function_call")
                {
                    InferenceStopReason::ToolCalls
                } else {
                    InferenceStopReason::Completed
                };
                let mut output = Vec::new();
                if let Some(usage) = response.get("usage").filter(|usage| !usage.is_null()) {
                    let input_tokens = usage["input_tokens"]
                        .as_u64()
                        .ok_or_else(|| decode("invalid Responses input usage"))?;
                    let output_tokens = usage["output_tokens"]
                        .as_u64()
                        .ok_or_else(|| decode("invalid Responses output usage"))?;
                    let cache_hit_tokens = usage
                        .pointer("/input_tokens_details/cached_tokens")
                        .map(|value| {
                            value
                                .as_u64()
                                .ok_or_else(|| decode("invalid Responses cached token usage"))
                        })
                        .transpose()?;
                    output.push(ProviderFragment::Usage(InferenceUsage {
                        input_tokens,
                        output_tokens,
                        cache_hit_tokens,
                    }));
                }
                self.terminal = true;
                output.push(ProviderFragment::Finished(reason));
                Ok(output)
            }
            "response.content_part.added"
            | "response.content_part.done"
            | "response.output_text.done"
            | "response.reasoning_summary_part.added"
            | "response.reasoning_summary_part.done"
            | "response.reasoning_summary_text.done"
            | "response.reasoning_text.done"
            | "response.refusal.done" => {
                let block = self
                    .blocks
                    .get(&event_index(value, "output_index")?)
                    .ok_or_else(|| decode("event for unknown Responses item"))?;
                if !supported_response_item(&block.kind) {
                    self.report_response_behavior(kind, value, "event for unsupported output item");
                    return Ok(vec![]);
                }
                if block.closed {
                    return Err(decode("event for closed Responses item"));
                }
                if let Some(part) = value.get("part") {
                    let part_kind = event_string(part, "type")?;
                    if !matches!(
                        part_kind,
                        "output_text" | "refusal" | "summary_text" | "reasoning_text"
                    ) {
                        self.report_response_behavior(
                            kind,
                            part,
                            &format!(
                                "unsupported content part type={}",
                                protocol_diagnostic_name(part_kind)
                            ),
                        );
                    }
                }
                Ok(vec![])
            }
            _ => {
                self.report_response_behavior(kind, value, "unknown event");
                Ok(vec![])
            }
        }
    }
}

#[cfg(test)]
#[path = "../tests/internal/adapters.rs"]
mod adapter_tests;

#[cfg(test)]
mod opaque_assistant_tests {
    use super::*;

    #[test]
    fn prefixes_match_original_domain_json_without_top_level_extension() {
        let messages: Vec<InferenceMessage> = serde_json::from_value(json!([
            {"type":"system","content":"规则","extension":{}},
            {"type":"user","content":"问","data":[{"media_type":"image/png","data":"AQ=="}]},
            {"type":"assistant","extension":{"items":[1]},"tool_calls":[
                {"id":"a","name":"read","arguments":{"extension":true}}
            ]},
            {"type":"tool","call_id":"a","content":"失败","failed":true,"extension":{"a":1}}
        ])).unwrap();
        let (prefixes, full) = message_prefixes(&messages, &[]);
        let mut hash = Sha256::new();
        hash.update(2u64.to_be_bytes());
        hash.update(b"[]");
        for (index, message) in messages.iter().enumerate() {
            assert_eq!(prefixes[index], format!("{:x}", hash.clone().finalize()));
            let mut value = serde_json::to_value(message).unwrap();
            value.as_object_mut().unwrap().remove("extension");
            let bytes = serde_json::to_vec(&value).unwrap();
            hash.update((bytes.len() as u64).to_be_bytes());
            hash.update(bytes);
        }
        assert_eq!(full, format!("{:x}", hash.finalize()));
    }

    fn replay(vendor: Vendor, format: ApiFormat, items: Vec<Value>) -> Result<Value> {
        let base_url = Url::parse("http://localhost/v1").unwrap();
        let adapter = build_adapter(
            vendor,
            format,
            ProviderRouteInput {
                base_url: &base_url,
                api_key: "key",
                provider_config: None,
                thinking: None,
                reasoning_effort: None,
            },
        )?;
        let scope = match &adapter {
            ApiAdapter::AnthropicMessages(handler) => handler.transport.scope(),
            ApiAdapter::DeepSeekMessages(handler) => handler.transport.scope(),
            ApiAdapter::OpenRouterMessages(handler) => handler.transport.scope(),
            ApiAdapter::OpenAiResponses(handler) => handler.transport.scope(),
            ApiAdapter::DeepSeekResponses(handler) => handler.transport.scope(),
            ApiAdapter::OpenRouterResponses(handler) => handler.transport.scope(),
            _ => unreachable!(),
        };
        let mut input = DomainRequest {
            session_identity: "stable-test-session".into(),
            messages: vec![
                InferenceMessage::User {
                    content: "prompt".into(),
                    data: vec![],
                    extension: None,
                },
                InferenceMessage::Assistant {
                    content: None,
                    reasoning: None,
                    tool_calls: vec![],
                    extension: Some(json!({"opaque":true}).as_object().unwrap().clone()),
                },
            ],
            tools: vec![],
            config: inference_core::InferenceParameters {
                model: "model".into(),
                max_output_tokens: Some(128),
                temperature: None,
                top_p: None,
                stop: vec![],
            },
            session_extension: None,
        };
        let source = ReplaySource {
            provider: vendor.as_str().into(),
            api: format,
            model: "model".into(),
            scope,
            prefix: message_prefixes(&input.messages, &input.tools).0[1].clone(),
        };
        let extension = source.envelope(message_guard(&input.messages[1]), items);
        if let InferenceMessage::Assistant {
            extension: target, ..
        } = &mut input.messages[1]
        {
            *target = Some(extension);
        }
        let outbound = adapter.process_request(adapter.encode(input)?)?;
        Ok(serde_json::from_slice(&outbound.body).unwrap())
    }

    #[test]
    fn messages_preserve_redacted_only_and_reject_empty_native_replay() {
        for vendor in [Vendor::Anthropic, Vendor::DeepSeek, Vendor::OpenRouter] {
            let body = replay(
                vendor,
                ApiFormat::Messages,
                vec![json!({"type":"redacted_thinking","data":"ciphertext"})],
            )
            .unwrap();
            assert_eq!(
                body["messages"][1]["content"],
                json!([{"type":"redacted_thinking","data":"ciphertext"}])
            );
            for items in [vec![], vec![json!({"type":"text","content_segments":[]})]] {
                assert_eq!(
                    replay(vendor, ApiFormat::Messages, items).unwrap_err().kind,
                    InferenceErrorKind::InvalidParameters
                );
            }
        }
    }

    #[test]
    fn responses_preserve_encrypted_only_and_reject_empty_native_replay() {
        for vendor in [Vendor::OpenAi, Vendor::DeepSeek, Vendor::OpenRouter] {
            let body = replay(vendor, ApiFormat::Responses,
                vec![json!({"type":"reasoning","reasoning_segments":[],"encrypted_content":"ciphertext"})]).unwrap();
            assert_eq!(body["input"][1]["type"], "reasoning");
            assert_eq!(body["input"][1]["encrypted_content"], "ciphertext");
            assert_eq!(body["input"][1]["summary"], json!([]));
            for items in [
                vec![],
                vec![json!({"type":"reasoning","reasoning_segments":[]})],
            ] {
                assert_eq!(
                    replay(vendor, ApiFormat::Responses, items)
                        .unwrap_err()
                        .kind,
                    InferenceErrorKind::InvalidParameters
                );
            }
        }
    }
}
