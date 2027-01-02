use super::*;
use inference_core::InferenceParameters;

fn domain() -> DomainRequest {
    DomainRequest {
        session_identity: "stable-test-session".into(),
        messages: vec![
            InferenceMessage::User {
                content: "prompt".into(),
                data: vec![],

                extension: None,
            },
            InferenceMessage::Assistant {
                reasoning: Some("local thought".into()),

                content: Some("answer".into()),
                tool_calls: vec![],

                extension: None,
            },
        ],
        tools: vec![],
        config: InferenceParameters {
            model: "model".into(),
            max_output_tokens: Some(128),
            temperature: None,
            top_p: None,
            stop: vec![],
        },
        session_extension: None,
    }
}

fn adapter(vendor: Vendor, format: ApiFormat) -> ApiAdapter {
    build_adapter(
        vendor,
        format,
        ProviderRouteInput {
            base_url: &Url::parse("http://localhost/v1").unwrap(),
            api_key: "key",
            provider_config: None,
            thinking: None,
            reasoning_effort: None,
        },
    )
    .unwrap()
}

#[test]
fn opaque_only_assistants_require_a_native_representation_at_the_target_boundary() {
    for (vendor, format) in [
        (Vendor::OpenAi, ApiFormat::ChatCompletions),
        (Vendor::OpenAi, ApiFormat::Responses),
        (Vendor::Anthropic, ApiFormat::Messages),
        (Vendor::DeepSeek, ApiFormat::ChatCompletions),
        (Vendor::DeepSeek, ApiFormat::Messages),
        (Vendor::DeepSeek, ApiFormat::Responses),
        (Vendor::OpenRouter, ApiFormat::ChatCompletions),
        (Vendor::OpenRouter, ApiFormat::Responses),
        (Vendor::OpenRouter, ApiFormat::Messages),
    ] {
        let mut input = domain();
        input.messages[1] = InferenceMessage::Assistant {
            reasoning: None,
            content: None,
            tool_calls: vec![],
            extension: Some(
                json!({"foreign_opaque":"payload"})
                    .as_object()
                    .unwrap()
                    .clone(),
            ),
        };
        assert!(normalize(&mut input.clone()).is_ok());
        let handler = adapter(vendor, format);
        let result = handler
            .encode(input)
            .and_then(|request| handler.process_request(request));
        assert!(
            matches!(
                result,
                Err(InferenceError {
                    kind: InferenceErrorKind::InvalidParameters,
                    ..
                })
            ),
            "{vendor:?}/{format:?}"
        );
    }
    for extension in [None, Some(serde_json::Map::new())] {
        let mut input = domain();
        input.messages[1] = InferenceMessage::Assistant {
            reasoning: None,
            content: None,
            tool_calls: vec![],
            extension,
        };
        assert!(normalize(&mut input).is_err());
    }
}

