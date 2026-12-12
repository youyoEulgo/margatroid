//! Azure and ChatGPT Codex policies over the concrete Responses format.
//! Credentials and provider configuration are supplied by the route; this module
//! never discovers credentials, reads environment variables, or starts OAuth.
use std::marker::PhantomData;

use inference_core::{InferenceError, InferenceErrorKind};
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::types::{
    response_input, ApiFormat, NativeDecoder, ProviderDecoder, ProviderHttpRequest,
    ProviderRouteInput, ReplaySource, ResponsesRequest,
};

type Result<T> = std::result::Result<T, InferenceError>;

fn route_error(message: &'static str) -> InferenceError {
    InferenceError::new(InferenceErrorKind::InvalidModelRoute, message)
}

fn request_error(message: &'static str) -> InferenceError {
    InferenceError::new(InferenceErrorKind::InvalidParameters, message)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AzureConfig {
    deployment: String,
    api_version: String,
    auth_mode: AzureAuth,
    #[serde(default)]
    endpoint_mode: AzureEndpoint,
    #[serde(default)]
    developer_role: bool,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum AzureAuth {
    ApiKey,
    BearerToken,
}

// openai 7.59.0 does not place /responses under /deployments/<model>.
// The configured base URL is the entire explicit API prefix (normally /openai/v1).
#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum AzureEndpoint {
    #[default]
    V1,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CodexConfig {
    account_id: String,
    #[serde(default)]
    transport: CodexTransport,
    #[serde(default = "yes")]
    supports_max_output_tokens: bool,
    #[serde(default)]
    service_tier: Option<ServiceTier>,
    #[serde(default = "yes")]
    developer_role: bool,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum CodexTransport {
    #[default]
    Sse,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ServiceTier {
    Auto,
    Default,
    Flex,
    Scale,
    Priority,
    Fast,
    Ultrafast,
}

struct ResponsesTransport {
    base_url: Url,
    credential: String,
    scope: String,
}

impl ResponsesTransport {
    fn new<C: Serialize>(route: &ProviderRouteInput<'_>, config: &C) -> Result<Self> {
        if !matches!(route.base_url.scheme(), "http" | "https")
            || route.base_url.host().is_none()
            || !route.base_url.username().is_empty()
            || route.base_url.password().is_some()
            || route.base_url.query().is_some()
            || route.base_url.fragment().is_some()
        {
            return Err(route_error(
                "Responses base URL must be an explicit HTTP API prefix",
            ));
        }
        if route.api_key.trim().is_empty()
            || route.api_key.chars().any(char::is_control)
            || HeaderValue::from_str(route.api_key).is_err()
        {
            return Err(route_error("invalid configured Responses credential"));
        }
        let config = serde_json::to_vec(config)
            .map_err(|_| route_error("invalid Responses provider configuration"))?;
        let mut hash = Sha256::new();
        for part in [
            route.base_url.as_str().as_bytes(),
            route.api_key.as_bytes(),
            route.thinking.unwrap_or("").as_bytes(),
            route.reasoning_effort.unwrap_or("").as_bytes(),
            config.as_slice(),
        ] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part);
        }
        Ok(Self {
            base_url: route.base_url.clone(),
            credential: route.api_key.to_owned(),
            scope: format!("{:x}", hash.finalize()),
        })
    }

    fn endpoint(&self, suffix: &str) -> Url {
        let mut url = self.base_url.clone();
        let path = format!("{}{}", url.path().trim_end_matches('/'), suffix);
        url.set_path(&path);
        url
    }

    fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
        headers
    }

    fn bearer(&self, headers: &mut HeaderMap) -> Result<()> {
        headers.insert(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", self.credential))
                .map_err(|_| route_error("invalid configured bearer token"))?,
        );
        Ok(())
    }

    fn source(&self, provider: &str, request: &ResponsesRequest) -> ReplaySource {
        ReplaySource {
            provider: provider.into(),
            api: ApiFormat::Responses,
            // Stable route model identity; Azure's deployment is a wire override.
            model: request.model.clone(),
            scope: self.scope.clone(),
            prefix: request.replay_prefix.clone(),
        }
    }
}

#[derive(Serialize)]
struct ReasoningOptions {
    effort: String,
    summary: &'static str,
}

fn reasoning_options(route: &ProviderRouteInput<'_>) -> Result<Option<ReasoningOptions>> {
    if route
        .thinking
        .is_some_and(|mode| !matches!(mode, "enabled" | "disabled"))
    {
        return Err(route_error(
            "Responses thinking must be enabled or disabled",
        ));
    }
    if route.reasoning_effort.is_some_and(|effort| {
        !matches!(
            effort,
            "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
        )
    }) {
        return Err(route_error("unsupported Responses reasoning effort"));
    }
    if route.thinking == Some("disabled")
        && route
            .reasoning_effort
            .is_some_and(|effort| effort != "none")
    {
        return Err(route_error(
            "disabled thinking conflicts with reasoning effort",
        ));
    }
    let effort = match route.thinking {
        Some("disabled") => Some("none"),
        Some("enabled") => Some(route.reasoning_effort.unwrap_or("medium")),
        _ => route.reasoning_effort,
    };
    Ok(effort.map(|effort| ReasoningOptions {
        effort: effort.into(),
        summary: "auto",
    }))
}

#[derive(Serialize)]
struct AzurePayload<'a> {
    #[serde(flatten)]
    request: &'a ResponsesRequest,
    input: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: &'a Option<ReasoningOptions>,
}

