//! AWS Bedrock ConverseStream: REST JSON request, SigV4/bearer authentication,
//! and CRC-checked AWS binary EventStream (never SSE).
use std::collections::{BTreeMap, HashSet};
use std::marker::PhantomData;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD, Engine};
use inference_core::{
    DomainRequest, InferenceError, InferenceErrorKind, InferenceMedia, InferenceMessage,
    InferenceStopReason, InferenceUsage,
};
use reqwest::{
    header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE},
    Method, Url,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::types::{
    decode, incomplete, invalid, message_guard, message_prefixes, normalize, text_hash,
    validate_media, ApiFormat, ProviderDecoder, ProviderFragment, ProviderHttpRequest,
    ProviderRouteInput, ReplaySource, MAX_MESSAGE_BYTES, MAX_RESPONSE_BYTES,
};
type Result<T> = std::result::Result<T, InferenceError>;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ConverseRequest {
    #[serde(skip)]
    #[allow(dead_code)]
    session_identity: String,
    #[serde(skip)]
    pub(crate) model: String,
    pub(crate) messages: Vec<ConverseMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    system: Vec<ConverseContent>,
    #[serde(rename = "inferenceConfig")]
    inference_config: InferenceConfig,
    #[serde(rename = "toolConfig", skip_serializing_if = "Option::is_none")]
    tool_config: Option<ToolConfig>,
    #[serde(skip)]
    replay_prefix: String,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ConverseMessage {
    role: &'static str,
    content: Vec<ConverseContent>,
    #[serde(skip)]
    replay: Option<ReplayInput>,
}
#[derive(Clone, Debug)]
struct ReplayInput {
    extension: Option<serde_json::Map<String, Value>>,
    guard: Value,
    prefix: String,
    text: String,
    reasoning: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ConverseContent {
    Text(String),
    Image(ImageBlock),
    ToolUse(ToolUse),
    ToolResult(ToolResult),
    ReasoningContent(ReasoningContent),
    CachePoint(CachePoint),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachePoint {
    #[serde(rename = "type")]
    kind: CachePointType,
    #[serde(skip_serializing_if = "Option::is_none")]
    ttl: Option<CacheTtl>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CachePointType {
    Default,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
enum CacheTtl {
    #[default]
    #[serde(rename = "default")]
    Default,
    #[serde(rename = "1h")]
    OneHour,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachePolicy {
    #[serde(default)]
    system: bool,
    #[serde(default)]
    tools: bool,
    #[serde(default)]
    last_user: bool,
    #[serde(default)]
    ttl: CacheTtl,
}
impl CachePolicy {
    fn point(&self) -> CachePoint {
        CachePoint {
            kind: CachePointType::Default,
            ttl: match self.ttl {
                CacheTtl::Default => None,
                CacheTtl::OneHour => Some(CacheTtl::OneHour),
            },
        }
    }
    fn apply(&self, request: &mut ConverseRequest) -> Result<()> {
        if self.system {
            if request.system.is_empty() {
                return Err(invalid(
                    "Bedrock system cache policy requires a system prompt",
                ));
            }
            request
                .system
                .push(ConverseContent::CachePoint(self.point()));
        }
        if self.tools {
            let tools = request
                .tool_config
                .as_mut()
                .ok_or_else(|| invalid("Bedrock tools cache policy requires tool definitions"))?;
            tools.tools.push(ToolEntry::CachePoint(self.point()));
        }
        if self.last_user {
            let user = request
                .messages
                .iter_mut()
                .rev()
                .find(|message| message.role == "user")
                .ok_or_else(|| invalid("Bedrock last_user cache policy requires a user message"))?;
            user.content.push(ConverseContent::CachePoint(self.point()));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ImageBlock {
    format: String,
    source: ImageSource,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ImageSource {
    bytes: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolUse {
    tool_use_id: String,
    name: String,
    input: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolResult {
    tool_use_id: String,
    content: Vec<ConverseContent>,
    status: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ReasoningContent {
    ReasoningText(ReasoningText),
    RedactedContent(String),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ReasoningText {
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    signature: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct InferenceConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stop_sequences: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
struct ToolConfig {
    tools: Vec<ToolEntry>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
enum ToolEntry {
    ToolSpec(ToolSpec),
    CachePoint(CachePoint),
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolSpec {
    name: String,
    description: String,
    input_schema: JsonSchema,
}
#[derive(Clone, Debug, Serialize)]
struct JsonSchema {
    json: Value,
}

fn media_content(data: &[InferenceMedia]) -> Result<Vec<ConverseContent>> {
    validate_media(data)?;
    data.iter()
        .map(|media| {
            let format = match media.media_type.as_str() {
                "image/jpeg" => "jpeg",
                "image/png" => "png",
                "image/gif" => "gif",
                "image/webp" => "webp",
                mime => {
                    return Ok(ConverseContent::Text(format!(
                        "[Attachment omitted: {mime} is unsupported on this Bedrock route.]"
                    )))
                }
            };
            Ok(ConverseContent::Image(ImageBlock {
                format: format.into(),
                source: ImageSource {
                    bytes: media.data.clone(),
                },
            }))
        })
        .collect()
}
fn valid_tool_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(invalid(
            "Bedrock tool id must contain 1 to 64 ASCII letters, digits, underscores or hyphens",
        ));
    }
    Ok(())
}
impl TryFrom<DomainRequest> for ConverseRequest {
    type Error = InferenceError;
    fn try_from(mut domain: DomainRequest) -> Result<Self> {
        normalize(&mut domain)?;
        let (prefixes, replay_prefix) = message_prefixes(&domain.messages, &domain.tools);
        let mut messages: Vec<ConverseMessage> = Vec::new();
        let mut system = Vec::new();
        for (index, message) in domain.messages.iter().enumerate() {
            match message {
                InferenceMessage::System { content, .. } => {
                    if !messages.is_empty() {
                        return Err(invalid(
                            "Bedrock cannot encode system updates inside a conversation",
                        ));
                    }
                    if content.trim().is_empty() {
                        return Err(invalid("Bedrock system text must not be blank"));
                    }
                    system.push(ConverseContent::Text(content.clone()));
                }
                InferenceMessage::User { content, data, .. } => {
                    let mut blocks = Vec::new();
                    if !content.is_empty() {
                        if content.trim().is_empty() {
                            return Err(invalid("Bedrock text must not be blank"));
                        }
                        blocks.push(ConverseContent::Text(content.clone()));
                    }
                    blocks.extend(media_content(data)?);
                    if blocks.is_empty() {
                        return Err(invalid("Bedrock user message is empty"));
                    }
                    messages.push(ConverseMessage {
                        role: "user",
                        content: blocks,
                        replay: None,
                    });
                }
                InferenceMessage::Assistant {
                    content,
                    reasoning,
                    tool_calls,
                    extension,
                } => {
                    let mut blocks = Vec::new();
                    if let Some(text) = content.as_ref().filter(|text| !text.is_empty()) {
                        if text.trim().is_empty() {
                            return Err(invalid("Bedrock text must not be blank"));
                        }
                        blocks.push(ConverseContent::Text(text.clone()));
                    }
                    for call in tool_calls {
                        valid_tool_id(&call.id)?;
                        blocks.push(ConverseContent::ToolUse(ToolUse {
                            tool_use_id: call.id.clone(),
                            name: call.name.clone(),
                            input: call.arguments.clone(),
                        }));
                    }
                    messages.push(ConverseMessage {
                        role: "assistant",
                        content: blocks,
                        replay: Some(ReplayInput {
                            extension: extension.clone(),
                            guard: message_guard(message),
                            prefix: prefixes[index].clone(),
                            text: content.clone().unwrap_or_default(),
                            reasoning: reasoning.clone().unwrap_or_default(),
                        }),
                    });
                }
                InferenceMessage::Tool {
                    call_id,
                    content,
                    data,
                    failed,
                    ..
                } => {
                    valid_tool_id(call_id)?;
                    let mut blocks = Vec::new();
                    if !content.is_empty() {
                        if content.trim().is_empty() {
                            return Err(invalid("Bedrock tool result text must not be blank"));
                        }
                        blocks.push(ConverseContent::Text(content.clone()));
                    }
                    blocks.extend(media_content(data)?);
                    if blocks.is_empty() {
                        return Err(invalid("Bedrock tool result is empty"));
                    }
                    let block = ConverseContent::ToolResult(ToolResult {
                        tool_use_id: call_id.clone(),
                        content: blocks,
                        status: if *failed {
                            "error".into()
                        } else {
                            "success".into()
                        },
                    });
                    if let Some(previous) = messages.last_mut().filter(|m| {
                        m.content
                            .iter()
                            .all(|b| matches!(b, ConverseContent::ToolResult(_)))
                    }) {
                        previous.content.push(block);
                    } else {
                        messages.push(ConverseMessage {
                            role: "user",
                            content: vec![block],
                            replay: None,
                        });
                    }
                }
            }
        }
        if messages.is_empty() {
            return Err(invalid("Bedrock requires conversational messages"));
        }
        Ok(Self {
            session_identity: domain.session_identity,
            model: domain.config.model,
            messages,
            system,
            inference_config: InferenceConfig {
                max_tokens: domain.config.max_output_tokens,
                temperature: domain.config.temperature,
                top_p: domain.config.top_p,
                stop_sequences: domain.config.stop,
            },
            tool_config: (!domain.tools.is_empty()).then(|| ToolConfig {
                tools: domain
                    .tools
                    .into_iter()
                    .map(|tool| {
                        ToolEntry::ToolSpec(ToolSpec {
                            name: tool.name,
                            description: tool.description,
                            input_schema: JsonSchema {
                                json: tool.input_schema,
                            },
                        })
                    })
                    .collect(),
            }),
            replay_prefix,
        })
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct BedrockConfig {
    region: String,
    auth: BedrockAuth,
    cache: Option<CachePolicy>,
}
#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum BedrockAuth {
    Bearer {
        token: String,
    },
    SigV4 {
        access_key_id: String,
        secret_access_key: String,
        session_token: Option<String>,
    },
}
pub(crate) struct Bedrock<T> {
    base_url: Url,
    config: BedrockConfig,
    scope: String,
    request: PhantomData<T>,
}
impl Bedrock<ConverseRequest> {
    pub(crate) fn new(route: ProviderRouteInput<'_>) -> Result<Self> {
        let config: BedrockConfig =
            serde_json::from_value(route.provider_config.cloned().ok_or_else(|| {
                invalid("Bedrock requires explicit provider_config region and auth")
            })?)
            .map_err(|_| {
                InferenceError::new(
                    InferenceErrorKind::InvalidModelRoute,
                    "invalid Bedrock provider_config",
                )
            })?;
        if config.region.is_empty()
            || config.region.len() > 64
            || !config
                .region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(invalid("invalid explicit Bedrock region"));
        }
        if !route.api_key.is_empty() {
            return Err(invalid(
                "Bedrock authentication belongs in provider_config.auth",
            ));
        }
        if route.thinking.is_some() || route.reasoning_effort.is_some() {
            return Err(invalid("Bedrock thinking options require an explicitly supported model-specific configuration"));
        }
        if route.base_url.query().is_some()
            || route.base_url.fragment().is_some()
            || !route.base_url.username().is_empty()
            || route.base_url.password().is_some()
        {
            return Err(invalid(
                "Bedrock endpoint must not contain credentials, query or fragment",
            ));
        }
        let mut hasher = Sha256::new();
        let mut bind = |s: &str| {
            hasher.update((s.len() as u64).to_be_bytes());
            hasher.update(s.as_bytes());
        };
        bind(route.base_url.as_str());
        bind(&config.region);
        bind(
            &serde_json::to_string(&config.cache)
                .map_err(|_| invalid("invalid Bedrock cache policy"))?,
        );
        match &config.auth {
            BedrockAuth::Bearer { token } => {
                valid_secret(token)?;
                bind("bearer");
                bind(token);
            }
            BedrockAuth::SigV4 {
                access_key_id,
                secret_access_key,
                session_token,
            } => {
                valid_secret(access_key_id)?;
                valid_secret(secret_access_key)?;
                if let Some(token) = session_token {
                    valid_secret(token)?;
                }
                bind("sig_v4");
                bind(access_key_id);
                bind(secret_access_key);
                bind(session_token.as_deref().unwrap_or(""));
            }
        }
        Ok(Self {
            base_url: route.base_url.clone(),
            config,
            scope: format!("{:x}", hasher.finalize()),
            request: PhantomData,
        })
    }
    pub(crate) fn process_request(
        &self,
        mut request: ConverseRequest,
    ) -> Result<ProviderHttpRequest> {
        let source = ReplaySource {
            provider: "bedrock".into(),
            api: ApiFormat::Converse,
            model: request.model.clone(),
            scope: self.scope.clone(),
            prefix: request.replay_prefix.clone(),
        };
        for message in &mut request.messages {
            if let Some(replay) = &message.replay {
                let local = ReplaySource {
                    prefix: replay.prefix.clone(),
                    ..source.clone()
                };
                if let Some(extension) = &replay.extension {
                    if local.matches(extension, &replay.guard) {
                        let items: Vec<ReplayBlock> = serde_json::from_value(
                            extension
                                .get("items")
                                .cloned()
                                .ok_or_else(|| invalid("missing Bedrock replay blocks"))?,
                        )
                        .map_err(|_| invalid("invalid Bedrock replay blocks"))?;
                        message.content = restore_blocks(&items, replay, &message.content)?;
                    } else if !replay.reasoning.is_empty() {
                        return Err(invalid(
                            "Bedrock reasoning replay source does not match request",
                        ));
                    }
                } else if !replay.reasoning.is_empty() {
                    return Err(invalid(
                        "Bedrock reasoning requires source-bound native replay metadata",
                    ));
                }
                if message.content.is_empty() {
                    return Err(invalid(
                        "Bedrock assistant message has no representable content",
                    ));
                }
            }
        }
        if let Some(cache) = &self.config.cache {
            cache.apply(&mut request)?;
        }
        let body = serde_json::to_vec(&request)
            .map_err(|_| invalid("Bedrock request serialization failed"))?;
        let path = format!(
            "{}/model/{}/converse-stream",
            self.base_url.path().trim_end_matches('/'),
            aws_escape(&request.model, true)
        );
        let mut url = self.base_url.clone();
        url.set_path(&path);
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/vnd.amazon.eventstream"),
        );
        match &self.config.auth {
            BedrockAuth::Bearer { token } => {
                headers.insert(
                    AUTHORIZATION,
                    HeaderValue::from_str(&format!("Bearer {token}"))
                        .map_err(|_| invalid("invalid Bedrock bearer token"))?,
                );
            }
            BedrockAuth::SigV4 {
                access_key_id,
                secret_access_key,
                session_token,
            } => {
                let seconds = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| invalid("system clock precedes Unix epoch"))?
                    .as_secs();
                sign_request(
                    &url,
                    &mut headers,
                    &body,
                    &self.config.region,
                    access_key_id,
                    secret_access_key,
                    session_token.as_deref(),
                    &amz_date(seconds),
                )?;
            }
        }
        Ok(ProviderHttpRequest::new(
            Method::POST,
            url,
            headers,
            body,
            ProviderDecoder::Bedrock(BedrockDecoder::new(source)),
        ))
    }
}
fn valid_secret(secret: &str) -> Result<()> {
    if secret.is_empty() || secret.bytes().any(|b| b.is_ascii_control()) {
        return Err(invalid(
            "invalid explicit Bedrock authentication credential",
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayBlock {
    kind: String,
    #[serde(default)]
    content_segments: Vec<[usize; 2]>,
    #[serde(default)]
    reasoning_segments: Vec<[usize; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    redacted: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}
impl ReplayBlock {
    fn new(kind: &str) -> Self {
        Self {
            kind: kind.into(),
            content_segments: Vec::new(),
            reasoning_segments: Vec::new(),
            signature: None,
            redacted: None,
            id: None,
        }
    }
}
fn append_range(ranges: &mut Vec<[usize; 2]>, start: usize, length: usize) {
    if let Some([offset, size]) = ranges.last_mut() {
        if offset.checked_add(*size) == Some(start) {
            *size += length;
            return;
        }
    }
    ranges.push([start, length]);
}
fn segments(text: &str, ranges: &[[usize; 2]], covered: &mut Vec<[usize; 2]>) -> Result<String> {
    let mut result = String::new();
    for &[start, length] in ranges {
        let end = start
            .checked_add(length)
            .ok_or_else(|| invalid("Bedrock replay segment overflow"))?;
        let part = text
            .get(start..end)
            .ok_or_else(|| invalid("invalid Bedrock replay text segment"))?;
        result.push_str(part);
        covered.push([start, length]);
    }
    Ok(result)
}
fn full_coverage(mut ranges: Vec<[usize; 2]>, length: usize) -> bool {
    ranges.sort_unstable();
    let mut end = 0;
    for [offset, count] in ranges {
        if offset != end {
            return false;
        }
        let Some(next) = end.checked_add(count) else {
            return false;
        };
        end = next;
    }
    end == length
}
fn restore_blocks(
    items: &[ReplayBlock],
    replay: &ReplayInput,
    original: &[ConverseContent],
) -> Result<Vec<ConverseContent>> {
    if items.len() > 256 {
        return Err(invalid("too many Bedrock replay blocks"));
    }
    let mut output = Vec::new();
    let mut text_covered = Vec::new();
    let mut reasoning_covered = Vec::new();
    let mut calls = HashSet::new();
    for item in items {
        let text = segments(&replay.text, &item.content_segments, &mut text_covered)?;
        let reasoning = segments(
            &replay.reasoning,
            &item.reasoning_segments,
            &mut reasoning_covered,
        )?;
        match item.kind.as_str() {
            "text"
                if reasoning.is_empty()
                    && item.signature.is_none()
                    && item.redacted.is_none()
                    && item.id.is_none()
                    && !text.trim().is_empty() =>
            {
                output.push(ConverseContent::Text(text))
            }
            "reasoning" if text.is_empty() && item.id.is_none() => {
                if let Some(redacted) = &item.redacted {
                    if !reasoning.is_empty()
                        || item.signature.is_some()
                        || STANDARD.decode(redacted).map_or(true, |b| b.is_empty())
                    {
                        return Err(invalid("invalid Bedrock redacted replay"));
                    }
                    output.push(ConverseContent::ReasoningContent(
                        ReasoningContent::RedactedContent(redacted.clone()),
                    ));
                } else {
                    if (reasoning.trim().is_empty() && item.signature.is_none())
                        || item.signature.as_ref().is_some_and(|s| s.is_empty())
                    {
                        return Err(invalid("invalid Bedrock reasoning replay"));
                    }
                    output.push(ConverseContent::ReasoningContent(
                        ReasoningContent::ReasoningText(ReasoningText {
                            text: reasoning,
                            signature: item.signature.clone(),
                        }),
                    ));
                }
            }
            "tool"
                if text.is_empty()
                    && reasoning.is_empty()
                    && item.signature.is_none()
                    && item.redacted.is_none() =>
            {
                let id = item
                    .id
                    .as_deref()
                    .ok_or_else(|| invalid("Bedrock replay tool id missing"))?;
                if !calls.insert(id.to_owned()) {
                    return Err(invalid("duplicate Bedrock replay tool"));
                }
                let call = original.iter().find(|block| matches!(block, ConverseContent::ToolUse(tool) if tool.tool_use_id == id)).ok_or_else(|| invalid("Bedrock replay tool does not match domain"))?;
                output.push(call.clone());
            }
            _ => return Err(invalid("unsupported Bedrock replay block")),
        }
    }
    if !full_coverage(text_covered, replay.text.len())
        || !full_coverage(reasoning_covered, replay.reasoning.len())
        || calls.len()
            != original
                .iter()
                .filter(|b| matches!(b, ConverseContent::ToolUse(_)))
                .count()
    {
        return Err(invalid(
            "Bedrock replay would omit or duplicate domain content",
        ));
    }
    Ok(output)
}

fn aws_escape(input: &str, slash: bool) -> String {
    let mut out = String::new();
    for b in input.bytes() {
        if b.is_ascii_alphanumeric()
            || matches!(b, b'_' | b'-' | b'~' | b'.')
            || (!slash && b == b'/')
        {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            write!(&mut out, "%{b:02X}").unwrap();
        }
    }
    out
}
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = [0x36u8; 64];
    let mut outer = [0x5cu8; 64];
    for i in 0..64 {
        inner[i] ^= block[i];
        outer[i] ^= block[i];
    }
    let mut hash = Sha256::new();
    hash.update(inner);
    hash.update(data);
    let digest = hash.finalize();
    let mut hash = Sha256::new();
    hash.update(outer);
    hash.update(digest);
    hash.finalize().into()
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
#[allow(clippy::too_many_arguments)]
fn sign_request(
    url: &Url,
    headers: &mut HeaderMap,
    body: &[u8],
    region: &str,
    access_key: &str,
    secret: &str,
    token: Option<&str>,
    date: &str,
) -> Result<()> {
    if date.len() != 16 || !date.ends_with('Z') {
        return Err(invalid("invalid AWS signing date"));
    }
    let host = url
        .host_str()
        .ok_or_else(|| invalid("Bedrock endpoint has no host"))?;
    let host = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    headers.insert(
        "host",
        HeaderValue::from_str(&host).map_err(|_| invalid("invalid AWS host"))?,
    );
    headers.insert(
        "x-amz-date",
        HeaderValue::from_str(date).map_err(|_| invalid("invalid AWS date"))?,
    );
    let payload_hash = text_hash_bytes(body);
    headers.insert(
        "x-amz-content-sha256",
        HeaderValue::from_str(&payload_hash).unwrap(),
    );
    if let Some(token) = token {
        headers.insert(
            "x-amz-security-token",
            HeaderValue::from_str(token).map_err(|_| invalid("invalid AWS session token"))?,
        );
    }
    let mut canonical_headers = BTreeMap::new();
    for (name, value) in headers.iter() {
        if name == AUTHORIZATION {
            continue;
        }
        let value = value
            .to_str()
            .map_err(|_| invalid("invalid AWS signing header"))?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        canonical_headers.insert(name.as_str().to_owned(), value);
    }
    let signed_headers = canonical_headers
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .join(";");
    let canonical_headers = canonical_headers
        .iter()
        .map(|(k, v)| format!("{k}:{v}\n"))
        .collect::<String>();
    let mut query = url
        .query_pairs()
        .map(|(k, v)| (aws_escape(&k, true), aws_escape(&v, true)))
        .collect::<Vec<_>>();
    query.sort();
    let query = query
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let path = aws_escape(url.path(), false);
    let canonical =
        format!("POST\n{path}\n{query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}");
    let scope = format!("{}/{region}/bedrock/aws4_request", &date[..8]);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{date}\n{scope}\n{}",
        text_hash(&canonical)
    );
    let k_date = hmac_sha256(format!("AWS4{secret}").as_bytes(), &date.as_bytes()[..8]);
    let k_region = hmac_sha256(&k_date, region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"bedrock");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let authorization = format!("AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={signature}");
    headers.insert(
        AUTHORIZATION,
        HeaderValue::from_str(&authorization)
            .map_err(|_| invalid("invalid AWS credential identifier"))?,
    );
    Ok(())
}
fn text_hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn amz_date(seconds: u64) -> String {
    // Proleptic Gregorian UTC conversion; no process timezone or ambient settings.
    let days = (seconds / 86400) as i64;
    let z = days + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    let rest = seconds % 86400;
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

struct StreamBlock {
    replay: ReplayBlock,
    closed: bool,
    arguments: String,
    tool_name: Option<String>,
}
pub(crate) struct BedrockDecoder {
    pub(crate) diagnostics: crate::types::SharedDecoderDiagnostics,
    source: ReplaySource,
    buffer: Vec<u8>,
    bytes: usize,
    started: bool,
    reason: Option<InferenceStopReason>,
    metadata: bool,
    blocks: BTreeMap<usize, StreamBlock>,
    unsupported_blocks: HashSet<usize>,
    content: String,
    reasoning: String,
    usage: Option<InferenceUsage>,
}
impl BedrockDecoder {
    pub(crate) fn new(source: ReplaySource) -> Self {
        Self {
            diagnostics: Default::default(),
            source,
            buffer: Vec::new(),
            bytes: 0,
            started: false,
            reason: None,
            metadata: false,
            blocks: BTreeMap::new(),
            unsupported_blocks: HashSet::new(),
            content: String::new(),
            reasoning: String::new(),
            usage: None,
        }
    }
    fn report(&self, subject: &str) {
        crate::types::report_provider_diagnostic(
            &self.diagnostics,
            format!("bedrock:{subject}"),
            format!("unconverted Bedrock behavior: {subject}; continuing supported output"),
        );
    }

    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>> {
        self.bytes = self
            .bytes
            .checked_add(chunk.len())
            .ok_or_else(|| decode("Bedrock stream byte count overflow"))?;
        if self.bytes > MAX_RESPONSE_BYTES {
            return Err(InferenceError::new(
                InferenceErrorKind::ResponseTooLarge,
                "Bedrock stream exceeds byte budget",
            ));
        }
        let mut output = Vec::new();
        // Process incrementally: a large HTTP chunk may contain many individually bounded frames.
        let mut offset = 0;
        while offset < chunk.len() {
            let wanted = if self.buffer.len() < 12 {
                12
            } else {
                frame_length(&self.buffer)?
            };
            let take = (wanted - self.buffer.len()).min(chunk.len() - offset);
            self.buffer.extend_from_slice(&chunk[offset..offset + take]);
            offset += take;
            if self.buffer.len() < 12 {
                continue;
            }
            let length = frame_length(&self.buffer)?;
            if self.buffer.len() < length {
                continue;
            }
            let frame = std::mem::take(&mut self.buffer);
            output.extend(self.frame(&frame)?);
        }
        Ok(output)
    }
    fn frame(&mut self, frame: &[u8]) -> Result<Vec<ProviderFragment>> {
        let total = frame_length(frame)?;
        if total != frame.len() {
            return Err(decode("Bedrock event frame length mismatch"));
        }
        if crc32(&frame[..total - 4]) != be_u32(&frame[total - 4..]) {
            return Err(decode("Bedrock event message CRC mismatch"));
        }
        let headers_len = be_u32(&frame[4..8]) as usize;
        let headers = event_headers(&frame[12..12 + headers_len])?;
        let message_type = headers
            .get(":message-type")
            .ok_or_else(|| decode("Bedrock event has no message type"))?;
        match message_type.as_str() {
            "error" | "exception" => {
                return Err(decode("Bedrock provider reported an EventStream exception"))
            }
            "event" => (),
            _ => {
                self.report(&format!(
                    "message type={}",
                    crate::types::protocol_diagnostic_name(message_type)
                ));
                return Ok(vec![]);
            }
        }
        let kind = headers
            .get(":event-type")
            .ok_or_else(|| decode("Bedrock event has no event type"))?;
        if headers
            .get(":content-type")
            .is_some_and(|v| v != "application/json")
        {
            self.report("unsupported event content type");
            return Ok(vec![]);
        }
        let value: Value = serde_json::from_slice(&frame[12 + headers_len..total - 4])
            .map_err(|_| decode("invalid Bedrock event JSON"))?;
        self.event(kind, value)
    }
    fn event(&mut self, kind: &str, value: Value) -> Result<Vec<ProviderFragment>> {
        if !matches!(
            kind,
            "messageStart"
                | "metadata"
                | "messageStop"
                | "contentBlockStart"
                | "contentBlockDelta"
                | "contentBlockStop"
        ) {
            self.report(&format!(
                "event={}",
                crate::types::protocol_diagnostic_name(kind)
            ));
            return Ok(vec![]);
        }
        if !value.is_object() {
            return Err(decode("Bedrock event payload is not an object"));
        }
        if kind == "messageStart" {
            if self.started || self.reason.is_some() || value["role"] != "assistant" {
                return Err(decode("invalid Bedrock message start"));
            }
            self.started = true;
            return Ok(vec![]);
        }
        if !self.started {
            return Err(decode("Bedrock event arrived before message start"));
        }
        if kind == "metadata" {
            if self.reason.is_none() || self.metadata {
                return Err(decode("invalid Bedrock metadata event order"));
            }
            self.metadata = true;
            let usage = &value["usage"];
            let input = usage["inputTokens"]
                .as_u64()
                .ok_or_else(|| decode("invalid Bedrock input usage"))?;
            let output = usage["outputTokens"]
                .as_u64()
                .ok_or_else(|| decode("invalid Bedrock output usage"))?;
            let cache = match usage.get("cacheReadInputTokens") {
                Some(v) => Some(
                    v.as_u64()
                        .ok_or_else(|| decode("invalid Bedrock cache usage"))?,
                ),
                None => None,
            };
            self.usage = Some(InferenceUsage {
                input_tokens: input,
                output_tokens: output,
                cache_hit_tokens: cache,
            });
            return Ok(vec![ProviderFragment::Usage(self.usage.clone().unwrap())]);
        }
        if self.reason.is_some() {
            return Err(decode("Bedrock content event followed message stop"));
        }
        if kind == "messageStop" {
            if self.blocks.values().any(|b| !b.closed) {
                return Err(decode("Bedrock stopped with open content blocks"));
            }
            let reason = value["stopReason"]
                .as_str()
                .ok_or_else(|| decode("Bedrock stop reason missing"))?;
            self.reason = Some(match reason {
                "end_turn" | "stop_sequence" => InferenceStopReason::Completed,
                "max_tokens" | "model_context_window_exceeded" => InferenceStopReason::Length,
                "tool_use" => InferenceStopReason::ToolCalls,
                "content_filtered" | "guardrail_intervened" => InferenceStopReason::ContentFilter,
                _ => return Err(decode("unknown Bedrock stop reason")),
            });
            return Ok(vec![]);
        }
        if !matches!(
            kind,
            "contentBlockStart" | "contentBlockDelta" | "contentBlockStop"
        ) {
            return Err(decode("unknown Bedrock stream event"));
        }
        let index = value["contentBlockIndex"]
            .as_u64()
            .filter(|i| *i < 256)
            .ok_or_else(|| decode("invalid Bedrock content block index"))?
            as usize;
        if kind == "contentBlockStart" {
            if self.blocks.contains_key(&index) {
                return Err(decode("duplicate Bedrock content block start"));
            }
            let start = value["start"]
                .as_object()
                .ok_or_else(|| decode("invalid Bedrock content block start"))?;
            if !start.contains_key("toolUse") {
                if start.is_empty() {
                    return Err(decode("empty Bedrock content block start"));
                }
                self.report("unsupported content block start");
                self.unsupported_blocks.insert(index);
                return Ok(vec![]);
            }
            if start.len() > 1 {
                self.report("additional content block start fields");
            }
            let mut tool_value = start["toolUse"].clone();
            let fields = tool_value
                .as_object_mut()
                .ok_or_else(|| decode("invalid Bedrock tool start"))?;
            if fields
                .keys()
                .any(|key| !matches!(key.as_str(), "toolUseId" | "name"))
            {
                self.report("additional tool start fields");
                fields.retain(|key, _| matches!(key.as_str(), "toolUseId" | "name"));
            }
            let tool: ToolUseStart = serde_json::from_value(tool_value)
                .map_err(|_| decode("invalid Bedrock tool start"))?;
            self.unsupported_blocks.remove(&index);
            valid_tool_id(&tool.tool_use_id)
                .map_err(|_| decode("invalid Bedrock streamed tool id"))?;
            if tool.name.is_empty()
                || tool.name.len() > 64
                || self
                    .blocks
                    .values()
                    .any(|b| b.replay.id.as_deref() == Some(&tool.tool_use_id))
            {
                return Err(decode("invalid Bedrock streamed tool identity"));
            }
            let mut replay = ReplayBlock::new("tool");
            replay.id = Some(tool.tool_use_id.clone());
            self.blocks.insert(
                index,
                StreamBlock {
                    replay,
                    closed: false,
                    arguments: String::new(),
                    tool_name: Some(tool.name.clone()),
                },
            );
            return Ok(vec![ProviderFragment::ToolCallDelta {
                index,
                id: Some(tool.tool_use_id),
                name: Some(tool.name),
                arguments: String::new(),
            }]);
        }
        if kind == "contentBlockStop" {
            if self.unsupported_blocks.remove(&index) && !self.blocks.contains_key(&index) {
                return Ok(vec![]);
            }
            let block = self
                .blocks
                .get_mut(&index)
                .ok_or_else(|| decode("Bedrock stopped an unknown content block"))?;
            if block.closed {
                return Err(decode("duplicate Bedrock content block stop"));
            }
            if block.replay.kind == "tool"
                && !serde_json::from_str::<Value>(&block.arguments).is_ok_and(|v| v.is_object())
            {
                return Err(decode("Bedrock tool arguments are not a JSON object"));
            }
            block.closed = true;
            return Ok(vec![]);
        }
        if self.blocks.get(&index).is_some_and(|block| block.closed) {
            return Err(decode("Bedrock delta for closed content block"));
        }
        let delta = value["delta"]
            .as_object()
            .ok_or_else(|| decode("invalid Bedrock content delta"))?;
        let mut known = delta
            .iter()
            .filter(|(key, _)| matches!(key.as_str(), "text" | "reasoningContent" | "toolUse"));
        let first = known.next();
        if known.next().is_some() || delta.is_empty() {
            return Err(decode(
                "Bedrock delta must contain exactly one known variant",
            ));
        }
        let Some((variant, data)) = first else {
            self.report("unsupported content delta variants");
            if !self.blocks.contains_key(&index) {
                self.unsupported_blocks.insert(index);
            }
            return Ok(vec![]);
        };
        if delta.len() > 1 {
            self.report("additional content delta fields");
        }
        let block_kind = match variant.as_str() {
            "text" => "text",
            "reasoningContent" => "reasoning",
            "toolUse" => "tool",
            _ => {
                self.report(&format!(
                    "content delta type={}",
                    crate::types::protocol_diagnostic_name(variant)
                ));
                if !self.blocks.contains_key(&index) {
                    self.unsupported_blocks.insert(index);
                }
                return Ok(vec![]);
            }
        };
        if variant == "reasoningContent" {
            let fields = data
                .as_object()
                .ok_or_else(|| decode("invalid Bedrock reasoning delta"))?;
            let unknown = fields
                .keys()
                .filter(|key| !matches!(key.as_str(), "text" | "signature" | "redactedContent"))
                .count();
            if unknown > 0 {
                self.report("additional reasoning delta fields");
                if unknown == fields.len() {
                    if !self.blocks.contains_key(&index) {
                        self.unsupported_blocks.insert(index);
                    }
                    return Ok(vec![]);
                }
            }
        }
        self.unsupported_blocks.remove(&index);
        if let std::collections::btree_map::Entry::Vacant(entry) = self.blocks.entry(index) {
            if block_kind == "tool" {
                return Err(decode("Bedrock tool delta preceded tool start"));
            }
            entry.insert(StreamBlock {
                replay: ReplayBlock::new(block_kind),
                closed: false,
                arguments: String::new(),
                tool_name: None,
            });
        }
        let block = self.blocks.get_mut(&index).unwrap();
        if block.closed || block.replay.kind != block_kind {
            return Err(decode(
                "Bedrock block changed type or received data after close",
            ));
        }
        match variant.as_str() {
            "text" => {
                let text = data
                    .as_str()
                    .ok_or_else(|| decode("invalid Bedrock text delta"))?;
                append_range(
                    &mut block.replay.content_segments,
                    self.content.len(),
                    text.len(),
                );
                self.content.push_str(text);
                if self.content.len() > MAX_MESSAGE_BYTES {
                    return Err(decode("Bedrock content exceeds message budget"));
                }
                Ok(vec![ProviderFragment::Content(text.into())])
            }
            "toolUse" => {
                let args = data["input"]
                    .as_str()
                    .ok_or_else(|| decode("invalid Bedrock tool argument delta"))?;
                block.arguments.push_str(args);
                if block.arguments.len() > MAX_MESSAGE_BYTES {
                    return Err(decode("Bedrock tool arguments exceed message budget"));
                }
                Ok(vec![ProviderFragment::ToolCallDelta {
                    index,
                    id: None,
                    name: None,
                    arguments: args.into(),
                }])
            }
            "reasoningContent" => {
                let mut supported = data.clone();
                supported.as_object_mut().unwrap().retain(|key, _| {
                    matches!(key.as_str(), "text" | "signature" | "redactedContent")
                });
                let delta: ReasoningDelta = serde_json::from_value(supported)
                    .map_err(|_| decode("invalid Bedrock reasoning delta"))?;
                if delta.text.is_none()
                    && delta.signature.is_none()
                    && delta.redacted_content.is_none()
                {
                    return Err(decode("empty Bedrock reasoning delta"));
                }
                if let Some(redacted) = delta.redacted_content {
                    if delta.text.is_some()
                        || delta.signature.is_some()
                        || !block.replay.reasoning_segments.is_empty()
                        || block.replay.signature.is_some()
                    {
                        return Err(decode("mixed Bedrock redacted and plaintext reasoning"));
                    }
                    let mut bytes = block
                        .replay
                        .redacted
                        .as_ref()
                        .map(|s| STANDARD.decode(s))
                        .transpose()
                        .map_err(|_| decode("invalid buffered redacted reasoning"))?
                        .unwrap_or_default();
                    bytes.extend(
                        STANDARD
                            .decode(redacted)
                            .map_err(|_| decode("invalid redacted reasoning base64"))?,
                    );
                    if bytes.is_empty() || bytes.len() > MAX_MESSAGE_BYTES {
                        return Err(decode("invalid redacted reasoning length"));
                    }
                    block.replay.redacted = Some(STANDARD.encode(bytes));
                    return Ok(vec![]);
                }
                if block.replay.redacted.is_some() {
                    return Err(decode("mixed Bedrock redacted and plaintext reasoning"));
                }
                if let Some(signature) = delta.signature {
                    let current = block.replay.signature.get_or_insert_with(String::new);
                    current.push_str(&signature);
                    if current.len() > MAX_MESSAGE_BYTES {
                        return Err(decode("Bedrock signature exceeds message budget"));
                    }
                }
                if let Some(text) = delta.text {
                    append_range(
                        &mut block.replay.reasoning_segments,
                        self.reasoning.len(),
                        text.len(),
                    );
                    self.reasoning.push_str(&text);
                    if self.reasoning.len() > MAX_MESSAGE_BYTES {
                        return Err(decode("Bedrock reasoning exceeds message budget"));
                    }
                    Ok(vec![ProviderFragment::Reasoning(text)])
                } else {
                    Ok(vec![])
                }
            }
            _ => unreachable!(),
        }
    }
    pub(crate) fn finish(self) -> Result<Vec<ProviderFragment>> {
        if !self.buffer.is_empty() {
            return Err(incomplete("truncated Bedrock EventStream frame"));
        }
        let reason = self
            .reason
            .ok_or_else(|| incomplete("Bedrock stream ended without message stop"))?;
        if !self.started || self.blocks.values().any(|b| !b.closed) {
            return Err(incomplete("Bedrock stream ended with incomplete content"));
        }
        let calls = self.blocks.values().filter(|b| b.replay.kind == "tool").map(|b| {
            let args: Value = serde_json::from_str(&b.arguments).expect("validated at block stop");
            json!({"id":b.replay.id,"name":b.tool_name,"arguments":text_hash(&args.to_string())})
        }).collect::<Vec<_>>();
        let guard = json!({"content":text_hash(&self.content),"reasoning":text_hash(&self.reasoning),"calls":calls});
        let items = self
            .blocks
            .values()
            .map(|b| serde_json::to_value(&b.replay).expect("serializable replay metadata"))
            .collect();
        let extension = self.source.envelope(guard, items);
        if serde_json::to_vec(&extension)
            .map_err(|_| decode("invalid Bedrock replay extension"))?
            .len()
            > MAX_MESSAGE_BYTES
        {
            return Err(decode("Bedrock replay extension exceeds message budget"));
        }
        Ok(vec![
            ProviderFragment::Extension(extension),
            ProviderFragment::Finished(reason),
        ])
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ToolUseStart {
    tool_use_id: String,
    name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReasoningDelta {
    text: Option<String>,
    signature: Option<String>,
    redacted_content: Option<String>,
}
fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}
const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = (value >> 1) ^ (0xedb88320u32 & 0u32.wrapping_sub(value & 1));
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
};
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc = CRC32_TABLE[((crc ^ u32::from(byte)) & 255) as usize] ^ (crc >> 8);
    }
    !crc
}
fn frame_length(frame: &[u8]) -> Result<usize> {
    if frame.len() < 12 {
        return Err(decode("Bedrock event prelude too short"));
    }
    let total = be_u32(frame) as usize;
    let headers = be_u32(&frame[4..8]) as usize;
    if !(16..=MAX_MESSAGE_BYTES).contains(&total) || headers > total - 16 {
        return Err(decode("invalid Bedrock frame or header length"));
    }
    if crc32(&frame[..8]) != be_u32(&frame[8..12]) {
        return Err(decode("Bedrock event prelude CRC mismatch"));
    }
    Ok(total)
}
fn event_headers(mut bytes: &[u8]) -> Result<BTreeMap<String, String>> {
    let mut result = BTreeMap::new();
    let mut seen = HashSet::new();
    while !bytes.is_empty() {
        let name_len = bytes[0] as usize;
        bytes = &bytes[1..];
        if name_len == 0 || bytes.len() < name_len + 1 {
            return Err(decode("truncated Bedrock event header name"));
        }
        let name = std::str::from_utf8(&bytes[..name_len])
            .map_err(|_| decode("invalid Bedrock header name UTF8"))?
            .to_owned();
        bytes = &bytes[name_len..];
        if !seen.insert(name.clone()) {
            return Err(decode("duplicate Bedrock event header"));
        }
        let tag = bytes[0];
        bytes = &bytes[1..];
        let size = match tag {
            0 | 1 => 0,
            2 => 1,
            3 => 2,
            4 => 4,
            5 | 8 => 8,
            9 => 16,
            6 | 7 => {
                if bytes.len() < 2 {
                    return Err(decode("truncated Bedrock event header length"));
                }
                let size = u16::from_be_bytes(bytes[..2].try_into().unwrap()) as usize;
                bytes = &bytes[2..];
                size
            }
            _ => return Err(decode("unknown Bedrock event header type")),
        };
        if bytes.len() < size {
            return Err(decode("truncated Bedrock event header value"));
        }
        if tag == 7 {
            result.insert(
                name.clone(),
                std::str::from_utf8(&bytes[..size])
                    .map_err(|_| decode("invalid Bedrock header value UTF8"))?
                    .to_owned(),
            );
        } else if name.starts_with(':') {
            return Err(decode("Bedrock protocol header must be a string"));
        }
        bytes = &bytes[size..];
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> ReplaySource {
        ReplaySource {
            provider: "bedrock".into(),
            api: ApiFormat::Converse,
            model: "model".into(),
            scope: "scope".into(),
            prefix: "prefix".into(),
        }
    }
    fn frame(kind: &str, value: Value) -> Vec<u8> {
        let mut headers = Vec::new();
        for (key, value) in [
            (":message-type", "event"),
            (":event-type", kind),
            (":content-type", "application/json"),
        ] {
            headers.push(key.len() as u8);
            headers.extend(key.as_bytes());
            headers.push(7);
            headers.extend((value.len() as u16).to_be_bytes());
            headers.extend(value.as_bytes());
        }
        let body = serde_json::to_vec(&value).unwrap();
        let mut frame = Vec::new();
        frame.extend(((16 + headers.len() + body.len()) as u32).to_be_bytes());
        frame.extend((headers.len() as u32).to_be_bytes());
        frame.extend(crc32(&frame).to_be_bytes());
        frame.extend(headers);
        frame.extend(body);
        frame.extend(crc32(&frame).to_be_bytes());
        frame
    }
    fn conversation() -> Vec<u8> {
        let events = [
            ("messageStart", json!({"role":"assistant"})),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex":0,"delta":{"reasoningContent":{"text":"Check"}}}),
            ),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex":0,"delta":{"reasoningContent":{"signature":"signed"}}}),
            ),
            ("contentBlockStop", json!({"contentBlockIndex":0})),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex":1,"delta":{"text":"Hello"}}),
            ),
            ("contentBlockStop", json!({"contentBlockIndex":1})),
            ("messageStop", json!({"stopReason":"end_turn"})),
            (
                "metadata",
                json!({"usage":{"inputTokens":11,"outputTokens":3,"cacheReadInputTokens":2},"metrics":{"latencyMs":5}}),
            ),
        ];
        events.into_iter().flat_map(|(k, v)| frame(k, v)).collect()
    }
    #[test]
    fn sigv4_matches_offline_smithy_vector() {
        let url = Url::parse(
            "https://bedrock-runtime.us-east-1.amazonaws.com/model/test-model/converse-stream",
        )
        .unwrap();
        let body = br#"{"messages":[{"role":"user","content":[{"text":"Hi"}]}],"inferenceConfig":{"maxTokens":32}}"#;
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        sign_request(
            &url,
            &mut headers,
            body,
            "us-east-1",
            "AKIDEXAMPLE",
            "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            Some("SESSIONEXAMPLE"),
            "20250102T030405Z",
        )
        .unwrap();
        assert_eq!(
            headers["x-amz-content-sha256"],
            "007336f1ab38a50df13e4cda5fa2c796db5e9c989cd2ce754f90ffcb77de54a0"
        );
        assert_eq!(headers[AUTHORIZATION], "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20250102/us-east-1/bedrock/aws4_request, SignedHeaders=content-type;host;x-amz-content-sha256;x-amz-date;x-amz-security-token, Signature=42e495c219ceecc47e76d13c50a069d31ad123e26baefaedc3e82f8a9d9b5ab0");
    }
    #[test]
    fn rfc4231_hmac_vectors_and_crc() {
        assert_eq!(
            hex(&hmac_sha256(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
        assert_eq!(amz_date(0), "19700101T000000Z");
        assert_eq!(amz_date(1735787045), "20250102T030405Z");
    }
    #[test]
    fn native_frames_fragmented_at_every_offset_preserve_reasoning_and_usage() {
        let bytes = conversation();
        for split in 0..=bytes.len() {
            let mut decoder = BedrockDecoder::new(source());
            let mut fragments = decoder.push(&bytes[..split]).unwrap();
            fragments.extend(decoder.push(&bytes[split..]).unwrap());
            fragments.extend(decoder.finish().unwrap());
            assert_eq!(
                fragments
                    .iter()
                    .filter_map(|f| match f {
                        ProviderFragment::Content(s) => Some(s.as_str()),
                        _ => None,
                    })
                    .collect::<String>(),
                "Hello"
            );
            assert_eq!(
                fragments
                    .iter()
                    .filter_map(|f| match f {
                        ProviderFragment::Reasoning(s) => Some(s.as_str()),
                        _ => None,
                    })
                    .collect::<String>(),
                "Check"
            );
            assert!(fragments.iter().any(|f| matches!(f, ProviderFragment::Usage(u) if u.input_tokens == 11 && u.cache_hit_tokens == Some(2))));
            let extension = fragments
                .iter()
                .find_map(|f| match f {
                    ProviderFragment::Extension(e) => Some(e),
                    _ => None,
                })
                .unwrap();
            assert_eq!(extension["items"][0]["signature"], "signed");
            assert!(!serde_json::to_string(extension).unwrap().contains("Check"));
            assert!(matches!(
                fragments.last(),
                Some(ProviderFragment::Finished(InferenceStopReason::Completed))
            ));
        }
    }
    #[test]
    fn rejects_corruption_lengths_sse_and_truncated_frames() {
        let good = frame("messageStart", json!({"role":"assistant"}));
        for offset in [0, 4, 8, good.len() - 1] {
            let mut bad = good.clone();
            bad[offset] ^= 1;
            assert!(BedrockDecoder::new(source()).push(&bad).is_err());
        }
        let mut decoder = BedrockDecoder::new(source());
        assert!(decoder.push(b"data: {\"type\":\"start\"}\n\n").is_err());
        let mut decoder = BedrockDecoder::new(source());
        decoder.push(&good[..good.len() - 1]).unwrap();
        assert!(decoder.finish().is_err());
        let mut decoder = BedrockDecoder::new(source());
        decoder.push(&good).unwrap();
        assert!(decoder
            .push(&frame("unexpected", json!({})))
            .unwrap()
            .is_empty());
        assert!(decoder.diagnostics.lock().unwrap().drain(true)[0].contains("unexpected"));
        assert!(event_headers(&[1, b'x', 7, 0, 4, b'a']).is_err());
    }
    #[test]
    fn unknown_events_and_content_blocks_report_without_blocking_known_completion() {
        let mut decoder = BedrockDecoder::new(source());
        let diagnostics = decoder.diagnostics.clone();
        let mut fragments = Vec::new();
        for (kind, value) in [
            ("futureEvent", json!("private-payload")),
            ("messageStart", json!({"role":"assistant"})),
            (
                "contentBlockStart",
                json!({"contentBlockIndex":0,"start":{"futureMedia":"private-media"}}),
            ),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex":0,"delta":{"futureMedia":"private-media"}}),
            ),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex":1,"delta":{"text":"OK","futureMetadata":"private-metadata"}}),
            ),
            ("contentBlockStop", json!({"contentBlockIndex":0})),
            ("contentBlockStop", json!({"contentBlockIndex":1})),
            ("messageStop", json!({"stopReason":"end_turn"})),
            (
                "metadata",
                json!({"usage":{"inputTokens":1,"outputTokens":2}}),
            ),
            ("futureTrailer", json!({})),
        ] {
            fragments.extend(decoder.push(&frame(kind, value)).unwrap());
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
        assert!(reports.len() >= 3);
        assert!(!reports.join(" ").contains("private-"));
        for fragment in fragments {
            if let ProviderFragment::Extension(extension) = fragment {
                assert!(!serde_json::to_string(&extension)
                    .unwrap()
                    .contains("private-"));
            }
        }
        let mut malformed = BedrockDecoder::new(source());
        malformed
            .push(&frame("messageStart", json!({"role":"assistant"})))
            .unwrap();
        assert!(malformed
            .push(&frame(
                "contentBlockDelta",
                json!({"contentBlockIndex":0,"delta":{"text":17,"futureMetadata":true}})
            ))
            .is_err());
    }

    #[test]
    fn tools_need_native_start_valid_json_and_explicit_stop() {
        let mut decoder = BedrockDecoder::new(source());
        decoder
            .push(&frame("messageStart", json!({"role":"assistant"})))
            .unwrap();
        assert!(decoder
            .push(&frame(
                "contentBlockDelta",
                json!({"contentBlockIndex":0,"delta":{"toolUse":{"input":"{}"}}})
            ))
            .is_err());
        let mut decoder = BedrockDecoder::new(source());
        for (kind, value) in [
            ("messageStart", json!({"role":"assistant"})),
            (
                "contentBlockStart",
                json!({"contentBlockIndex":0,"start":{"toolUse":{"toolUseId":"call1","name":"weather"}}}),
            ),
            (
                "contentBlockDelta",
                json!({"contentBlockIndex":0,"delta":{"toolUse":{"input":"{\"city\":\"Oslo\"}"}}}),
            ),
            ("contentBlockStop", json!({"contentBlockIndex":0})),
            ("messageStop", json!({"stopReason":"tool_use"})),
        ] {
            decoder.push(&frame(kind, value)).unwrap();
        }
        let fragments = decoder.finish().unwrap();
        assert!(matches!(
            fragments.last(),
            Some(ProviderFragment::Finished(InferenceStopReason::ToolCalls))
        ));
        let mut decoder = BedrockDecoder::new(source());
        decoder
            .push(&frame("messageStart", json!({"role":"assistant"})))
            .unwrap();
        assert!(decoder
            .push(&frame(
                "messageStop",
                json!({"stopReason":"future_success"})
            ))
            .is_err());
    }
    #[test]
    fn ordered_replay_is_complete_and_never_plaintext_fallback() {
        let input = ReplayInput {
            extension: None,
            guard: Value::Null,
            prefix: String::new(),
            text: "answer".into(),
            reasoning: "think".into(),
        };
        let mut thought = ReplayBlock::new("reasoning");
        thought.reasoning_segments.push([0, 5]);
        thought.signature = Some("sig".into());
        let mut text = ReplayBlock::new("text");
        text.content_segments.push([0, 6]);
        let blocks = restore_blocks(&[thought.clone(), text.clone()], &input, &[]).unwrap();
        assert_eq!(
            serde_json::to_value(blocks).unwrap(),
            json!([{"reasoningContent":{"reasoningText":{"text":"think","signature":"sig"}}},{"text":"answer"}])
        );
        assert!(restore_blocks(&[text], &input, &[]).is_err());
        assert!(restore_blocks(&[thought.clone(), thought], &input, &[]).is_err());
        let mut redacted = ReplayBlock::new("reasoning");
        redacted.redacted = Some(STANDARD.encode(b"opaque"));
        let empty = ReplayInput {
            text: String::new(),
            reasoning: String::new(),
            ..input
        };
        assert_eq!(
            serde_json::to_value(restore_blocks(&[redacted], &empty, &[]).unwrap()).unwrap(),
            json!([{"reasoningContent":{"redactedContent":"b3BhcXVl"}}])
        );
    }

    fn domain() -> DomainRequest {
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages: vec![InferenceMessage::User {
                extension: None,
                content: "Question".into(),
                data: vec![],
            }],
            tools: vec![],
            config: inference_core::InferenceParameters {
                model: "anthropic.claude:1/profile".into(),
                temperature: Some(0.5),
                max_output_tokens: Some(32),
                top_p: Some(0.9),
                stop: vec!["END".into()],
            },
            session_extension: None,
        }
    }
    fn adapter() -> Bedrock<ConverseRequest> {
        configured_adapter(None).unwrap()
    }
    fn configured_adapter(cache: Option<Value>) -> Result<Bedrock<ConverseRequest>> {
        let url = Url::parse("https://example.com/prefix").unwrap();
        let mut config =
            json!({"region":"us-east-1","auth":{"type":"bearer","token":"test-token"}});
        if let Some(cache) = cache {
            config["cache"] = cache;
        }
        Bedrock::new(ProviderRouteInput {
            base_url: &url,
            api_key: "",
            thinking: None,
            reasoning_effort: None,
            provider_config: Some(&config),
        })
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
        let mut input = domain();
        input.messages = messages;
        let request = ConverseRequest::try_from(input).unwrap();
        let http = adapter().process_request(request).unwrap();
        let wire: Value = serde_json::from_slice(&http.body).unwrap();
        let messages = &wire["messages"];
        let parts = &messages[0]["content"];
        assert_eq!(parts, &messages[2]["content"][0]["toolResult"]["content"]);
        assert_eq!(
            parts[1],
            json!({"image":{"format":"png","source":{"bytes":"iVBORw0KGgo="}}})
        );
        assert_eq!(parts.as_array().unwrap().len(), 4);
        for (index, mime) in [(0, "audio/wav"), (2, "video/webm"), (3, "application/pdf")] {
            assert_eq!(
                parts[index],
                json!({"text":format!("[Attachment omitted: {mime} is unsupported on this Bedrock route.]")})
            );
        }
    }

    #[test]
    fn concrete_request_auth_endpoint_and_config_are_explicit() {
        let http = adapter()
            .process_request(ConverseRequest::try_from(domain()).unwrap())
            .unwrap();
        assert_eq!(
            http.url.as_str(),
            "https://example.com/prefix/model/anthropic.claude%3A1%2Fprofile/converse-stream"
        );
        assert_eq!(http.headers[AUTHORIZATION], "Bearer test-token");
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(
            body["messages"],
            json!([{"role":"user","content":[{"text":"Question"}]}])
        );
        assert!(body.get("model").is_none() && body.get("modelId").is_none());
        assert_eq!(
            body["inferenceConfig"],
            json!({"maxTokens":32,"temperature":0.5,"topP":0.9,"stopSequences":["END"]})
        );
        assert!(serde_json::from_value::<BedrockConfig>(
            json!({"region":"us-east-1","auth":{"type":"bearer","token":"t"},"profile":"ambient"})
        )
        .is_err());
        assert!(serde_json::from_value::<BedrockConfig>(json!({"region":"us-east-1","auth":{"type":"bearer","token":"t","secret_access_key":"s"}})).is_err());
        assert!(serde_json::from_value::<BedrockConfig>(json!({"region":"us-east-1","auth":{"type":"sig_v4","access_key_id":"a","secret_access_key":"s"}})).is_ok());
    }
    #[test]
    fn source_bound_native_replay_round_trip_and_mutation_rejection() {
        let adapter = adapter();
        let mut domain = domain();
        let request = ConverseRequest::try_from(domain.clone()).unwrap();
        let source = ReplaySource {
            provider: "bedrock".into(),
            api: ApiFormat::Converse,
            model: request.model,
            scope: adapter.scope.clone(),
            prefix: request.replay_prefix,
        };
        let mut decoder = BedrockDecoder::new(source);
        decoder.push(&conversation()).unwrap();
        let mut extension = None;
        for fragment in decoder.finish().unwrap() {
            if let ProviderFragment::Extension(e) = fragment {
                extension = Some(e);
            }
        }
        domain.messages.push(InferenceMessage::Assistant {
            extension,
            reasoning: Some("Check".into()),
            content: Some("Hello".into()),
            tool_calls: vec![],
        });
        let http = adapter
            .process_request(ConverseRequest::try_from(domain.clone()).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(
            body["messages"][1]["content"],
            json!([{"reasoningContent":{"reasoningText":{"text":"Check","signature":"signed"}}},{"text":"Hello"}])
        );
        if let InferenceMessage::Assistant { content, .. } = &mut domain.messages[1] {
            *content = Some("changed".into());
        }
        assert!(adapter
            .process_request(ConverseRequest::try_from(domain).unwrap())
            .is_err());
        let mut missing = self::domain();
        missing.messages.push(InferenceMessage::Assistant {
            extension: None,
            reasoning: Some("Never leak into visible text".into()),
            content: Some("Answer".into()),
            tool_calls: vec![],
        });
        assert!(adapter
            .process_request(ConverseRequest::try_from(missing).unwrap())
            .is_err());
    }

    #[test]
    fn explicit_cache_points_use_typed_system_tools_and_last_user_unions() {
        let adapter = configured_adapter(Some(
            json!({"system":true,"tools":true,"last_user":true,"ttl":"1h"}),
        ))
        .unwrap();
        assert_ne!(adapter.scope, self::adapter().scope);
        let mut request = domain();
        request.messages.insert(
            0,
            InferenceMessage::System {
                extension: None,
                content: "Instructions".into(),
            },
        );
        request.messages.push(InferenceMessage::Assistant {
            extension: None,
            reasoning: None,
            content: Some("Prior answer".into()),
            tool_calls: vec![],
        });
        request.messages.push(InferenceMessage::User {
            extension: None,
            content: "Latest question".into(),
            data: vec![],
        });
        request.tools.push(inference_core::InferenceToolDefinition {
            name: "weather".into(),
            description: "Read weather".into(),
            input_schema: json!({"type":"object"}),
        });
        let http = adapter
            .process_request(ConverseRequest::try_from(request.clone()).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(
            body["system"],
            json!([{"text":"Instructions"},{"cachePoint":{"type":"default","ttl":"1h"}}])
        );
        assert_eq!(
            body["toolConfig"],
            json!({"tools":[{"toolSpec":{"name":"weather","description":"Read weather","inputSchema":{"json":{"type":"object"}}}},{"cachePoint":{"type":"default","ttl":"1h"}}]})
        );
        assert_eq!(
            body["messages"],
            json!([
                {"role":"user","content":[{"text":"Question"}]},
                {"role":"assistant","content":[{"text":"Prior answer"}]},
                {"role":"user","content":[{"text":"Latest question"},{"cachePoint":{"type":"default","ttl":"1h"}}]}
            ])
        );
        let disabled = self::adapter()
            .process_request(ConverseRequest::try_from(request).unwrap())
            .unwrap();
        assert!(!String::from_utf8(disabled.body)
            .unwrap()
            .contains("cachePoint"));
        let default_ttl = configured_adapter(Some(json!({"last_user":true,"ttl":"default"})))
            .unwrap()
            .process_request(ConverseRequest::try_from(domain()).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&default_ttl.body).unwrap();
        assert_eq!(
            body["messages"][0]["content"][1],
            json!({"cachePoint":{"type":"default"}})
        );
        for cache in [json!({"ttl":"5m"}), json!({"create_cache":true})] {
            let error = configured_adapter(Some(cache))
                .err()
                .expect("unknown cache options rejected");
            assert_eq!(error.kind, InferenceErrorKind::InvalidModelRoute);
        }
        assert!(configured_adapter(Some(json!({"system":true})))
            .unwrap()
            .process_request(ConverseRequest::try_from(domain()).unwrap())
            .is_err());
        assert!(configured_adapter(Some(json!({"tools":true})))
            .unwrap()
            .process_request(ConverseRequest::try_from(domain()).unwrap())
            .is_err());
    }
}