#[test]
fn supported_matrix_has_concrete_handlers_and_bound_decoders() {
    for (vendor, format) in [
        (Vendor::OpenAi, ApiFormat::ChatCompletions),
        (Vendor::OpenAi, ApiFormat::Responses),
        (Vendor::Anthropic, ApiFormat::Messages),
        (Vendor::DeepSeek, ApiFormat::ChatCompletions),
        (Vendor::DeepSeek, ApiFormat::Messages),
        (Vendor::DeepSeek, ApiFormat::Responses),
        (Vendor::OpenRouter, ApiFormat::ChatCompletions),
        (Vendor::OpenRouter, ApiFormat::Responses),
        (Vendor::OpenRouter, ApiFormat::Messages),
    ] {
        let adapter = adapter(vendor, format);
        match &adapter {
            ApiAdapter::OpenAiChat(handler) => {
                let _: &OpenAi<ChatCompletionsRequest> = handler;
            }
            ApiAdapter::OpenAiResponses(handler) => {
                let _: &OpenAi<ResponsesRequest> = handler;
            }
            ApiAdapter::AnthropicMessages(handler) => {
                let _: &Anthropic<MessagesRequest> = handler;
            }
            ApiAdapter::DeepSeekChat(handler) => {
                let _: &DeepSeek<ChatCompletionsRequest> = handler;
            }
            ApiAdapter::DeepSeekMessages(handler) => {
                let _: &DeepSeek<MessagesRequest> = handler;
            }
            ApiAdapter::DeepSeekResponses(handler) => {
                let _: &DeepSeek<ResponsesRequest> = handler;
            }
            ApiAdapter::OpenRouterChat(handler) => {
                let _: &OpenRouter<ChatCompletionsRequest> = handler;
            }
            ApiAdapter::OpenRouterResponses(handler) => {
                let _: &OpenRouter<ResponsesRequest> = handler;
            }
            ApiAdapter::OpenRouterMessages(handler) => {
                let _: &OpenRouter<MessagesRequest> = handler;
            }
            ApiAdapter::Google(handler) => {
                let _: &crate::google::Google<crate::google::GoogleGenerateContentRequest> =
                    handler;
            }
            ApiAdapter::Vertex(handler) => {
                let _: &crate::google::Vertex<crate::google::GoogleGenerateContentRequest> =
                    handler;
            }
            ApiAdapter::Bedrock(handler) => {
                let _: &crate::bedrock::Bedrock<crate::bedrock::ConverseRequest> = handler;
            }
            ApiAdapter::Pi(handler) => {
                let _: &crate::pi::Pi<crate::pi::PiMessagesRequest> = handler;
            }
            ApiAdapter::Mistral(handler) => {
                let _: &crate::mistral::Mistral<ChatCompletionsRequest> = handler;
            }
            ApiAdapter::Azure(handler) => {
                let _: &crate::responses_providers::Azure<ResponsesRequest> = handler;
            }
            ApiAdapter::Codex(handler) => {
                let _: &crate::responses_providers::Codex<ResponsesRequest> = handler;
            }
        }
        let encoded = adapter.encode(domain()).unwrap();
        let outbound = adapter.process_request(encoded).unwrap();
        assert_eq!(outbound.decoder.format(), format);
        assert_eq!(
            matches!(&outbound.decoder, ProviderDecoder::OpenAiResponses(_)),
            vendor == Vendor::OpenAi && format == ApiFormat::Responses
        );
    }
    for (vendor, format) in [
        (Vendor::OpenAi, ApiFormat::Messages),
        (Vendor::Anthropic, ApiFormat::ChatCompletions),
        (Vendor::Anthropic, ApiFormat::Responses),
    ] {
        assert!(build_adapter(
            vendor,
            format,
            ProviderRouteInput {
                base_url: &Url::parse("http://localhost/v1").unwrap(),
                api_key: "key",
                provider_config: None,
                thinking: None,
                reasoning_effort: None,
            }
        )
        .is_err());
    }
}

#[test]
fn chat_reasoning_is_decided_only_in_vendor_specialization() {
    let openai = adapter(Vendor::OpenAi, ApiFormat::ChatCompletions);
    let deepseek = adapter(Vendor::DeepSeek, ApiFormat::ChatCompletions);
    let openai_common = openai.encode(domain()).unwrap();
    let deepseek_common = deepseek.encode(domain()).unwrap();
    assert_eq!(
        serde_json::to_value(&openai_common).unwrap(),
        serde_json::to_value(&deepseek_common).unwrap()
    );
    let common = serde_json::to_value(&openai_common).unwrap();
    assert_eq!(common["messages"][1]["reasoning_content"], "local thought");
    let openai_http: Value =
        serde_json::from_slice(&openai.process_request(openai_common).unwrap().body).unwrap();
    let deepseek_http: Value =
        serde_json::from_slice(&deepseek.process_request(deepseek_common).unwrap().body).unwrap();
    assert!(openai_http["messages"][1]
        .get("reasoning_content")
        .is_none());
    assert_eq!(openai_http["messages"][1]["content"], "answer");
    assert_eq!(
        deepseek_http["messages"][1]["reasoning_content"],
        "local thought"
    );
    assert!(openai
        .process_request(ApiRequest::Responses(domain().try_into().unwrap()))
        .is_err());
}

#[test]
fn internal_response_has_no_format_specific_metadata() {
    let accumulator = ResponseAccumulator {
        content: "answer".into(),
        reasoning: "thought".into(),
        reason: Some(InferenceStopReason::Completed),
        ..Default::default()
    };
    let encoded = serde_json::to_value(accumulator.response().unwrap()).unwrap();
    assert_eq!(encoded["reasoning"], "thought");
    assert!(encoded.get("replay").is_none());
    assert!(encoded.get("api_format").is_none());
}