#[derive(Serialize)]
struct CodexPayload<'a> {
    #[serde(flatten)]
    request: &'a ResponsesRequest,
    input: Vec<Value>,
    text: TextOptions,
    tool_choice: &'static str,
    parallel_tool_calls: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: &'a Option<ReasoningOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    service_tier: Option<ServiceTier>,
}

#[derive(Serialize)]
struct TextOptions {
    verbosity: &'static str,
}

fn cache_key(session: Option<&str>) -> Option<String> {
    session.map(|session| format!("{:x}", Sha256::digest(session.as_bytes())))
}

fn prepare_input(
    request: &ResponsesRequest,
    source: &ReplaySource,
    developer_role: bool,
) -> Result<Vec<Value>> {
    let mut input = response_input(request, source)?;
    for item in &mut input {
        if developer_role && item["role"] == "system" {
            item["role"] = Value::String("developer".into());
        }
        if item["type"] == "function_call" {
            item["status"] = Value::String("completed".into());
        }
    }
    Ok(input)
}

fn force_stateless_stream(request: &mut ResponsesRequest) {
    request.store = false;
    request.stream = true;
    request.include = vec!["reasoning.encrypted_content".into()];
    request.max_output_tokens = request.max_output_tokens.map(|limit| limit.max(16));
}

fn encoded<T: Serialize>(payload: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(payload).map_err(|_| request_error("Responses request encoding failed"))
}

pub(crate) struct Azure<T> {
    transport: ResponsesTransport,
    config: AzureConfig,
    reasoning: Option<ReasoningOptions>,
    request: PhantomData<T>,
}

