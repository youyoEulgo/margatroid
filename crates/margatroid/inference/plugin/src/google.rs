use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;

use base64::Engine;
use inference_core::{
    DomainRequest, InferenceError, InferenceErrorKind, InferenceMedia, InferenceMessage,
    InferenceStopReason, InferenceToolCall, InferenceUsage,
};
use reqwest::{
    header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE},
    Method, Url,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::types::{
    normalize, ProviderDecoder, ProviderFragment, ProviderHttpRequest, ProviderRouteInput,
    MAX_RESPONSE_BYTES,
};

type Result<T> = std::result::Result<T, InferenceError>;
fn invalid(message: &'static str) -> InferenceError {
    InferenceError::new(InferenceErrorKind::InvalidParameters, message)
}
fn decode(message: &'static str) -> InferenceError {
    InferenceError::new(InferenceErrorKind::ResponseInvalid, message)
}
fn hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
fn digest_fields(fields: &[&str]) -> String {
    let mut digest = Sha256::new();
    for field in fields {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct GoogleCapabilities {
    pub images: bool,
    pub function_call_ids: bool,
    pub multimodal_function_response: bool,
    pub require_thought_signatures: bool,
    pub thinking_budget: bool,
    pub thinking_level: bool,
    pub strict_tools: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum GoogleThinkingLevel {
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct GoogleThinking {
    pub include_thoughts: bool,
    pub budget_tokens: Option<i32>,
    pub level: Option<GoogleThinkingLevel>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum GoogleToolChoice {
    Auto,
    None,
    Any,
    Validated,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct GoogleConfig {
    pub capabilities: GoogleCapabilities,
    pub thinking: Option<GoogleThinking>,
    pub tool_choice: Option<GoogleToolChoice>,
    pub cached_content: Option<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VertexAuth {
    #[default]
    ApiKey,
    AccessToken,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VertexEndpointScope {
    #[default]
    Project,
    Collection,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct VertexConfig {
    pub google: GoogleConfig,
    pub auth: VertexAuth,
    pub project: Option<String>,
    pub location: Option<String>,
    pub publisher: Option<String>,
    pub endpoint_scope: VertexEndpointScope,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GoogleInlineData {
    mime_type: String,
    data: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GoogleFunctionCall {
    name: String,
    args: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(skip)]
    native_wire_id: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GoogleFunctionResponse {
    name: String,
    response: GoogleFunctionOutput,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parts: Vec<GoogleMediaPart>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum GoogleFunctionOutput {
    Output { output: String },
    Error { error: String },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GoogleMediaPart {
    inline_data: GoogleInlineData,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct GooglePart {
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thought: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thought_signature: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    function_call: Option<GoogleFunctionCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    function_response: Option<GoogleFunctionResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inline_data: Option<GoogleInlineData>,
}
impl From<InferenceMedia> for GoogleInlineData {
    fn from(media: InferenceMedia) -> Self {
        Self {
            mime_type: media.media_type,
            data: media.data,
        }
    }
}
impl GoogleInlineData {
    fn is_image(&self) -> bool {
        self.mime_type.starts_with("image/")
    }
}
impl GooglePart {
    fn text(text: String) -> Self {
        Self {
            text: Some(text),
            ..Self::default()
        }
    }
    fn media(media: InferenceMedia) -> Self {
        Self {
            inline_data: Some(media.into()),
            ..Self::default()
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct GoogleContent {
    role: &'static str,
    parts: Vec<GooglePart>,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct GoogleSystemInstruction {
    parts: Vec<GooglePart>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleTool {
    function_declarations: Vec<GoogleFunctionDeclaration>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleFunctionDeclaration {
    name: String,
    description: String,
    parameters_json_schema: Value,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleToolConfig {
    function_calling_config: GoogleFunctionCallingConfig,
}
#[derive(Clone, Debug, Serialize)]
pub(crate) struct GoogleFunctionCallingConfig {
    mode: GoogleToolChoice,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleThinkingConfig {
    include_thoughts: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_budget: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_level: Option<GoogleThinkingLevel>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleGenerationConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_output_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    stop_sequences: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_config: Option<GoogleThinkingConfig>,
}
#[derive(Clone, Debug)]
struct GoogleSource {
    content_index: usize,
    extension: Option<Map<String, Value>>,
    guard: Value,
    prefix: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GoogleGenerateContentRequest {
    #[serde(skip)]
    #[allow(dead_code)]
    session_identity: String,
    contents: Vec<GoogleContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_instruction: Option<GoogleSystemInstruction>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<GoogleTool>,
    generation_config: GoogleGenerationConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_config: Option<GoogleToolConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cached_content: Option<String>,
    #[serde(skip)]
    model: String,
    #[serde(skip)]
    sources: Vec<GoogleSource>,
    #[serde(skip)]
    prefix: String,
    #[serde(skip)]
    #[allow(dead_code)]
    // Opaque carrier; Google signatures are independent of the client's runtime session seed.
    pub(crate) session_extension: Option<String>,
}

fn calls_guard(calls: &[InferenceToolCall]) -> Vec<Value> {
    calls.iter().map(|call| json!({"id":call.id,"name":call.name,"arguments":hash(&call.arguments.to_string())})).collect()
}
fn guard(content: &str, reasoning: &str, calls: &[InferenceToolCall]) -> Value {
    json!({"content":hash(content),"reasoning":hash(reasoning),"calls":calls_guard(calls)})
}
fn prefixes(request: &DomainRequest) -> (Vec<String>, String) {
    let mut digest = Sha256::new();
    let tools = serde_json::to_vec(&request.tools).expect("validated tools");
    digest.update((tools.len() as u64).to_be_bytes());
    digest.update(tools);
    let mut output = Vec::new();
    for message in &request.messages {
        output.push(format!("{:x}", digest.clone().finalize()));
        let mut value = serde_json::to_value(message).expect("validated message");
        value.as_object_mut().unwrap().remove("extension");
        let bytes = serde_json::to_vec(&value).unwrap();
        digest.update((bytes.len() as u64).to_be_bytes());
        digest.update(bytes);
    }
    (output, format!("{:x}", digest.finalize()))
}
fn rewrite_consts(value: &mut Value) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    for key in [
        "properties",
        "patternProperties",
        "$defs",
        "definitions",
        "dependentSchemas",
    ] {
        if let Some(map) = object.get_mut(key).and_then(Value::as_object_mut) {
            for schema in map.values_mut() {
                rewrite_consts(schema);
            }
        }
    }
    for key in [
        "items",
        "additionalProperties",
        "contains",
        "not",
        "if",
        "then",
        "else",
        "allOf",
        "anyOf",
        "oneOf",
        "prefixItems",
    ] {
        if let Some(schema) = object.get_mut(key) {
            if let Some(items) = schema.as_array_mut() {
                for item in items {
                    rewrite_consts(item);
                }
            } else {
                rewrite_consts(schema);
            }
        }
    }
    if !object.contains_key("enum")
        && object
            .get("const")
            .is_some_and(|v| v.is_string() || v.is_number())
    {
        let constant = object.remove("const").unwrap();
        object.insert("enum".into(), json!([constant]));
    }
}
impl TryFrom<DomainRequest> for GoogleGenerateContentRequest {
    type Error = InferenceError;
    fn try_from(mut request: DomainRequest) -> Result<Self> {
        normalize(&mut request)?;
        let (message_prefixes, prefix) = prefixes(&request);
        let mut contents: Vec<GoogleContent> = Vec::new();
        let mut system_parts = Vec::new();
        let mut sources = Vec::new();
        let mut pending: HashMap<String, String> = HashMap::new();
        for (index, message) in request.messages.into_iter().enumerate() {
            match message {
                InferenceMessage::System { content, .. } => {
                    if !contents.is_empty() {
                        return Err(invalid(
                            "Google cannot express a system instruction after conversation content",
                        ));
                    }
                    system_parts.push(GooglePart::text(content));
                }
                InferenceMessage::User { content, data, .. } => {
                    let mut parts = Vec::new();
                    if !content.is_empty() || data.is_empty() {
                        parts.push(GooglePart::text(content));
                    }
                    parts.extend(data.into_iter().map(GooglePart::media));
                    contents.push(GoogleContent {
                        role: "user",
                        parts,
                    });
                }
                InferenceMessage::Assistant {
                    content,
                    reasoning,
                    tool_calls,
                    extension,
                } => {
                    let source = GoogleSource {
                        content_index: contents.len(),
                        extension,
                        guard: guard(
                            content.as_deref().unwrap_or(""),
                            reasoning.as_deref().unwrap_or(""),
                            &tool_calls,
                        ),
                        prefix: message_prefixes[index].clone(),
                    };
                    let mut parts = Vec::new();
                    if let Some(text) = reasoning.filter(|text| !text.is_empty()) {
                        parts.push(GooglePart {
                            text: Some(text),
                            thought: Some(true),
                            ..GooglePart::default()
                        });
                    }
                    if let Some(text) = content.filter(|text| !text.is_empty()) {
                        parts.push(GooglePart::text(text));
                    }
                    for call in tool_calls {
                        pending.insert(call.id.clone(), call.name.clone());
                        parts.push(GooglePart {
                            function_call: Some(GoogleFunctionCall {
                                name: call.name,
                                args: call.arguments,
                                id: Some(call.id),
                                native_wire_id: None,
                            }),
                            ..GooglePart::default()
                        });
                    }
                    contents.push(GoogleContent {
                        role: "model",
                        parts,
                    });
                    sources.push(source);
                }
                InferenceMessage::Tool {
                    call_id,
                    content,
                    data,
                    failed,
                    ..
                } => {
                    let name = pending.remove(&call_id).ok_or_else(|| {
                        invalid("Google tool result has no matching function call")
                    })?;
                    let media_parts = data
                        .into_iter()
                        .map(|media| GoogleMediaPart {
                            inline_data: media.into(),
                        })
                        .collect();
                    let part = GooglePart {
                        function_response: Some(GoogleFunctionResponse {
                            name,
                            id: Some(call_id),
                            response: if failed {
                                GoogleFunctionOutput::Error { error: content }
                            } else {
                                GoogleFunctionOutput::Output { output: content }
                            },
                            parts: media_parts,
                        }),
                        ..GooglePart::default()
                    };
                    if let Some(last) = contents.last_mut().filter(|last| {
                        last.role == "user"
                            && last
                                .parts
                                .iter()
                                .any(|part| part.function_response.is_some())
                    }) {
                        last.parts.push(part);
                    } else {
                        contents.push(GoogleContent {
                            role: "user",
                            parts: vec![part],
                        });
                    }
                }
            }
        }
        if contents.is_empty() {
            return Err(invalid("Google requires conversation content"));
        }
        let tools = if request.tools.is_empty() {
            vec![]
        } else {
            vec![GoogleTool {
                function_declarations: request
                    .tools
                    .into_iter()
                    .map(|tool| {
                        let mut schema = tool.input_schema;
                        rewrite_consts(&mut schema);
                        GoogleFunctionDeclaration {
                            name: tool.name,
                            description: tool.description,
                            parameters_json_schema: schema,
                        }
                    })
                    .collect(),
            }]
        };
        Ok(Self {
            contents,
            system_instruction: (!system_parts.is_empty()).then_some(GoogleSystemInstruction {
                parts: system_parts,
            }),
            tools,
            generation_config: GoogleGenerationConfig {
                temperature: request.config.temperature,
                max_output_tokens: request.config.max_output_tokens,
                top_p: request.config.top_p,
                stop_sequences: request.config.stop,
                thinking_config: None,
            },
            tool_config: None,
            cached_content: None,
            model: request.config.model,
            sources,
            prefix,
            session_identity: request.session_identity,
            session_extension: request.session_extension,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum GoogleNativePart {
    Text {
        reasoning: bool,
        start: usize,
        len: usize,
        signature: Option<String>,
    },
    Call {
        index: usize,
        wire_id: Option<String>,
        signature: Option<String>,
    },
    Signature {
        signature: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GoogleNativeEnvelope {
    version: u8,
    provider: String,
    api: String,
    model: String,
    scope: String,
    prefix: String,
    guard: Value,
    parts: Vec<GoogleNativePart>,
}
fn valid_signature(signature: &str) -> bool {
    !signature.is_empty()
        && signature.len().is_multiple_of(4)
        && (base64::engine::general_purpose::STANDARD
            .decode(signature)
            .is_ok()
            || base64::engine::general_purpose::URL_SAFE
                .decode(signature)
                .is_ok())
}
fn valid_route_segment(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !value.contains("..")
}
fn validate_config(
    config: &GoogleConfig,
    thinking: Option<&str>,
    effort: Option<&str>,
) -> Result<()> {
    if thinking.is_some() || effort.is_some() {
        return Err(invalid(
            "Google thinking requires explicit provider_config.thinking controls",
        ));
    }
    if let Some(thinking) = &config.thinking {
        if thinking.budget_tokens.is_some() && thinking.level.is_some() {
            return Err(invalid(
                "Google thinking budget and level are mutually exclusive",
            ));
        }
        if thinking.budget_tokens.is_some_and(|value| value < -1)
            || (thinking.budget_tokens.is_some() && !config.capabilities.thinking_budget)
            || (thinking.level.is_some() && !config.capabilities.thinking_level)
        {
            return Err(invalid(
                "Google thinking control is unsupported by explicit capabilities",
            ));
        }
    }
    if matches!(config.tool_choice, Some(GoogleToolChoice::Validated))
        && !config.capabilities.strict_tools
    {
        return Err(invalid(
            "Google VALIDATED tool mode requires strict_tools capability",
        ));
    }
    if config
        .cached_content
        .as_ref()
        .is_some_and(|value| value.is_empty() || value.chars().any(char::is_control))
    {
        return Err(invalid("invalid Google cached content resource"));
    }
    Ok(())
}
struct GoogleTransport {
    base: Url,
    credential: String,
    bearer: bool,
    config: GoogleConfig,
    provider: &'static str,
    api: &'static str,
    resource_prefix: String,
    scope: String,
}
pub(crate) struct Google<T> {
    transport: GoogleTransport,
    request: PhantomData<T>,
}
pub(crate) struct Vertex<T> {
    transport: GoogleTransport,
    request: PhantomData<T>,
}
impl Google<GoogleGenerateContentRequest> {
    pub(crate) fn new(route: ProviderRouteInput<'_>) -> Result<Self> {
        let config: GoogleConfig =
            serde_json::from_value(route.provider_config.cloned().unwrap_or_else(|| json!({})))
                .map_err(|_| invalid("invalid Google provider_config"))?;
        validate_config(&config, route.thinking, route.reasoning_effort)?;
        Ok(Self {
            transport: GoogleTransport::new(
                route.base_url,
                route.api_key,
                false,
                config,
                "google",
                "google_generative_ai",
                "models/".into(),
            )?,
            request: PhantomData,
        })
    }
    pub(crate) fn process_request(
        &self,
        request: GoogleGenerateContentRequest,
    ) -> Result<ProviderHttpRequest> {
        self.transport.prepare(request, false)
    }
}
impl Vertex<GoogleGenerateContentRequest> {
    pub(crate) fn new(route: ProviderRouteInput<'_>) -> Result<Self> {
        let config: VertexConfig =
            serde_json::from_value(route.provider_config.cloned().unwrap_or_else(|| json!({})))
                .map_err(|_| invalid("invalid Vertex provider_config"))?;
        validate_config(&config.google, route.thinking, route.reasoning_effort)?;
        let publisher = config.publisher.as_deref().unwrap_or("google");
        if !valid_route_segment(publisher) {
            return Err(invalid("invalid explicit Vertex publisher"));
        }
        let prefix = match config.endpoint_scope {
            VertexEndpointScope::Project => {
                let project = config
                    .project
                    .as_deref()
                    .filter(|s| valid_route_segment(s))
                    .ok_or_else(|| invalid("Vertex project endpoint requires explicit project"))?;
                let location = config
                    .location
                    .as_deref()
                    .filter(|s| valid_route_segment(s))
                    .ok_or_else(|| invalid("Vertex project endpoint requires explicit location"))?;
                format!("projects/{project}/locations/{location}/publishers/{publisher}/models/")
            }
            VertexEndpointScope::Collection => {
                if config.project.is_some() || config.location.is_some() {
                    return Err(invalid(
                        "Vertex collection endpoint must not include project/location",
                    ));
                }
                format!("publishers/{publisher}/models/")
            }
        };
        Ok(Self {
            transport: GoogleTransport::new(
                route.base_url,
                route.api_key,
                matches!(config.auth, VertexAuth::AccessToken),
                config.google,
                "vertex",
                "google_vertex",
                prefix,
            )?,
            request: PhantomData,
        })
    }
    pub(crate) fn process_request(
        &self,
        request: GoogleGenerateContentRequest,
    ) -> Result<ProviderHttpRequest> {
        self.transport.prepare(request, true)
    }
}
impl GoogleTransport {
    fn new(
        base: &Url,
        credential: &str,
        bearer: bool,
        config: GoogleConfig,
        provider: &'static str,
        api: &'static str,
        resource_prefix: String,
    ) -> Result<Self> {
        if credential.trim().is_empty()
            || credential.chars().any(char::is_control)
            || base.query().is_some()
            || base.fragment().is_some()
            || !matches!(base.scheme(), "http" | "https")
            || !base.username().is_empty()
            || base.password().is_some()
        {
            return Err(invalid("invalid Google endpoint or credential"));
        }
        let options =
            serde_json::to_string(&config).map_err(|_| invalid("invalid Google config"))?;
        let scope = digest_fields(&[
            base.as_str(),
            credential,
            if bearer { "bearer" } else { "api_key" },
            &resource_prefix,
            &options,
        ]);
        Ok(Self {
            base: base.clone(),
            credential: credential.into(),
            bearer,
            config,
            provider,
            api,
            resource_prefix,
            scope,
        })
    }
    fn restore(
        &self,
        request: &mut GoogleGenerateContentRequest,
        scope: &str,
    ) -> Result<HashSet<usize>> {
        let mut restored = HashSet::new();
        for source in &request.sources {
            let content = &mut request.contents[source.content_index];
            let Some(extension) = source.extension.clone() else {
                continue;
            };
            let Ok(envelope) =
                serde_json::from_value::<GoogleNativeEnvelope>(Value::Object(extension))
            else {
                continue;
            };
            if envelope.version != 1
                || envelope.provider != self.provider
                || envelope.api != self.api
                || envelope.model != request.model
                || envelope.scope != scope
                || envelope.prefix != source.prefix
                || envelope.guard != source.guard
            {
                continue;
            }
            let text = content
                .parts
                .iter()
                .filter(|p| p.thought != Some(true))
                .filter_map(|p| p.text.as_deref())
                .collect::<String>();
            let reasoning = content
                .parts
                .iter()
                .filter(|p| p.thought == Some(true))
                .filter_map(|p| p.text.as_deref())
                .collect::<String>();
            let calls = content
                .parts
                .iter()
                .filter_map(|p| p.function_call.clone())
                .collect::<Vec<_>>();
            let mut parts = Vec::new();
            let mut text_end = 0;
            let mut reasoning_end = 0;
            let mut seen = HashSet::new();
            for part in envelope.parts {
                parts.push(match part {
                    GoogleNativePart::Text {
                        reasoning: is_reasoning,
                        start,
                        len,
                        signature,
                    } => {
                        let (value, end) = if is_reasoning {
                            (&reasoning, &mut reasoning_end)
                        } else {
                            (&text, &mut text_end)
                        };
                        if start != *end {
                            return Err(invalid("Google replay text ranges overlap or leave gaps"));
                        }
                        let stop = start
                            .checked_add(len)
                            .ok_or_else(|| invalid("invalid Google replay text range"))?;
                        let slice = value
                            .get(start..stop)
                            .ok_or_else(|| invalid("invalid Google replay UTF-8 text range"))?;
                        *end = stop;
                        if signature.as_deref().is_some_and(|s| !valid_signature(s)) {
                            return Err(invalid("invalid Google thought signature"));
                        }
                        GooglePart {
                            text: Some(slice.into()),
                            thought: is_reasoning.then_some(true),
                            thought_signature: signature,
                            ..GooglePart::default()
                        }
                    }
                    GoogleNativePart::Call {
                        index,
                        wire_id,
                        signature,
                    } => {
                        if !seen.insert(index) {
                            return Err(invalid("duplicate Google replay call"));
                        }
                        let mut call = calls
                            .get(index)
                            .ok_or_else(|| invalid("Google replay call index out of bounds"))?
                            .clone();
                        call.native_wire_id = wire_id;
                        if signature.as_deref().is_some_and(|s| !valid_signature(s)) {
                            return Err(invalid("invalid Google thought signature"));
                        }
                        GooglePart {
                            function_call: Some(call),
                            thought_signature: signature,
                            ..GooglePart::default()
                        }
                    }
                    GoogleNativePart::Signature { signature } => {
                        if !valid_signature(&signature) {
                            return Err(invalid("invalid Google thought signature"));
                        }
                        GooglePart {
                            thought_signature: Some(signature),
                            ..GooglePart::default()
                        }
                    }
                });
            }
            if text_end != text.len()
                || reasoning_end != reasoning.len()
                || seen.len() != calls.len()
            {
                return Err(invalid("Google replay does not cover the complete message"));
            }
            content.parts = parts;
            restored.insert(source.content_index);
        }
        Ok(restored)
    }
    fn prepare(
        &self,
        mut request: GoogleGenerateContentRequest,
        vertex: bool,
    ) -> Result<ProviderHttpRequest> {
        if !valid_route_segment(&request.model) {
            return Err(invalid("Google model must be an explicit resource segment"));
        }
        let restored = self.restore(&mut request, &self.scope)?;
        if request
            .contents
            .iter()
            .any(|content| content.parts.is_empty())
        {
            return Err(invalid(
                "Google cannot express an empty message without native parts",
            ));
        }
        let caps = &self.config.capabilities;
        let mut ids = HashMap::new();
        let mut wire_ids = HashSet::new();
        let mut call_positions = HashMap::new();
        let history_ids = request
            .contents
            .iter()
            .flat_map(|content| content.parts.iter())
            .filter_map(|part| part.function_call.as_ref())
            .filter_map(|call| call.id.clone())
            .collect::<HashSet<_>>();
        let mut contents = Vec::new();
        for (content_index, mut content) in std::mem::take(&mut request.contents)
            .into_iter()
            .enumerate()
        {
            let mut extra_media = Vec::new();
            // Name-only APIs correlate parallel results in the original call order.
            if !caps.function_call_ids
                && content
                    .parts
                    .iter()
                    .all(|part| part.function_response.is_some())
            {
                content.parts.sort_by_key(|part| {
                    part.function_response
                        .as_ref()
                        .and_then(|response| response.id.as_ref())
                        .and_then(|id| call_positions.get(id))
                        .copied()
                        .unwrap_or(usize::MAX)
                });
            }
            if caps.require_thought_signatures
                && content
                    .parts
                    .iter()
                    .any(|part| part.function_call.is_some() || part.thought == Some(true))
                && (!restored.contains(&content_index)
                    || !content
                        .parts
                        .iter()
                        .any(|part| part.thought_signature.is_some()))
            {
                return Err(invalid(
                    "Google route requires source-bound thought signatures for assistant history",
                ));
            }
            for part in &mut content.parts {
                if !caps.images
                    && part
                        .inline_data
                        .as_ref()
                        .is_some_and(GoogleInlineData::is_image)
                {
                    return Err(invalid("Google route does not support images"));
                }
                if let Some(call) = &mut part.function_call {
                    let internal = call
                        .id
                        .take()
                        .ok_or_else(|| invalid("missing internal Google call ID"))?;
                    call_positions.insert(internal.clone(), call_positions.len());
                    if caps.function_call_ids {
                        let source = call.native_wire_id.as_deref().unwrap_or(&internal);
                        let candidate = if source.len() <= 64
                            && source
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                        {
                            source.to_owned()
                        } else {
                            if call.native_wire_id.is_some() {
                                return Err(invalid(
                                    "Google native call ID cannot be replayed without changing it",
                                ));
                            }
                            format!("call_{}", &hash(&internal)[..48])
                        };
                        if !wire_ids.insert(candidate.clone()) {
                            return Err(invalid("Google call ID collision"));
                        }
                        ids.insert(internal, candidate.clone());
                        call.id = Some(candidate);
                    }
                }
                if let Some(response) = &mut part.function_response {
                    let internal = response
                        .id
                        .take()
                        .ok_or_else(|| invalid("missing internal Google result ID"))?;
                    if caps.function_call_ids {
                        response.id = Some(
                            ids.get(&internal)
                                .ok_or_else(|| invalid("Google result ID has no call"))?
                                .clone(),
                        );
                    }
                    if !caps.images
                        && response
                            .parts
                            .iter()
                            .any(|part| part.inline_data.is_image())
                    {
                        return Err(invalid("Google route does not support tool result images"));
                    }
                    if !caps.multimodal_function_response {
                        if !response.parts.is_empty() {
                            extra_media.push(GooglePart::text(format!(
                                "Media from function {} (tool_call_id: {}):",
                                response.name, internal
                            )));
                        }
                        extra_media.extend(std::mem::take(&mut response.parts).into_iter().map(
                            |media| GooglePart {
                                inline_data: Some(media.inline_data),
                                ..GooglePart::default()
                            },
                        ));
                    }
                }
            }
            // Older Gemini APIs accept tool media as user parts following the responses.
            contents.push(content);
            if !extra_media.is_empty() {
                let mut parts = vec![GooglePart::text("Tool result media:".into())];
                parts.extend(extra_media);
                contents.push(GoogleContent {
                    role: "user",
                    parts,
                });
            }
        }
        request.contents = contents;
        request.generation_config.thinking_config =
            self.config
                .thinking
                .as_ref()
                .map(|thinking| GoogleThinkingConfig {
                    include_thoughts: thinking.include_thoughts,
                    thinking_budget: thinking.budget_tokens,
                    thinking_level: thinking.level.clone(),
                });
        request.tool_config = self
            .config
            .tool_choice
            .clone()
            .map(|mode| GoogleToolConfig {
                function_calling_config: GoogleFunctionCallingConfig { mode },
            });
        request.cached_content = self.config.cached_content.clone();
        let url = Url::parse(&format!(
            "{}/{}{}:streamGenerateContent?alt=sse",
            self.base.as_str().trim_end_matches('/'),
            self.resource_prefix,
            request.model
        ))
        .map_err(|_| invalid("invalid Google request URL"))?;
        let mut headers = HeaderMap::new();
        let auth = if self.bearer {
            format!("Bearer {}", self.credential)
        } else {
            self.credential.clone()
        };
        let value = HeaderValue::from_str(&auth)
            .map_err(|_| invalid("invalid Google authorization header"))?;
        if self.bearer {
            headers.insert(AUTHORIZATION, value);
        } else {
            headers.insert("x-goog-api-key", value);
        }
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        let mut decoder = GoogleDecoder::new(
            self.provider,
            self.api,
            request.model.clone(),
            self.scope.clone(),
            request.prefix.clone(),
        );
        decoder.ids.extend(history_ids);
        let body = serde_json::to_vec(&request)
            .map_err(|_| invalid("Google request serialization failed"))?;
        Ok(ProviderHttpRequest {
            method: Method::POST,
            url,
            headers,
            body,
            decoder: if vertex {
                ProviderDecoder::Vertex(decoder)
            } else {
                ProviderDecoder::Google(decoder)
            },
        })
    }
}

/// Native SSE state. Replay metadata contains ranges and signatures, never text copies.
pub(crate) struct GoogleDecoder {
    pub(crate) diagnostics: crate::types::SharedDecoderDiagnostics,
    buffer: Vec<u8>,
    data: Vec<u8>,
    bytes: usize,
    reason: Option<InferenceStopReason>,
    provider: String,
    api: String,
    model: String,
    scope: String,
    prefix: String,
    content: Sha256,
    reasoning: Sha256,
    content_len: usize,
    reasoning_len: usize,
    parts: Vec<GoogleNativePart>,
    calls: Vec<InferenceToolCall>,
    ids: HashSet<String>,
    response_id: Option<String>,
}
impl GoogleDecoder {
    pub(crate) fn new(
        provider: &str,
        api: &str,
        model: String,
        scope: String,
        prefix: String,
    ) -> Self {
        Self {
            diagnostics: Default::default(),
            buffer: vec![],
            data: vec![],
            bytes: 0,
            reason: None,
            provider: provider.into(),
            api: api.into(),
            model,
            scope,
            prefix,
            content: Sha256::new(),
            reasoning: Sha256::new(),
            content_len: 0,
            reasoning_len: 0,
            parts: vec![],
            calls: vec![],
            ids: HashSet::new(),
            response_id: None,
        }
    }
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<ProviderFragment>> {
        self.bytes = self
            .bytes
            .checked_add(chunk.len())
            .filter(|size| *size <= MAX_RESPONSE_BYTES)
            .ok_or_else(|| decode("Google stream exceeds response limit"))?;
        self.buffer.extend_from_slice(chunk);
        let mut output = Vec::new();
        while let Some(index) = self.buffer.iter().position(|byte| *byte == b'\n') {
            let mut line = self.buffer.drain(..=index).collect::<Vec<_>>();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            self.line(&line, &mut output)?;
        }
        Ok(output)
    }
    fn line(&mut self, line: &[u8], output: &mut Vec<ProviderFragment>) -> Result<()> {
        if line.is_empty() {
            self.dispatch(output)?;
        } else if let Some(mut value) = line.strip_prefix(b"data:") {
            if value.first() == Some(&b' ') {
                value = &value[1..];
            }
            if !self.data.is_empty() {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value);
        }
        Ok(())
    }
    fn dispatch(&mut self, output: &mut Vec<ProviderFragment>) -> Result<()> {
        if self.data.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut self.data);
        if data == b"[DONE]" {
            return Ok(());
        }
        let value: Value =
            serde_json::from_slice(&data).map_err(|_| decode("invalid Google SSE JSON"))?;
        if value.get("error").is_some() {
            return Err(decode("Google stream returned a native error"));
        }
        let fields = value
            .as_object()
            .ok_or_else(|| decode("invalid Google response object"))?;
        let unknown = fields
            .keys()
            .filter(|key| {
                !matches!(
                    key.as_str(),
                    "candidates"
                        | "promptFeedback"
                        | "usageMetadata"
                        | "modelVersion"
                        | "responseId"
                        | "createTime"
                )
            })
            .count();
        if unknown > 0 {
            crate::types::report_provider_diagnostic(&self.diagnostics, "google.response.fields".into(), format!("unconverted Google response fields(count={unknown}); continuing supported output"));
        }
        if let Some(id) = value
            .get("responseId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            if self.response_id.is_none() {
                self.response_id = Some(id.into());
            }
        }
        if let Some(block) = value.pointer("/promptFeedback/blockReason") {
            let block = block
                .as_str()
                .ok_or_else(|| decode("invalid Google prompt block reason"))?;
            if !matches!(block, "BLOCK_REASON_UNSPECIFIED" | "") {
                self.reason = Some(InferenceStopReason::ContentFilter);
            }
        }
        if let Some(candidates) = value.get("candidates") {
            let candidates = candidates
                .as_array()
                .ok_or_else(|| decode("invalid Google candidates"))?;
            if candidates.len() > 1 {
                return Err(decode("Google stream returned multiple candidates"));
            }
            if let Some(candidate) = candidates.first() {
                if let Some(index) = candidate.get("index").and_then(Value::as_u64) {
                    if index != 0 {
                        return Err(decode(
                            "Google stream returned an unexpected candidate index",
                        ));
                    }
                }
                if let Some(parts) = candidate.pointer("/content/parts") {
                    let parts = parts
                        .as_array()
                        .ok_or_else(|| decode("invalid Google response parts"))?;
                    for (index, part) in parts.iter().enumerate() {
                        // Distinct signed parts in one native event are not deltas of each other.
                        let allow_merge = index == 0
                            || (part.get("thoughtSignature").is_none()
                                && parts[index - 1].get("thoughtSignature").is_none());
                        self.part(part, output, allow_merge)?;
                    }
                }
                if let Some(reason) = candidate.get("finishReason").and_then(Value::as_str) {
                    let mapped = match reason {
                        "STOP" => {
                            if self.calls.is_empty() {
                                InferenceStopReason::Completed
                            } else {
                                InferenceStopReason::ToolCalls
                            }
                        }
                        "MAX_TOKENS" | "CONTINUATION" => InferenceStopReason::Length,
                        "SAFETY"
                        | "RECITATION"
                        | "BLOCKLIST"
                        | "PROHIBITED_CONTENT"
                        | "SPII"
                        | "IMAGE_SAFETY"
                        | "IMAGE_PROHIBITED_CONTENT"
                        | "IMAGE_RECITATION"
                        | "MODEL_ARMOR" => InferenceStopReason::ContentFilter,
                        _ => {
                            return Err(decode(
                                "Google returned an unsupported or failed finish reason",
                            ))
                        }
                    };
                    self.reason = Some(mapped);
                }
            }
        }
        if let Some(usage) = value.get("usageMetadata") {
            let count = |key: &str| -> Result<u64> {
                match usage.get(key) {
                    None => Ok(0),
                    Some(value) => value
                        .as_u64()
                        .ok_or_else(|| decode("invalid Google token usage")),
                }
            };
            let prompt = count("promptTokenCount")?;
            let cached = count("cachedContentTokenCount")?;
            let input = prompt
                .checked_sub(cached)
                .ok_or_else(|| decode("Google cached token usage exceeds prompt usage"))?;
            let output_tokens = count("candidatesTokenCount")?
                .checked_add(count("thoughtsTokenCount")?)
                .ok_or_else(|| decode("Google token usage overflow"))?;
            output.push(ProviderFragment::Usage(InferenceUsage {
                input_tokens: input,
                output_tokens,
                cache_hit_tokens: Some(cached),
            }));
        }
        Ok(())
    }
    fn part(
        &mut self,
        value: &Value,
        output: &mut Vec<ProviderFragment>,
        allow_merge: bool,
    ) -> Result<()> {
        let object = value
            .as_object()
            .ok_or_else(|| decode("invalid Google response part"))?;
        let unknown_fields = object
            .keys()
            .filter(|key| {
                !matches!(
                    key.as_str(),
                    "text" | "thought" | "thoughtSignature" | "functionCall"
                )
            })
            .count();
        if unknown_fields > 0 {
            crate::types::report_provider_diagnostic(&self.diagnostics, "google.part.fields".into(), format!("unconverted Google response part fields(count={unknown_fields}); continuing supported output"));
        }
        let signature = object
            .get("thoughtSignature")
            .map(|value| {
                value
                    .as_str()
                    .filter(|s| valid_signature(s))
                    .map(str::to_owned)
                    .ok_or_else(|| decode("invalid Google response thought signature"))
            })
            .transpose()?;
        let reasoning = match object.get("thought") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| decode("invalid Google thought marker"))?,
        };
        let mut represented = false;
        if let Some(text) = object.get("text") {
            let text = text
                .as_str()
                .ok_or_else(|| decode("invalid Google response text"))?;
            let (digest, len) = if reasoning {
                (&mut self.reasoning, &mut self.reasoning_len)
            } else {
                (&mut self.content, &mut self.content_len)
            };
            let start = *len;
            *len = len
                .checked_add(text.len())
                .ok_or_else(|| decode("Google text size overflow"))?;
            digest.update(text.as_bytes());
            if let Some(GoogleNativePart::Text {reasoning:previous_reasoning,len,signature:previous_signature,..})=self.parts.last_mut().filter(|part|allow_merge && matches!(part,GoogleNativePart::Text {reasoning:previous,signature:previous_signature,..} if *previous==reasoning && !(previous_signature.is_some() && signature.is_some() && previous_signature!=&signature))) {
                debug_assert_eq!(*previous_reasoning,reasoning);
                *len=len.checked_add(text.len()).ok_or_else(||decode("Google canonical text size overflow"))?;
                if signature.is_some() {*previous_signature=signature.clone();}
            } else {
                self.parts.push(GoogleNativePart::Text {reasoning,start,len:text.len(),signature:signature.clone()});
            }
            if !text.is_empty() {
                output.push(if reasoning {
                    ProviderFragment::Reasoning(text.into())
                } else {
                    ProviderFragment::Content(text.into())
                });
            }
            represented = true;
        }
        if let Some(call) = object.get("functionCall") {
            if represented {
                return Err(decode(
                    "Google response part combines text and function call",
                ));
            }
            let name = call
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| decode("Google function call has no name"))?;
            if call.get("partialArgs").is_some() || call.get("willContinue").is_some() {
                crate::types::report_provider_diagnostic(&self.diagnostics, "google.function.partial".into(), "unconverted Google incremental function arguments; call omitted, continuing supported output".into());
                return Ok(());
            }
            let arguments = call.get("args").cloned().unwrap_or_else(|| json!({}));
            if !arguments.is_object() {
                return Err(decode("invalid Google function arguments"));
            }
            let wire_id = match call.get("id") {
                None => None,
                Some(id) => Some(
                    id.as_str()
                        .filter(|id| !id.is_empty())
                        .ok_or_else(|| decode("invalid Google function call ID"))?
                        .to_owned(),
                ),
            };
            let id_prefix = format!("google_{}", &hash(&self.prefix)[..16]);
            let mut id = wire_id
                .clone()
                .unwrap_or_else(|| format!("{id_prefix}_call_{}", self.calls.len()));
            if self.ids.contains(&id) {
                let mut counter = self.calls.len();
                loop {
                    let candidate = format!("{id_prefix}_call_{counter}");
                    if !self.ids.contains(&candidate) {
                        id = candidate;
                        break;
                    }
                    counter = counter
                        .checked_add(1)
                        .ok_or_else(|| decode("Google call ID allocation overflow"))?;
                }
            }
            self.ids.insert(id.clone());
            let index = self.calls.len();
            self.parts.push(GoogleNativePart::Call {
                index,
                wire_id,
                signature: signature.clone(),
            });
            output.push(ProviderFragment::ToolCallDelta {
                index,
                id: Some(id.clone()),
                name: Some(name.into()),
                arguments: arguments.to_string(),
            });
            self.calls.push(InferenceToolCall {
                id,
                name: name.into(),
                arguments,
            });
            represented = true;
        }
        if !represented {
            if let Some(signature) = signature {
                self.parts.push(GoogleNativePart::Signature { signature });
            } else if unknown_fields == 0 {
                return Err(decode("empty Google response part"));
            }
        }
        Ok(())
    }
    pub(crate) fn finish(mut self) -> Result<Vec<ProviderFragment>> {
        let mut output = Vec::new();
        if !self.buffer.is_empty() {
            let mut line = std::mem::take(&mut self.buffer);
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            self.line(&line, &mut output)?;
        }
        self.dispatch(&mut output)?;
        let reason = self.reason.ok_or_else(|| {
            InferenceError::new(
                InferenceErrorKind::ResponseIncomplete,
                "Google stream ended without a finish reason",
            )
        })?;
        let envelope = GoogleNativeEnvelope {
            version: 1,
            provider: self.provider,
            api: self.api,
            model: self.model,
            scope: self.scope,
            prefix: self.prefix,
            guard: json!({"content":format!("{:x}",self.content.finalize()),"reasoning":format!("{:x}",self.reasoning.finalize()),"calls":calls_guard(&self.calls)}),
            parts: self.parts,
        };
        let extension = serde_json::to_value(envelope)
            .map_err(|_| decode("Google metadata encoding failed"))?
            .as_object()
            .unwrap()
            .clone();
        output.push(ProviderFragment::Extension(extension));
        output.push(ProviderFragment::Finished(reason));
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn decoder() -> GoogleDecoder {
        GoogleDecoder::new(
            "google",
            "google_generative_ai",
            "explicit-model".into(),
            "scope".into(),
            "prefix".into(),
        )
    }
    #[test]
    fn unknown_response_parts_report_and_preserve_text_without_native_payload() {
        let mut decoder = decoder();
        let diagnostics = decoder.diagnostics.clone();
        let value = json!({"futureField":"private-root","candidates":[{"content":{"parts":[{"inlineData":{"data":"private-media"}},{"text":"OK","futureMetadata":"private-metadata"}]},"finishReason":"STOP"}]});
        let mut fragments = decoder
            .push(format!("data: {value}\n\n").as_bytes())
            .unwrap();
        fragments.extend(decoder.finish().unwrap());
        assert!(fragments
            .iter()
            .any(|fragment| matches!(fragment, ProviderFragment::Content(text) if text == "OK")));
        assert!(matches!(
            fragments.last(),
            Some(ProviderFragment::Finished(InferenceStopReason::Completed))
        ));
        let reports = diagnostics.lock().unwrap().drain(true);
        assert!(reports
            .iter()
            .any(|message| message.contains("Google response part")));
        assert!(!reports.join(" ").contains("private-"));
        for fragment in fragments {
            if let ProviderFragment::Extension(extension) = fragment {
                assert!(!serde_json::to_string(&extension)
                    .unwrap()
                    .contains("private-"));
            }
        }
        let mut malformed = super::GoogleDecoder::new(
            "google",
            "google_generative_ai",
            "model".into(),
            "scope".into(),
            "prefix".into(),
        );
        assert!(malformed.push(b"data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":17,\"futureField\":true}]}}]}\n\n").is_err());
    }

    fn input(messages: Vec<InferenceMessage>) -> DomainRequest {
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages,
            tools: vec![],
            config: inference_core::InferenceParameters {
                model: "explicit-model".into(),
                temperature: Some(0.5),
                max_output_tokens: Some(64),
                top_p: Some(0.9),
                stop: vec!["END".into()],
            },
            session_extension: None,
        }
    }
    fn user() -> InferenceMessage {
        InferenceMessage::User {
            extension: None,
            content: "question".into(),
            data: vec![],
        }
    }
    fn google(config: Value) -> Google<GoogleGenerateContentRequest> {
        Google::new(ProviderRouteInput {
            base_url: &Url::parse("https://example.test/v1beta").unwrap(),
            api_key: "explicit-secret",
            thinking: None,
            reasoning_effort: None,
            provider_config: Some(&config),
        })
        .unwrap()
    }
    #[test]
    fn bytewise_sse_tracks_thoughts_tools_usage_and_signatures_without_text_copy() {
        let fixture=concat!("data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"想\",\"thought\":true,\"thoughtSignature\":\"YWJjZA==\"},{\"text\":\"answer\"},{\"functionCall\":{\"name\":\"lookup\",\"args\":{\"x\":1}}}]}}]}\r\n\r\n", "data: {\"candidates\":[{\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":10,\"cachedContentTokenCount\":2,\"candidatesTokenCount\":3,\"thoughtsTokenCount\":4}}\n\n");
        let mut decoder = decoder();
        let mut fragments = Vec::new();
        for byte in fixture.bytes() {
            fragments.extend(decoder.push(&[byte]).unwrap());
        }
        fragments.extend(decoder.finish().unwrap());
        assert!(fragments
            .iter()
            .any(|fragment| matches!(fragment,ProviderFragment::Reasoning(text) if text=="想")));
        assert!(fragments.iter().any(|fragment|matches!(fragment,ProviderFragment::Usage(usage) if usage.input_tokens==8 && usage.output_tokens==7)));
        assert!(matches!(
            fragments.last(),
            Some(ProviderFragment::Finished(InferenceStopReason::ToolCalls))
        ));
        let extension = fragments
            .iter()
            .find_map(|fragment| {
                if let ProviderFragment::Extension(value) = fragment {
                    Some(value)
                } else {
                    None
                }
            })
            .unwrap();
        let serialized = serde_json::to_string(extension).unwrap();
        assert!(!serialized.contains("answer"));
        assert!(!serialized.contains("想"));
        assert!(serialized.contains("YWJjZA=="));
    }
    #[test]
    fn truncated_and_unknown_finish_are_errors() {
        assert!(decoder().finish().is_err());
        let mut value = decoder();
        assert!(value
            .push(b"data: {\"candidates\":[{\"finishReason\":\"MALFORMED_FUNCTION_CALL\"}]}\n\n")
            .is_err());
    }
    #[test]
    fn function_ids_are_deterministic_and_unique_within_response() {
        let mut value = decoder();
        let mut fragments = vec![];
        for call in [
            json!({"functionCall":{"name":"same","args":{},"id":"google_call_1"}}),
            json!({"functionCall":{"name":"same","args":{}}}),
            json!({"functionCall":{"name":"same","args":{},"id":"google_call_1"}}),
        ] {
            value.part(&call, &mut fragments, true).unwrap();
        }
        let ids = value
            .calls
            .iter()
            .map(|call| call.id.as_str())
            .collect::<HashSet<_>>();
        assert_eq!(ids.len(), 3);
        assert_eq!(value.calls[0].id, "google_call_1");
    }
    #[test]
    fn actual_rest_body_and_key_header_have_no_sdk_config_wrapper() {
        let adapter = google(
            json!({"capabilities":{"thinking_budget":true},"thinking":{"include_thoughts":true,"budget_tokens":128},"cached_content":"cachedContents/explicit"}),
        );
        let request = GoogleGenerateContentRequest::try_from(input(vec![
            InferenceMessage::System {
                extension: None,
                content: "system".into(),
            },
            user(),
        ]))
        .unwrap();
        let http = adapter.process_request(request).unwrap();
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(
            http.url.as_str(),
            "https://example.test/v1beta/models/explicit-model:streamGenerateContent?alt=sse"
        );
        assert_eq!(http.headers["x-goog-api-key"], "explicit-secret");
        assert!(!http.headers.contains_key(AUTHORIZATION));
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "system");
        assert_eq!(
            body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
            128
        );
        assert_eq!(body["cachedContent"], "cachedContents/explicit");
        assert!(body.get("model").is_none());
        assert!(body.get("config").is_none());
    }
    #[test]
    fn native_replay_preserves_order_and_rejects_changed_scope() {
        let config = json!({"capabilities":{"require_thought_signatures":true}});
        let adapter = google(config.clone());
        let mut initial = input(vec![user()]);
        initial.session_extension = Some("old-runtime-seed".into());
        let http = adapter
            .process_request(GoogleGenerateContentRequest::try_from(initial).unwrap())
            .unwrap();
        let ProviderDecoder::Google(mut native) = http.decoder else {
            panic!("wrong decoder")
        };
        let fixture=b"data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"a\"},{\"text\":\"r\",\"thought\":true,\"thoughtSignature\":\"YWJjZA==\"},{\"text\":\"b\"}]},\"finishReason\":\"STOP\"}]}\n\n";
        native.push(fixture).unwrap();
        let fragments = native.finish().unwrap();
        let extension = fragments
            .into_iter()
            .find_map(|fragment| {
                if let ProviderFragment::Extension(value) = fragment {
                    Some(value)
                } else {
                    None
                }
            })
            .unwrap();
        let mut history = input(vec![
            user(),
            InferenceMessage::Assistant {
                extension: Some(extension),
                content: Some("ab".into()),
                reasoning: Some("r".into()),
                tool_calls: vec![],
            },
            user(),
        ]);
        history.session_extension = Some("new-runtime-seed-after-restart".into());
        let request = GoogleGenerateContentRequest::try_from(history.clone()).unwrap();
        let replay = adapter.process_request(request).unwrap();
        let wire: Value = serde_json::from_slice(&replay.body).unwrap();
        assert_eq!(
            wire["contents"][1]["parts"],
            json!([{"text":"a"},{"text":"r","thought":true,"thoughtSignature":"YWJjZA=="},{"text":"b"}])
        );
        let changed = Google::new(ProviderRouteInput {
            base_url: &Url::parse("https://changed.test/v1beta").unwrap(),
            api_key: "explicit-secret",
            thinking: None,
            reasoning_effort: None,
            provider_config: Some(&config),
        })
        .unwrap();
        assert!(changed
            .process_request(GoogleGenerateContentRequest::try_from(history).unwrap())
            .is_err());
    }
    #[test]
    fn non_image_media_preserves_mime_and_bytes_without_image_capability() {
        let data = vec![
            InferenceMedia {
                media_type: "audio/wav".into(),
                data: "UklGRiQAAABXQVZFZm10IA==".into(),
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
        let expected = data
            .iter()
            .map(|item| json!({"inlineData":{"mimeType":item.media_type,"data":item.data}}))
            .collect::<Vec<_>>();
        let request = GoogleGenerateContentRequest::try_from(input(vec![
            InferenceMessage::User {
                extension: None,
                content: String::new(),
                data: data.clone(),
            },
            InferenceMessage::Assistant {
                extension: None,
                content: None,
                reasoning: None,
                tool_calls: vec![InferenceToolCall {
                    id: "call1".into(),
                    name: "lookup".into(),
                    arguments: json!({}),
                }],
            },
            InferenceMessage::Tool {
                extension: None,
                call_id: "call1".into(),
                content: "result".into(),
                data,
                failed: false,
            },
        ]))
        .unwrap();
        let http = google(json!({})).process_request(request.clone()).unwrap();
        let wire: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(wire["contents"][0]["parts"], json!(expected));
        let fallback = wire["contents"][3]["parts"].as_array().unwrap();
        assert!(!json!(fallback).to_string().to_lowercase().contains("image"));
        assert!(fallback[1]["text"].as_str().unwrap().contains("call1"));
        assert_eq!(&fallback[2..], expected.as_slice());

        let config = json!({"project":"project-id","location":"global","google":{"capabilities":{"multimodal_function_response":true}}});
        let vertex = Vertex::new(ProviderRouteInput {
            base_url: &Url::parse("https://example.test/v1").unwrap(),
            api_key: "token",
            thinking: None,
            reasoning_effort: None,
            provider_config: Some(&config),
        })
        .unwrap();
        let http = vertex.process_request(request).unwrap();
        let wire: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(wire["contents"][0]["parts"], json!(expected));
        assert_eq!(
            wire["contents"][2]["parts"][0]["functionResponse"]["parts"],
            json!(expected)
        );
    }

    #[test]
    fn tool_results_keep_every_image_and_name_correlation() {
        let adapter = google(
            json!({"capabilities":{"images":true,"multimodal_function_response":true,"function_call_ids":true}}),
        );
        let history = input(vec![
            user(),
            InferenceMessage::Assistant {
                extension: None,
                content: Some("calling".into()),
                reasoning: None,
                tool_calls: vec![InferenceToolCall {
                    id: "mcl original id".into(),
                    name: "lookup".into(),
                    arguments: json!({}),
                }],
            },
            InferenceMessage::Tool {
                extension: None,
                call_id: "mcl original id".into(),
                content: "two images".into(),
                data: vec![
                    InferenceMedia {
                        media_type: "image/png".into(),
                        data: "iVBORw0KGgo=".into(),
                    },
                    InferenceMedia {
                        media_type: "image/png".into(),
                        data: "iVBORw0KGgo=".into(),
                    },
                ],
                failed: true,
            },
        ]);
        let original = GoogleGenerateContentRequest::try_from(history).unwrap();
        assert_eq!(
            original.contents[1].parts[1]
                .function_call
                .as_ref()
                .unwrap()
                .id
                .as_deref(),
            Some("mcl original id")
        );
        assert!(google(json!({})).process_request(original.clone()).is_err());
        let fallback = google(json!({"capabilities":{"images":true}}))
            .process_request(original.clone())
            .unwrap();
        let fallback: Value = serde_json::from_slice(&fallback.body).unwrap();
        let image_parts = fallback["contents"][3]["parts"].as_array().unwrap();
        assert!(image_parts.iter().any(|part| part
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| text.contains("mcl original id") && text.contains("lookup"))));
        assert_eq!(
            image_parts
                .iter()
                .filter(|part| part.get("inlineData").is_some())
                .count(),
            2
        );
        let http = adapter.process_request(original).unwrap();
        let wire: Value = serde_json::from_slice(&http.body).unwrap();
        let call = &wire["contents"][1]["parts"][1]["functionCall"];
        let response = &wire["contents"][2]["parts"][0]["functionResponse"];
        assert_eq!(call["id"], response["id"]);
        assert_eq!(response["name"], "lookup");
        assert_eq!(response["response"]["error"], "two images");
        assert_eq!(response["parts"].as_array().unwrap().len(), 2);
    }
    #[test]
    fn vertex_bearer_and_explicit_project_route_are_distinct_from_api_key() {
        let config = json!({"auth":"access_token","project":"project-id","location":"global"});
        let adapter = Vertex::new(ProviderRouteInput {
            base_url: &Url::parse("https://example.test/v1").unwrap(),
            api_key: "token",
            thinking: None,
            reasoning_effort: None,
            provider_config: Some(&config),
        })
        .unwrap();
        let http = adapter
            .process_request(GoogleGenerateContentRequest::try_from(input(vec![user()])).unwrap())
            .unwrap();
        assert_eq!(http.headers[AUTHORIZATION], "Bearer token");
        assert!(!http.headers.contains_key("x-goog-api-key"));
        assert!(http.url.path().contains(
            "/projects/project-id/locations/global/publishers/google/models/explicit-model:"
        ));
        assert!(serde_json::from_value::<GoogleConfig>(
            json!({"arbitrary_patch":{"model":"wrong"}})
        )
        .is_err());
    }
    #[test]
    fn native_sse_chunk_boundaries_do_not_change_canonical_replay_parts() {
        let adapter = google(json!({"capabilities":{"require_thought_signatures":true}}));
        let traces = [
            vec![
                json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"reason","thoughtSignature":"YWJjZA=="},{"text":"answer","thoughtSignature":"ZWZnaA=="}]},"finishReason":"STOP"}]}),
            ],
            vec![
                json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"rea","thoughtSignature":"YWJjZA=="}]}}]}),
                json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"son"}]}}]}),
                json!({"candidates":[{"content":{"parts":[{"text":"ans","thoughtSignature":"ZWZnaA=="}]}}]}),
                json!({"candidates":[{"content":{"parts":[{"text":"wer"}]},"finishReason":"STOP"}]}),
            ],
        ];
        let mut bodies = Vec::new();
        for trace in traces {
            let http = adapter
                .process_request(
                    GoogleGenerateContentRequest::try_from(input(vec![user()])).unwrap(),
                )
                .unwrap();
            let ProviderDecoder::Google(mut decoder) = http.decoder else {
                panic!("wrong decoder")
            };
            for value in trace {
                decoder
                    .push(format!("data: {value}\n\n").as_bytes())
                    .unwrap();
            }
            let extension = decoder
                .finish()
                .unwrap()
                .into_iter()
                .find_map(|fragment| {
                    if let ProviderFragment::Extension(value) = fragment {
                        Some(value)
                    } else {
                        None
                    }
                })
                .unwrap();
            let replay = input(vec![
                user(),
                InferenceMessage::Assistant {
                    extension: Some(extension),
                    content: Some("answer".into()),
                    reasoning: Some("reason".into()),
                    tool_calls: vec![],
                },
                user(),
            ]);
            bodies.push(
                adapter
                    .process_request(GoogleGenerateContentRequest::try_from(replay).unwrap())
                    .unwrap()
                    .body,
            );
        }
        assert_eq!(bodies[0], bodies[1]);
        let wire: Value = serde_json::from_slice(&bodies[0]).unwrap();
        assert_eq!(wire["contents"][1]["parts"].as_array().unwrap().len(), 2);
    }
    #[test]
    fn opaque_only_history_requires_an_actual_native_google_part() {
        let adapter = google(json!({}));
        let history = input(vec![
            user(),
            InferenceMessage::Assistant {
                extension: Some(
                    json!({"provider":"pi","opaque":"foreign"})
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
                content: None,
                reasoning: None,
                tool_calls: vec![],
            },
            user(),
        ]);
        let request = GoogleGenerateContentRequest::try_from(history).unwrap();
        assert!(adapter.process_request(request).is_err());

        let http = adapter
            .process_request(GoogleGenerateContentRequest::try_from(input(vec![user()])).unwrap())
            .unwrap();
        let ProviderDecoder::Google(mut decoder) = http.decoder else {
            panic!("wrong decoder")
        };
        decoder.push(b"data: {\"candidates\":[{\"content\":{\"parts\":[{\"thoughtSignature\":\"YWJjZA==\"}]},\"finishReason\":\"STOP\"}]}\n\n").unwrap();
        let extension = decoder
            .finish()
            .unwrap()
            .into_iter()
            .find_map(|fragment| {
                if let ProviderFragment::Extension(value) = fragment {
                    Some(value)
                } else {
                    None
                }
            })
            .unwrap();
        let history = input(vec![
            user(),
            InferenceMessage::Assistant {
                extension: Some(extension),
                content: None,
                reasoning: None,
                tool_calls: vec![],
            },
            user(),
        ]);
        let http = adapter
            .process_request(GoogleGenerateContentRequest::try_from(history).unwrap())
            .unwrap();
        let wire: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(
            wire["contents"][1]["parts"],
            json!([{"thoughtSignature":"YWJjZA=="}])
        );
    }
    #[test]
    fn independent_signatures_preserve_exact_native_parts() {
        let adapter = google(json!({}));
        let a = json!({"text":"a","thoughtSignature":"YWJjZA=="});
        let b = json!({"text":"b","thoughtSignature":"ZWZnaA=="});
        let c = json!({"text":"c"});
        let cases = [
            (
                vec![vec![a.clone(), b.clone(), c.clone()]],
                json!([a.clone(), b.clone(), c]),
                "abc",
            ),
            (vec![vec![a.clone()], vec![b.clone()]], json!([a, b]), "ab"),
        ];
        for (trace, expected, content) in cases {
            let http = adapter
                .process_request(
                    GoogleGenerateContentRequest::try_from(input(vec![user()])).unwrap(),
                )
                .unwrap();
            let ProviderDecoder::Google(mut decoder) = http.decoder else {
                panic!("wrong decoder")
            };
            for parts in trace {
                let value = json!({"candidates":[{"content":{"parts":parts}}]});
                decoder
                    .push(format!("data: {value}\n\n").as_bytes())
                    .unwrap();
            }
            decoder
                .push(b"data: {\"candidates\":[{\"finishReason\":\"STOP\"}]}\n\n")
                .unwrap();
            let extension = decoder
                .finish()
                .unwrap()
                .into_iter()
                .find_map(|fragment| {
                    if let ProviderFragment::Extension(value) = fragment {
                        Some(value)
                    } else {
                        None
                    }
                })
                .unwrap();
            let history = input(vec![
                user(),
                InferenceMessage::Assistant {
                    extension: Some(extension),
                    content: Some(content.into()),
                    reasoning: None,
                    tool_calls: vec![],
                },
                user(),
            ]);
            let replay = adapter
                .process_request(GoogleGenerateContentRequest::try_from(history).unwrap())
                .unwrap();
            let wire: Value = serde_json::from_slice(&replay.body).unwrap();
            assert_eq!(wire["contents"][1]["parts"], expected);
        }
    }
    #[test]
    fn name_only_parallel_results_follow_call_order_and_images_are_raw_base64() {
        let adapter = google(json!({"capabilities":{"images":true}}));
        let history = input(vec![
            InferenceMessage::User {
                extension: None,
                content: "image".into(),
                data: vec![InferenceMedia {
                    media_type: "image/png".into(),
                    data: "iVBORw0KGgo=".into(),
                }],
            },
            InferenceMessage::Assistant {
                extension: None,
                content: None,
                reasoning: None,
                tool_calls: vec![
                    InferenceToolCall {
                        id: "a".into(),
                        name: "same".into(),
                        arguments: json!({"n":1}),
                    },
                    InferenceToolCall {
                        id: "b".into(),
                        name: "same".into(),
                        arguments: json!({"n":2}),
                    },
                ],
            },
            InferenceMessage::Tool {
                extension: None,
                call_id: "b".into(),
                content: "second".into(),
                data: vec![],
                failed: false,
            },
            InferenceMessage::Tool {
                extension: None,
                call_id: "a".into(),
                content: "first".into(),
                data: vec![],
                failed: false,
            },
        ]);
        let http = adapter
            .process_request(GoogleGenerateContentRequest::try_from(history).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(
            body["contents"][0]["parts"][1]["inlineData"],
            json!({"mimeType":"image/png","data":"iVBORw0KGgo="})
        );
        let responses = body["contents"][2]["parts"].as_array().unwrap();
        assert_eq!(
            responses[0]["functionResponse"]["response"]["output"],
            "first"
        );
        assert_eq!(
            responses[1]["functionResponse"]["response"]["output"],
            "second"
        );
        assert!(responses[0]["functionResponse"].get("id").is_none());
        let invalid_image = input(vec![InferenceMessage::User {
            extension: None,
            content: "image".into(),
            data: vec![InferenceMedia {
                media_type: "image/png".into(),
                data: "data:image/png;base64,iVBORw0KGgo=".into(),
            }],
        }]);
        assert!(GoogleGenerateContentRequest::try_from(invalid_image).is_err());
        assert!(GoogleGenerateContentRequest::try_from(input(vec![
            user(),
            InferenceMessage::System {
                extension: None,
                content: "late system".into()
            }
        ]))
        .is_err());
    }
}