#[test]
fn all_common_formats_accept_reasoning_only_before_vendor_policy() {
    let mut input = domain();
    let InferenceMessage::Assistant { content, .. } = &mut input.messages[1] else {
        panic!()
    };
    *content = None;
    let original = input.messages.clone();
    for (vendor, format) in [
        (Vendor::OpenAi, ApiFormat::ChatCompletions),
        (Vendor::OpenAi, ApiFormat::Responses),
        (Vendor::Anthropic, ApiFormat::Messages),
        (Vendor::DeepSeek, ApiFormat::ChatCompletions),
        (Vendor::DeepSeek, ApiFormat::Messages),
        (Vendor::DeepSeek, ApiFormat::Responses),
        (Vendor::OpenRouter, ApiFormat::ChatCompletions),
        (Vendor::OpenRouter, ApiFormat::Responses),
        (Vendor::OpenRouter, ApiFormat::Messages),
    ] {
        let adapter = adapter(vendor, format);
        let request = adapter
            .encode(input.clone())
            .expect("common conversion must not apply vendor rejection");
        match &request {
            ApiRequest::Responses(request) => assert!(
                matches!(&request.input[1].message,ResponsesInput::ReasoningOnly{reasoning,content}if reasoning=="local thought" && content.is_none())
            ),
            ApiRequest::ChatCompletions(request) => assert_eq!(
                serde_json::to_value(request).unwrap()["messages"][1]["reasoning_content"],
                "local thought"
            ),
            ApiRequest::Messages(request) => assert!(
                matches!(&request.messages[1].message,MessagesMessage::Assistant(assistant)if assistant.reasoning.as_deref()==Some("local thought") && assistant.content.is_empty())
            ),
            ApiRequest::GenerateContent(_)
            | ApiRequest::Converse(_)
            | ApiRequest::PiMessages(_) => {
                panic!("the original nine combinations must retain their common request formats")
            }
        }
        assert_eq!(input.messages, original);
    }
}

#[test]
fn responses_reject_unsigned_reasoning_only_without_touching_domain() {
    for content in [None, Some(String::new())] {
        let mut input = domain();
        input.messages[1] = InferenceMessage::Assistant {
            reasoning: Some("interrupted private thought".into()),
            content,
            tool_calls: vec![],
            extension: None,
        };
        input.messages.push(InferenceMessage::User {
            content: "continue".into(),
            data: vec![],
            extension: None,
        });
        let original = input.clone();
        for vendor in [Vendor::OpenAi, Vendor::DeepSeek, Vendor::OpenRouter] {
            let provider = adapter(vendor, ApiFormat::Responses);
            let result = provider.process_request(provider.encode(input.clone()).unwrap());
            assert!(matches!(
                result,
                Err(InferenceError {
                    kind: InferenceErrorKind::InvalidParameters,
                    ..
                })
            ));
            assert_eq!(input, original);
        }
    }
}