impl Azure<ResponsesRequest> {
    pub(crate) fn new(route: ProviderRouteInput<'_>) -> Result<Self> {
        let config: AzureConfig = serde_json::from_value(
            route
                .provider_config
                .cloned()
                .ok_or_else(|| route_error("Azure provider_config is required"))?,
        )
        .map_err(|_| route_error("invalid Azure Responses provider_config"))?;
        for value in [&config.deployment, &config.api_version] {
            if value.trim().is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
                return Err(route_error(
                    "Azure deployment and api_version must be explicit nonempty values",
                ));
            }
        }
        Ok(Self {
            reasoning: reasoning_options(&route)?,
            transport: ResponsesTransport::new(&route, &config)?,
            config,
            request: PhantomData,
        })
    }

    pub(crate) fn process_request(
        &self,
        mut request: ResponsesRequest,
    ) -> Result<ProviderHttpRequest> {
        let source = self.transport.source("azure", &request);
        let input = prepare_input(&request, &source, self.config.developer_role)?;
        let key = cache_key(Some(&request.session_identity));
        let decoder = ProviderDecoder::AzureResponses(NativeDecoder::new(
            ApiFormat::Responses,
            "azure",
            &source.model,
            source.scope,
            source.prefix,
        ));
        force_stateless_stream(&mut request);
        request.model = self.config.deployment.clone();
        let body = encoded(&AzurePayload {
            request: &request,
            input,
            prompt_cache_key: key,
            reasoning: &self.reasoning,
        })?;
        let mut url = self.transport.endpoint("/responses");
        url.query_pairs_mut()
            .append_pair("api-version", &self.config.api_version);
        let mut headers = self.transport.headers();
        match self.config.auth_mode {
            AzureAuth::ApiKey => {
                headers.insert(
                    "api-key",
                    HeaderValue::from_str(&self.transport.credential)
                        .map_err(|_| route_error("invalid Azure API key"))?,
                );
            }
            AzureAuth::BearerToken => self.transport.bearer(&mut headers)?,
        }
        Ok(ProviderHttpRequest::new(
            Method::POST,
            url,
            headers,
            body,
            decoder,
        ))
    }
}

pub(crate) struct Codex<T> {
    transport: ResponsesTransport,
    config: CodexConfig,
    reasoning: Option<ReasoningOptions>,
    request: PhantomData<T>,
}

impl Codex<ResponsesRequest> {
    pub(crate) fn new(route: ProviderRouteInput<'_>) -> Result<Self> {
        let config: CodexConfig = serde_json::from_value(
            route
                .provider_config
                .cloned()
                .ok_or_else(|| route_error("Codex provider_config is required"))?,
        )
        .map_err(|_| route_error("invalid Codex Responses provider_config"))?;
        if config.account_id.trim().is_empty()
            || config.account_id.len() > 256
            || config.account_id.chars().any(char::is_control)
            || HeaderValue::from_str(&config.account_id).is_err()
        {
            return Err(route_error(
                "Codex account_id must be explicitly configured",
            ));
        }
        Ok(Self {
            reasoning: reasoning_options(&route)?,
            transport: ResponsesTransport::new(&route, &config)?,
            config,
            request: PhantomData,
        })
    }