#[test]
fn responses_keep_visible_text_and_tool_pairs_even_with_reasoning_or_empty_content() {
    let mut input = domain();
    input.messages.extend([
        InferenceMessage::Assistant {
            reasoning: Some("tool reasoning".into()),
            content: Some(String::new()),
            tool_calls: vec![inference_core::InferenceToolCall {
                id: "call-1".into(),
                name: "read_file".into(),
                arguments: json!({"path":"a.txt"}),
            }],

            extension: None,
        },
        InferenceMessage::Tool {
            call_id: "call-1".into(),
            content: "tool output".into(),
            data: vec![],
            failed: false,

            extension: None,
        },
        InferenceMessage::User {
            content: "continue".into(),
            data: vec![],

            extension: None,
        },
    ]);
    let original = input.messages.clone();
    for vendor in [Vendor::OpenAi, Vendor::DeepSeek] {
        let provider = adapter(vendor, ApiFormat::Responses);
        let http = provider
            .process_request(provider.encode(input.clone()).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        let items = body["input"].as_array().unwrap();
        assert_eq!(items.len(), 5);
        assert_eq!(
            items[1],
            json!({"type":"message","id":"msg_margatroid_1","status":"completed","role":"assistant","content":[{"type":"output_text","text":"answer","annotations":[]}]})
        );
        assert_eq!(
            items[2],
            json!({"type":"function_call","call_id":"call-1","name":"read_file","arguments":"{\"path\":\"a.txt\"}"})
        );
        assert_eq!(
            items[3],
            json!({"type":"function_call_output","call_id":"call-1","output":"tool output"})
        );
        assert!(!String::from_utf8(http.body)
            .unwrap()
            .contains("tool reasoning"));
        assert_eq!(input.messages, original);
    }
}

#[test]
fn empty_assistant_without_reasoning_is_still_invalid_domain_input() {
    let mut input = domain();
    input.messages[1] = InferenceMessage::Assistant {
        reasoning: None,
        content: Some(String::new()),
        tool_calls: vec![],

        extension: None,
    };
    assert!(ResponsesRequest::try_from(input).is_err());
}

#[test]
fn other_vendor_rejections_are_after_common_conversion_not_domain_admission() {
    let mut input = domain();
    let InferenceMessage::Assistant { content, .. } = &mut input.messages[1] else {
        panic!()
    };
    *content = None;
    for (vendor, format) in [
        (Vendor::OpenAi, ApiFormat::ChatCompletions),
        (Vendor::Anthropic, ApiFormat::Messages),
        (Vendor::DeepSeek, ApiFormat::Messages),
    ] {
        let provider = adapter(vendor, format);
        let common = provider.encode(input.clone()).unwrap();
        assert!(provider.process_request(common).is_err());
    }
}

#[test]
fn domain_media_serializes_once_under_data_without_provider_fields() {
    let image = inference_core::InferenceMedia {
        media_type: "image/png".into(),
        data: "bytes".into(),
    };
    for message in [
        InferenceMessage::User {
            content: "user".into(),
            data: vec![image.clone()],

            extension: None,
        },
        InferenceMessage::Tool {
            call_id: "call".into(),
            content: "result".into(),
            data: vec![image],
            failed: false,

            extension: None,
        },
    ] {
        let json = serde_json::to_value(&message).unwrap();
        assert_eq!(json["data"].as_array().unwrap().len(), 1);
        assert!(json.get("images").is_none());
        assert_eq!(
            serde_json::from_value::<InferenceMessage>(json).unwrap(),
            message
        );
    }
}

#[test]
fn request_body_has_no_hidden_local_text_limit() {
    let route = ModelRoute {
        model: "model".into(),
        provider: "openai".into(),
        api_type: "responses".into(),
        base_url: "http://127.0.0.1:1/v1".into(),
        api_key: "key".into(),
        provider_config: None,
        context_window_tokens: 1000,
        thinking: None,
        reasoning_effort: None,
    };
    let mut input = domain();
    input.messages[0] = InferenceMessage::User {
        content: "x".repeat(17 * 1024 * 1024),
        data: vec![],

        extension: None,
    };
    assert!(build_request(input.clone(), &route).unwrap().body.len() > 17 * 1024 * 1024);
}

#[test]
fn stop_reasons_are_explicit_and_bound_to_their_api_format() {
    for (format, raw, expected) in [
        (
            ApiFormat::ChatCompletions,
            "stop",
            InferenceStopReason::Completed,
        ),
        (
            ApiFormat::ChatCompletions,
            "tool_calls",
            InferenceStopReason::ToolCalls,
        ),
        (
            ApiFormat::ChatCompletions,
            "length",
            InferenceStopReason::Length,
        ),
        (
            ApiFormat::ChatCompletions,
            "content_filter",
            InferenceStopReason::ContentFilter,
        ),
        (
            ApiFormat::Messages,
            "end_turn",
            InferenceStopReason::Completed,
        ),
        (
            ApiFormat::Messages,
            "stop_sequence",
            InferenceStopReason::Completed,
        ),
        (
            ApiFormat::Messages,
            "tool_use",
            InferenceStopReason::ToolCalls,
        ),
        (
            ApiFormat::Messages,
            "max_tokens",
            InferenceStopReason::Length,
        ),
        (
            ApiFormat::Messages,
            "model_context_window_exceeded",
            InferenceStopReason::Length,
        ),
        (
            ApiFormat::Messages,
            "refusal",
            InferenceStopReason::ContentFilter,
        ),
        (
            ApiFormat::Responses,
            "max_output_tokens",
            InferenceStopReason::Length,
        ),
        (
            ApiFormat::Responses,
            "model_context_window_exceeded",
            InferenceStopReason::Length,
        ),
        (
            ApiFormat::Responses,
            "content_filter",
            InferenceStopReason::ContentFilter,
        ),
    ] {
        assert_eq!(stop_reason(format, raw).unwrap(), expected);
    }
    for format in [
        ApiFormat::ChatCompletions,
        ApiFormat::Messages,
        ApiFormat::Responses,
    ] {
        for raw in [
            "custom-finish",
            "compact",
            "retry",
            "cancelled",
            "error",
            "",
        ] {
            assert_eq!(
                stop_reason(format, raw).unwrap_err().kind,
                InferenceErrorKind::ResponseInvalid
            );
        }
    }
    for (format, raw) in [
        (ApiFormat::ChatCompletions, "end_turn"),
        (ApiFormat::Messages, "stop"),
        (ApiFormat::Responses, "tool_use"),
    ] {
        assert_eq!(
            stop_reason(format, raw).unwrap_err().kind,
            InferenceErrorKind::ResponseInvalid
        );
    }
    for raw in [
        json!("compact"),
        json!("cancelled"),
        json!({"other":"custom"}),
    ] {
        assert!(serde_json::from_value::<InferenceStopReason>(raw).is_err());
    }
}

#[test]
fn opaque_extensions_reach_each_concrete_api_without_native_field_injection() {
    let opaque = json!({"type":"vendor-owned", "nested":{"signature":"opaque-signature"}, "tag":[1,null,true]}).as_object().unwrap().clone();
    for (vendor, format) in [
        (Vendor::OpenAi, ApiFormat::ChatCompletions),
        (Vendor::OpenAi, ApiFormat::Responses),
        (Vendor::Anthropic, ApiFormat::Messages),
        (Vendor::DeepSeek, ApiFormat::ChatCompletions),
        (Vendor::DeepSeek, ApiFormat::Messages),
        (Vendor::DeepSeek, ApiFormat::Responses),
        (Vendor::OpenRouter, ApiFormat::ChatCompletions),
        (Vendor::OpenRouter, ApiFormat::Responses),
        (Vendor::OpenRouter, ApiFormat::Messages),
    ] {
        let handler = adapter(vendor, format);
        let mut plain = domain();
        plain.messages = vec![
            InferenceMessage::System {
                content: "system".into(),
                extension: None,
            },
            InferenceMessage::User {
                content: "first".into(),
                data: vec![],
                extension: None,
            },
            InferenceMessage::User {
                content: "second".into(),
                data: vec![],
                extension: None,
            },
            InferenceMessage::Assistant {
                reasoning: None,
                content: Some("answer".into()),
                tool_calls: vec![],
                extension: None,
            },
            InferenceMessage::Assistant {
                reasoning: None,
                content: Some("continued".into()),
                tool_calls: vec![],
                extension: None,
            },
        ];
        let expected = handler
            .process_request(handler.encode(plain.clone()).unwrap())
            .unwrap()
            .body;
        let mut extended = plain;
        extended.session_extension = Some("opaque-session-state".into());
        for message in &mut extended.messages {
            match message {
                InferenceMessage::System { extension, .. }
                | InferenceMessage::User { extension, .. }
                | InferenceMessage::Assistant { extension, .. }
                | InferenceMessage::Tool { extension, .. } => *extension = Some(opaque.clone()),
            }
        }
        let encoded = handler.encode(extended).unwrap();
        match &encoded {
            ApiRequest::ChatCompletions(request) => {
                assert_eq!(
                    request.session_extension.as_deref(),
                    Some("opaque-session-state")
                );
                assert!(request
                    .messages
                    .iter()
                    .all(|item| item.extension.as_deref() == Some(&opaque)));
            }
            ApiRequest::Messages(request) => {
                assert_eq!(
                    request.session_extension.as_deref(),
                    Some("opaque-session-state")
                );
                assert!(request
                    .system
                    .iter()
                    .all(|item| item.extension.as_deref() == Some(&opaque)));
                assert_eq!(request.messages.len(), 4);
                assert!(request
                    .messages
                    .iter()
                    .all(|item| item.extension.as_deref() == Some(&opaque)));
            }
            ApiRequest::Responses(request) => {
                assert_eq!(
                    request.session_extension.as_deref(),
                    Some("opaque-session-state")
                );
                assert!(request
                    .input
                    .iter()
                    .all(|item| item.extension.as_deref() == Some(&opaque)));
            }
            ApiRequest::GenerateContent(_)
            | ApiRequest::Converse(_)
            | ApiRequest::PiMessages(_) => {
                panic!("the original nine combinations must retain their common request formats")
            }
        }
        let native = handler.process_request(encoded).unwrap().body;
        let actual: Value = serde_json::from_slice(&native).unwrap();
        assert_eq!(
            actual,
            serde_json::from_slice::<Value>(&expected).unwrap(),
            "{vendor:?}/{format:?}"
        );
        let native = String::from_utf8(native).unwrap();
        assert!(!native.contains("opaque-signature"));
        assert!(!native.contains("opaque-session-state"));
        assert!(!native.contains("extension"));
    }
}

#[test]
fn responses_split_items_and_media_projection_keep_source_extensions() {
    let extension = json!({"opaque":{"id":"original"}})
        .as_object()
        .unwrap()
        .clone();
    let mut input = domain();
    input.messages = vec![
        InferenceMessage::Assistant {
            reasoning: None,
            content: Some("answer".into()),
            tool_calls: vec![InferenceToolCall {
                id: "call".into(),
                name: "read".into(),
                arguments: json!({}),
            }],
            extension: Some(extension.clone()),
        },
        InferenceMessage::Tool {
            call_id: "call".into(),
            content: "result".into(),
            data: vec![],
            failed: false,
            extension: Some(extension.clone()),
        },
    ];
    let request = ResponsesRequest::try_from(input).unwrap();
    assert_eq!(request.input.len(), 3);
    assert!(std::sync::Arc::ptr_eq(
        request.input[0].extension.as_ref().unwrap(),
        request.input[1].extension.as_ref().unwrap(),
    ));
    assert!(request
        .input
        .iter()
        .all(|item| item.extension.as_deref() == Some(&extension)));
}

#[test]
fn domain_message_extensions_are_optional_objects_and_roundtrip_without_interpretation() {
    for value in [
        json!({"type":"system","content":"system"}),
        json!({"type":"user","content":"user"}),
        json!({"type":"assistant","content":"assistant"}),
        json!({"type":"tool","call_id":"call","content":"result"}),
    ] {
        assert!(serde_json::from_value::<InferenceMessage>(value.clone()).is_ok());
        let mut extended = value.clone();
        extended["extension"] = json!({"type":"native","data":[null,{"signature":"opaque"}]});
        let parsed: InferenceMessage = serde_json::from_value(extended.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["extension"],
            extended["extension"]
        );
        extended["extension"] = json!({});
        assert!(serde_json::from_value::<InferenceMessage>(extended.clone()).is_ok());
        for invalid in [Value::Null, json!(false), json!("raw"), json!([])] {
            extended["extension"] = invalid;
            assert!(serde_json::from_value::<InferenceMessage>(extended.clone()).is_err());
        }
    }
}

#[test]
fn explicit_anthropic_thinking_modes_respect_the_callers_output_limit() {
    let url = Url::parse("http://localhost/v1").unwrap();
    for (mode, effort, expected) in [
        (
            "enabled",
            None,
            json!({"type":"enabled","budget_tokens":1024,"display":"summarized"}),
        ),
        ("disabled", None, json!({"type":"disabled"})),
        (
            "adaptive",
            Some("high"),
            json!({"type":"adaptive","display":"summarized"}),
        ),
    ] {
        let adapter = build_adapter(
            Vendor::Anthropic,
            ApiFormat::Messages,
            ProviderRouteInput {
                base_url: &url,
                api_key: "key",
                provider_config: None,
                thinking: Some(mode),
                reasoning_effort: effort,
            },
        )
        .unwrap();
        let mut input = domain();
        input.config.max_output_tokens = Some(2048);
        let outbound = adapter
            .process_request(adapter.encode(input.clone()).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&outbound.body).unwrap();
        assert_eq!(body["thinking"], expected);
        assert_eq!(body["max_tokens"], 2048);
        assert_eq!(
            body.get("output_config"),
            effort.map(|effort| json!({"effort":effort})).as_ref()
        );
        if mode == "enabled" {
            input.config.max_output_tokens = Some(1024);
            assert!(matches!(
                adapter.process_request(adapter.encode(input).unwrap()),
                Err(InferenceError {
                    kind: InferenceErrorKind::InvalidParameters,
                    ..
                })
            ));
        }
    }
    for effort in ["low", "medium", "high", "max"] {
        assert!(build_adapter(
            Vendor::Anthropic,
            ApiFormat::Messages,
            ProviderRouteInput {
                base_url: &url,
                api_key: "key",
                provider_config: None,
                thinking: Some("adaptive"),
                reasoning_effort: Some(effort)
            }
        )
        .is_ok());
    }
    assert!(build_adapter(
        Vendor::Anthropic,
        ApiFormat::Messages,
        ProviderRouteInput {
            base_url: &url,
            api_key: "key",
            provider_config: None,
            thinking: Some("enabled"),
            reasoning_effort: Some("high")
        }
    )
    .is_err());
}

#[test]
fn openrouter_effort_does_not_require_an_implicit_thinking_mode() {
    let url = Url::parse("http://localhost/v1").unwrap();
    for effort in ["none", "minimal", "low", "medium", "high", "xhigh"] {
        let adapter = build_adapter(
            Vendor::OpenRouter,
            ApiFormat::ChatCompletions,
            ProviderRouteInput {
                base_url: &url,
                api_key: "key",
                provider_config: None,
                thinking: None,
                reasoning_effort: Some(effort),
            },
        )
        .unwrap();
        let outbound = adapter
            .process_request(adapter.encode(domain()).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&outbound.body).unwrap();
        assert_eq!(body["reasoning"], json!({"effort":effort}));
    }
    assert!(build_adapter(
        Vendor::OpenRouter,
        ApiFormat::ChatCompletions,
        ProviderRouteInput {
            base_url: &url,
            api_key: "key",
            provider_config: None,
            thinking: Some("disabled"),
            reasoning_effort: Some("high")
        }
    )
    .is_err());
}

#[test]
fn native_chat_reasoning_text_is_single_copy_and_replays_its_original_field() {
    let handler = adapter(Vendor::OpenRouter, ApiFormat::ChatCompletions);
    let mut original = domain();
    original.messages.truncate(1);
    let mut outbound = handler
        .process_request(handler.encode(original.clone()).unwrap())
        .unwrap();
    let event = json!({"choices":[{"index":0,"delta":{"role":"assistant","reasoning_text":"thought","content":"answer"},"finish_reason":null}]});
    let terminal = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    let mut accumulator = ResponseAccumulator::default();
    for fragment in outbound
        .decoder
        .push(format!("data: {event}\n\ndata: {terminal}\n\ndata: [DONE]\n\n").as_bytes())
        .unwrap()
    {
        accumulator.accept(fragment).unwrap();
    }
    for fragment in outbound.decoder.finish().unwrap() {
        accumulator.accept(fragment).unwrap();
    }
    let response = accumulator.response().unwrap();
    assert_eq!(response.reasoning.as_deref(), Some("thought"));
    assert!(!serde_json::to_string(&response.extension)
        .unwrap()
        .contains("thought"));
    original.messages.push(InferenceMessage::Assistant {
        reasoning: response.reasoning,
        content: response.content,
        tool_calls: response.tool_calls,
        extension: response.extension,
    });
    let outbound = handler
        .process_request(handler.encode(original).unwrap())
        .unwrap();
    let body: Value = serde_json::from_slice(&outbound.body).unwrap();
    assert_eq!(body["messages"][1]["reasoning_text"], "thought");
    assert!(body["messages"][1].get("reasoning_content").is_none());
}

#[test]
fn chat_reasoning_uses_the_first_nonempty_field_for_capture_and_replay() {
    for (delta, field) in [
        (
            json!({"reasoning_content":null,"reasoning":"keep","content":"answer"}),
            "reasoning",
        ),
        (
            json!({"reasoning_content":"","reasoning":"keep","content":"answer"}),
            "reasoning",
        ),
        (
            json!({"reasoning_content":null,"reasoning":"","reasoning_text":"keep","content":"answer"}),
            "reasoning_text",
        ),
        (
            json!({"reasoning_content":"keep","reasoning":"ignored","content":"answer"}),
            "reasoning_content",
        ),
    ] {
        let handler = adapter(Vendor::OpenRouter, ApiFormat::ChatCompletions);
        let mut original = domain();
        original.messages.truncate(1);
        let mut outbound = handler
            .process_request(handler.encode(original.clone()).unwrap())
            .unwrap();
        let event = json!({"choices":[{"index":0,"delta":delta,"finish_reason":null}]});
        let terminal = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        let mut accumulator = ResponseAccumulator::default();
        for fragment in outbound
            .decoder
            .push(format!("data: {event}\n\ndata: {terminal}\n\ndata: [DONE]\n\n").as_bytes())
            .unwrap()
        {
            accumulator.accept(fragment).unwrap();
        }
        for fragment in outbound.decoder.finish().unwrap() {
            accumulator.accept(fragment).unwrap();
        }
        let response = accumulator.response().unwrap();
        assert_eq!(response.reasoning.as_deref(), Some("keep"));
        original.messages.push(InferenceMessage::Assistant {
            reasoning: response.reasoning,
            content: response.content,
            tool_calls: response.tool_calls,
            extension: response.extension,
        });
        let outbound = handler
            .process_request(handler.encode(original).unwrap())
            .unwrap();
        let body: Value = serde_json::from_slice(&outbound.body).unwrap();
        assert_eq!(body["messages"][1][field], "keep");
        assert!(!body["messages"][1].to_string().contains("ignored"));
    }
}

#[test]
fn inline_media_is_specialized_for_users_and_tool_results_without_changing_history() {
    let media = [
        ("audio/wav", "UklGRgQAAABXQVZF"),
        ("video/mp4", "AAAAEGZ0eXBpc29t"),
        ("application/pdf", "JVBERi0xLjcK"),
    ]
    .map(|(mime, data)| InferenceMedia {
        media_type: mime.into(),
        data: data.into(),
    })
    .to_vec();
    let mut request = domain();
    request.messages = vec![
        InferenceMessage::User {
            content: "inspect".into(),
            data: media.clone(),
            extension: None,
        },
        InferenceMessage::Assistant {
            reasoning: None,
            content: None,
            extension: None,
            tool_calls: vec![InferenceToolCall {
                id: "call-1".into(),
                name: "read_file".into(),
                arguments: json!({}),
            }],
        },
        InferenceMessage::Tool {
            call_id: "call-1".into(),
            content: "loaded".into(),
            data: media.clone(),
            failed: false,
            extension: None,
        },
    ];
    let send = |vendor, format| {
        let adapter = adapter(vendor, format);
        let wire = adapter
            .process_request(adapter.encode(request.clone()).unwrap())
            .unwrap();
        serde_json::from_slice::<Value>(&wire.body).unwrap()
    };
    let chat = send(Vendor::OpenRouter, ApiFormat::ChatCompletions);
    let parts = &chat["messages"][0]["content"];
    assert_eq!(
        parts[1],
        json!({"type":"input_audio","input_audio":{"format":"wav","data":media[0].data}})
    );
    assert_eq!(
        parts[2]["video_url"]["url"],
        format!("data:video/mp4;base64,{}", media[1].data)
    );
    assert_eq!(
        parts[3]["file"]["file_data"],
        format!("data:application/pdf;base64,{}", media[2].data)
    );
    for i in 0..3 {
        assert_eq!(
            chat["messages"][3]["content"][i * 2]["text"],
            "tool_call_id: call-1"
        );
        assert_eq!(chat["messages"][3]["content"][i * 2 + 1], parts[i + 1]);
    }
    let openai = send(Vendor::OpenAi, ApiFormat::ChatCompletions);
    assert_eq!(openai["messages"][0]["content"][2]["type"], "text");
    assert!(!openai.to_string().contains(&media[1].data));
    let responses = send(Vendor::OpenAi, ApiFormat::Responses);
    for input in [
        &responses["input"][0]["content"],
        &responses["input"][2]["output"],
    ] {
        assert_eq!(
            input[1]["audio_url"],
            format!("data:audio/wav;base64,{}", media[0].data)
        );
        assert_eq!(input[2]["type"], "input_text");
        assert_eq!(input[3]["type"], "input_file");
    }
    let anthropic = send(Vendor::Anthropic, ApiFormat::Messages);
    for parts in [
        &anthropic["messages"][0]["content"],
        &anthropic["messages"][2]["content"][0]["content"],
    ] {
        assert_eq!(parts[1]["type"], "text");
        assert_eq!(parts[2]["type"], "text");
        assert_eq!(parts[3]["type"], "document");
        assert_eq!(parts[3]["source"]["data"], media[2].data);
    }
    for format in [
        ApiFormat::ChatCompletions,
        ApiFormat::Messages,
        ApiFormat::Responses,
    ] {
        let body = send(Vendor::DeepSeek, format).to_string();
        assert!(body.contains("Attachment not sent"));
        for item in &media {
            assert!(!body.contains(&item.data));
        }
    }
    assert_eq!(chat, send(Vendor::OpenRouter, ApiFormat::ChatCompletions));
}