    pub(crate) fn process_request(
        &self,
        mut request: ResponsesRequest,
    ) -> Result<ProviderHttpRequest> {
        if request.top_p.is_some() {
            return Err(request_error("Codex Responses cannot encode top_p"));
        }
        if !self.config.supports_max_output_tokens && request.max_output_tokens.is_some() {
            return Err(request_error(
                "configured Codex model does not accept max_output_tokens",
            ));
        }
        let source = self.transport.source("openai-codex", &request);
        let input = prepare_input(&request, &source, self.config.developer_role)?;
        let key = cache_key(Some(&request.session_identity));
        let decoder = ProviderDecoder::CodexResponses(NativeDecoder::new(
            ApiFormat::Responses,
            "openai-codex",
            &source.model,
            source.scope,
            source.prefix,
        ));
        force_stateless_stream(&mut request);
        let body = encoded(&CodexPayload {
            request: &request,
            input,
            text: TextOptions { verbosity: "low" },
            tool_choice: "auto",
            parallel_tool_calls: true,
            prompt_cache_key: key.clone(),
            reasoning: &self.reasoning,
            service_tier: self.config.service_tier,
        })?;
        // The entire prefix is explicit, normally https://chatgpt.com/backend-api/codex.
        let url = self.transport.endpoint("/responses");
        let mut headers = self.transport.headers();
        self.transport.bearer(&mut headers)?;
        headers.insert(
            "chatgpt-account-id",
            HeaderValue::from_str(&self.config.account_id)
                .map_err(|_| route_error("invalid Codex account_id header"))?,
        );
        headers.insert("originator", HeaderValue::from_static("margatroid"));
        headers.insert(
            "openai-beta",
            HeaderValue::from_static("responses=experimental"),
        );
        if let Some(key) = key {
            let value = HeaderValue::from_str(&key)
                .map_err(|_| request_error("invalid Codex cache identity"))?;
            headers.insert("session-id", value.clone());
            headers.insert("x-client-request-id", value);
        }
        Ok(ProviderHttpRequest::new(
            Method::POST,
            url,
            headers,
            body,
            decoder,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inference_core::{
        DomainRequest, InferenceMessage, InferenceParameters, InferenceStopReason,
    };
    use serde_json::json;

    fn domain() -> DomainRequest {
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages: vec![
                InferenceMessage::System {
                    content: "policy".into(),
                    extension: None,
                },
                InferenceMessage::User {
                    content: "hello".into(),
                    images: vec![],
                    extension: None,
                },
            ],
            tools: vec![],
            config: InferenceParameters {
                model: "route-model".into(),
                max_output_tokens: Some(8),
                temperature: Some(0.5),
                top_p: None,
                stop: vec![],
            },
            session_extension: Some("conversation".into()),
        }
    }

    fn request() -> ResponsesRequest {
        ResponsesRequest::try_from(domain()).unwrap()
    }

    fn route<'a>(url: &'a Url, config: &'a Value) -> ProviderRouteInput<'a> {
        ProviderRouteInput {
            base_url: url,
            api_key: "configured-token",
            thinking: Some("enabled"),
            reasoning_effort: Some("high"),
            provider_config: Some(config),
        }
    }

    #[test]
    fn azure_explicit_v1_deployment_version_and_auth() {
        let url = Url::parse("https://example.invalid/openai/v1").unwrap();
        for (auth, header, expected) in [
            ("api_key", "api-key", "configured-token"),
            ("bearer_token", "authorization", "Bearer configured-token"),
        ] {
            let config =
                json!({"deployment":"actual-deployment","api_version":"v1","auth_mode":auth});
            let adapter = Azure::new(route(&url, &config)).unwrap();
            let outbound = adapter.process_request(request()).unwrap();
            assert_eq!(
                outbound.url.as_str(),
                "https://example.invalid/openai/v1/responses?api-version=v1"
            );
            assert_eq!(outbound.headers[header], expected);
            assert!(!outbound.headers.contains_key(if header == "api-key" {
                "authorization"
            } else {
                "api-key"
            }));
            assert!(!outbound.headers.contains_key("session_id"));
            assert!(!outbound.headers.contains_key("session-id"));
            let body: Value = serde_json::from_slice(&outbound.body).unwrap();
            assert_eq!(body["model"], "actual-deployment");
            assert_eq!(body["max_output_tokens"], 16);
            assert_eq!(body["temperature"], 0.5);
            assert_eq!(body["store"], false);
            assert_eq!(body["stream"], true);
            assert_eq!(body["reasoning"]["effort"], "high");
            assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
        }
    }

    #[test]
    fn codex_sse_wire_fields_and_cache_headers_are_exact() {
        let url = Url::parse("https://example.invalid/backend-api/codex").unwrap();
        let config = json!({"account_id":"explicit-account","service_tier":"priority"});
        let outbound = Codex::new(route(&url, &config))
            .unwrap()
            .process_request(request())
            .unwrap();
        assert_eq!(
            outbound.url.as_str(),
            "https://example.invalid/backend-api/codex/responses"
        );
        assert_eq!(outbound.headers[AUTHORIZATION], "Bearer configured-token");
        assert_eq!(outbound.headers["chatgpt-account-id"], "explicit-account");
        assert_eq!(outbound.headers["originator"], "margatroid");
        assert_eq!(outbound.headers["openai-beta"], "responses=experimental");
        assert_eq!(outbound.headers[ACCEPT], "text/event-stream");
        assert!(!outbound.headers.contains_key("session_id"));
        let body: Value = serde_json::from_slice(&outbound.body).unwrap();
        let key = body["prompt_cache_key"].as_str().unwrap();
        assert_eq!(key.len(), 64);
        assert_eq!(outbound.headers["session-id"], key);
        assert_eq!(outbound.headers["x-client-request-id"], key);
        assert_eq!(body["input"][0]["role"], "developer");
        assert!(body.get("instructions").is_none());
        assert_eq!(body["text"], json!({"verbosity":"low"}));
        assert_eq!(body["tool_choice"], "auto");
        assert_eq!(body["parallel_tool_calls"], true);
        assert_eq!(body["service_tier"], "priority");
        assert_eq!(body["max_output_tokens"], 16);
        assert_eq!(body["temperature"], 0.5);
        assert_eq!(body["store"], false);
    }

    #[test]
    fn configs_are_typed_and_unsupported_options_fail() {
        let url = Url::parse("https://example.invalid/v1").unwrap();
        for config in [
            json!({"account_id":"account","transport":"websocket"}),
            json!({"account_id":"account","service_tier":"bogus"}),
            json!({"account_id":"account","arbitrary_body_patch":{}}),
            json!({"account_id":""}),
            json!({}),
        ] {
            assert!(Codex::new(route(&url, &config)).is_err());
        }
        for config in [
            json!({"deployment":"d","api_version":"v1","auth_mode":"guess"}),
            json!({"deployment":"d","api_version":"v1","auth_mode":"api_key","endpoint_mode":"deployment"}),
            json!({"api_version":"v1","auth_mode":"api_key"}),
        ] {
            assert!(Azure::new(route(&url, &config)).is_err());
        }
        let config = json!({"account_id":"account","supports_max_output_tokens":false});
        let adapter = Codex::new(route(&url, &config)).unwrap();
        assert!(adapter.process_request(request()).is_err());
        let config = json!({"account_id":"account"});
        let adapter = Codex::new(route(&url, &config)).unwrap();
        let mut input = request();
        input.top_p = Some(0.8);
        assert!(adapter.process_request(input).is_err());
    }

    fn sse(event: &str, mut value: Value) -> Vec<u8> {
        value["type"] = json!(event);
        format!("event: {event}\ndata: {value}\n\n").into_bytes()
    }

    #[test]
    fn azure_terminal_reasoning_encryption_is_captured() {
        let url = Url::parse("https://example.invalid/openai/v1").unwrap();
        let config = json!({"deployment":"d","api_version":"v1","auth_mode":"api_key"});
        let mut decoder = Azure::new(route(&url, &config))
            .unwrap()
            .process_request(request())
            .unwrap()
            .decoder;
        let events = [
            ("response.created", json!({"response":{"id":"resp_1"}})),
            (
                "response.output_item.added",
                json!({"output_index":0,"item":{"type":"reasoning","id":"rs_1"}}),
            ),
            (
                "response.reasoning_summary_text.delta",
                json!({"output_index":0,"summary_index":0,"delta":"thought"}),
            ),
            (
                "response.output_item.done",
                json!({"output_index":0,"item":{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"thought"}]}}),
            ),
            (
                "response.completed",
                json!({"response":{"status":"completed","output":[{"type":"reasoning","id":"rs_1","encrypted_content":"encrypted"}]}}),
            ),
        ];
        let mut fragments = Vec::new();
        for (event, value) in events {
            fragments.extend(decoder.push(&sse(event, value)).unwrap());
        }
        fragments.extend(decoder.finish().unwrap());
        let extension = fragments
            .iter()
            .find_map(|fragment| match fragment {
                crate::types::ProviderFragment::Extension(extension) => Some(extension),
                _ => None,
            })
            .unwrap();
        assert_eq!(extension["provider"], "azure");
        assert_eq!(extension["model"], "route-model");
        assert_eq!(extension["items"][0]["encrypted_content"], "encrypted");
        let mut replay = domain();
        replay.messages.push(InferenceMessage::Assistant {
            reasoning: Some("thought".into()),
            content: None,
            tool_calls: vec![],
            extension: Some(extension.clone()),
        });
        let adapter = Azure::new(route(&url, &config)).unwrap();
        let outbound = adapter
            .process_request(ResponsesRequest::try_from(replay.clone()).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&outbound.body).unwrap();
        let native = body["input"].as_array().unwrap().last().unwrap();
        assert_eq!(native["id"], "rs_1");
        assert_eq!(native["encrypted_content"], "encrypted");
        assert_eq!(
            native["summary"],
            json!([{"type":"summary_text","text":"thought"}])
        );
        replay.config.model = "different-model".into();
        assert!(adapter
            .process_request(ResponsesRequest::try_from(replay).unwrap())
            .is_err());
        let mut foreign = domain();
        foreign.messages.push(InferenceMessage::Assistant {
            reasoning: Some("thought".into()),
            content: None,
            tool_calls: vec![],
            extension: Some(extension.clone()),
        });
        let codex = Codex::new(route(&url, &json!({"account_id":"account"}))).unwrap();
        assert!(codex
            .process_request(ResponsesRequest::try_from(foreign).unwrap())
            .is_err());
    }

    #[test]
    fn codex_done_is_terminal_and_native_phase_survives() {
        let url = Url::parse("https://example.invalid/codex").unwrap();
        let config = json!({"account_id":"account"});
        let mut decoder = Codex::new(route(&url, &config))
            .unwrap()
            .process_request(request())
            .unwrap()
            .decoder;
        let events = [
            ("response.created", json!({"response":{"id":"resp_1"}})),
            (
                "response.output_item.added",
                json!({"output_index":0,"item":{"type":"message","id":"msg_1","phase":"final_answer"}}),
            ),
            (
                "response.output_text.delta",
                json!({"output_index":0,"content_index":0,"delta":"answer"}),
            ),
            (
                "response.output_item.done",
                json!({"output_index":0,"item":{"type":"message","id":"msg_1","phase":"final_answer","status":"completed","content":[{"type":"output_text","text":"answer"}]}}),
            ),
            (
                "response.done",
                json!({"response":{"status":"completed","end_turn":true}}),
            ),
        ];
        let mut fragments = Vec::new();
        for (event, value) in events {
            for chunk in sse(event, value).chunks(7) {
                fragments.extend(decoder.push(chunk).unwrap());
            }
        }
        fragments.extend(decoder.finish().unwrap());
        assert!(fragments.iter().any(|fragment| matches!(
            fragment,
            crate::types::ProviderFragment::Finished(InferenceStopReason::Completed)
        )));
        let extension = fragments
            .iter()
            .find_map(|fragment| match fragment {
                crate::types::ProviderFragment::Extension(extension) => Some(extension),
                _ => None,
            })
            .unwrap();
        assert_eq!(extension["provider"], "openai-codex");
        assert_eq!(extension["end_turn"], true);
        assert_eq!(extension["items"][0]["phase"], "final_answer");
        let mut replay = domain();
        replay.messages.push(InferenceMessage::Assistant {
            reasoning: None,
            content: Some("answer".into()),
            tool_calls: vec![],
            extension: Some(extension.clone()),
        });
        let outbound = Codex::new(route(&url, &config))
            .unwrap()
            .process_request(ResponsesRequest::try_from(replay.clone()).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&outbound.body).unwrap();
        let native = body["input"].as_array().unwrap().last().unwrap();
        assert_eq!(native["id"], "msg_1");
        assert_eq!(native["phase"], "final_answer");
        assert_eq!(native["content"][0]["text"], "answer");
        assert!(body.get("end_turn").is_none());
        assert!(native.get("end_turn").is_none());
        let azure_config = json!({"deployment":"d","api_version":"v1","auth_mode":"api_key"});
        let outbound = Azure::new(route(&url, &azure_config))
            .unwrap()
            .process_request(ResponsesRequest::try_from(replay).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&outbound.body).unwrap();
        let foreign = body["input"].as_array().unwrap().last().unwrap();
        assert_ne!(foreign["id"], "msg_1");
        assert!(foreign.get("phase").is_none());
        assert_eq!(foreign["content"][0]["text"], "answer");
        assert!(body.get("end_turn").is_none());
    }

    #[test]
    fn codex_end_turn_boolean_is_opaque_and_type_checked() {
        let url = Url::parse("https://example.invalid/codex").unwrap();
        let config = json!({"account_id":"account"});
        let adapter = Codex::new(route(&url, &config)).unwrap();
        for end_turn in [false, true] {
            let mut decoder = adapter.process_request(request()).unwrap().decoder;
            decoder
                .push(&sse(
                    "response.created",
                    json!({"response":{"id":"resp_1"}}),
                ))
                .unwrap();
            let fragments = decoder
                .push(&sse(
                    "response.done",
                    json!({"response":{
                        "status":"completed", "end_turn":end_turn
                    }}),
                ))
                .unwrap();
            decoder.finish().unwrap();
            let extension = fragments
                .iter()
                .find_map(|fragment| match fragment {
                    crate::types::ProviderFragment::Extension(extension) => Some(extension),
                    _ => None,
                })
                .unwrap();
            assert_eq!(extension["end_turn"], end_turn);
        }
        for end_turn in [json!("false"), json!(0), json!({}), Value::Null] {
            let mut decoder = adapter.process_request(request()).unwrap().decoder;
            decoder
                .push(&sse(
                    "response.created",
                    json!({"response":{"id":"resp_1"}}),
                ))
                .unwrap();
            assert!(decoder
                .push(&sse(
                    "response.done",
                    json!({"response":{
                        "status":"completed", "end_turn":end_turn
                    }})
                ))
                .is_err());
        }
    }

    #[test]
    fn codex_errors_preserve_native_failure_details() {
        let url = Url::parse("https://example.invalid/codex").unwrap();
        let config = json!({"account_id":"account"});
        let adapter = Codex::new(route(&url, &config)).unwrap();
        for (kind, payload) in [
            (
                "error",
                json!({"code":"quota","message":"exhausted","request_id":"req_1"}),
            ),
            (
                "error",
                json!({"error":{"code":"quota","message":"exhausted","type":"usage_error","request_id":"req_1"}}),
            ),
            (
                "response.failed",
                json!({"response":{"error":{"code":"quota","message":"exhausted","type":"usage_error","request_id":"req_1"}}}),
            ),
        ] {
            for created in [false, true] {
                let mut decoder = adapter.process_request(request()).unwrap().decoder;
                if created {
                    decoder
                        .push(&sse(
                            "response.created",
                            json!({"response":{"id":"resp_1"}}),
                        ))
                        .unwrap();
                }
                let failure = match decoder.push(&sse(kind, payload.clone())) {
                    Ok(_) => panic!("provider error accepted"),
                    Err(failure) => failure,
                };
                let details = failure.details.unwrap();
                assert_eq!(details["provider_code"], "quota");
                assert_eq!(details["request_id"], "req_1");
            }
        }
    }

    #[test]
    fn codex_done_incomplete_retains_the_length_reason() {
        let url = Url::parse("https://example.invalid/codex").unwrap();
        let config = json!({"account_id":"account"});
        let adapter = Codex::new(route(&url, &config)).unwrap();
        let mut decoder = adapter.process_request(request()).unwrap().decoder;
        decoder
            .push(&sse(
                "response.created",
                json!({"response":{"id":"resp_1"}}),
            ))
            .unwrap();
        let fragments = decoder
            .push(&sse(
                "response.done",
                json!({"response":{
                    "status":"incomplete", "incomplete_details":{"reason":"max_output_tokens"}
                }}),
            ))
            .unwrap();
        assert!(fragments.iter().any(|fragment| matches!(
            fragment,
            crate::types::ProviderFragment::Finished(InferenceStopReason::Length)
        )));
        decoder.finish().unwrap();
    }

    #[test]
    fn codex_malformed_or_missing_terminal_fails() {
        let url = Url::parse("https://example.invalid/codex").unwrap();
        let config = json!({"account_id":"account"});
        let adapter = Codex::new(route(&url, &config)).unwrap();
        let mut decoder = adapter.process_request(request()).unwrap().decoder;
        assert!(decoder.push(b"data: {invalid}\n\n").is_err());
        let mut decoder = adapter.process_request(request()).unwrap().decoder;
        decoder
            .push(&sse(
                "response.created",
                json!({"response":{"id":"resp_1"}}),
            ))
            .unwrap();
        assert!(decoder.finish().is_err());
    }
}
