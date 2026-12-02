use margatroid_protocol::{ServerMessage, encode_server_message};
use serde_json::{Value, json};

fn tag() -> Value {
    json!({"token":"summary-1","compact":{}})
}
fn chunk() -> Value {
    json!({"type":"agent.message.chunk.sync","address":"/demo/assistant","turn":null,"tag":tag(),"generation":"summary-1","sequence":1,"content":"summary text","reasoning":""})
}
fn full() -> Value {
    json!({"type":"agent.message.full.sync","address":"/demo/assistant","turn":null,"tag":tag(),"generation":"summary-1","history_sequence":null,"message":{"type":"assistant","tag":tag(),"content":"summary text","tool_calls":[]},"error":null})
}
fn roundtrip(value: &Value) {
    let message: ServerMessage = serde_json::from_value(value.clone()).unwrap();
    let encoded = encode_server_message(&message).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&encoded).unwrap(), *value);
}

#[test]
fn tagged_chunks_and_success_or_error_full_messages_roundtrip() {
    roundtrip(&chunk());
    roundtrip(&full());
    let mut error = full();
    error["message"] = json!({"type":"error","tag":tag(),"code":"RequestBodyTooLarge","message":"HTTP 413","request_id":"summary-1","details":{"http_status":413}});
    error["error"] = json!({"code":"RequestBodyTooLarge","message":"HTTP 413"});
    roundtrip(&error);
    assert_eq!(error["message"]["tag"], error["tag"]);
}

#[test]
fn generation_tag_is_required_nullable_and_accepts_custom_objects() {
    for value in [chunk(), full()] {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove("tag");
        assert!(serde_json::from_value::<ServerMessage>(missing).is_err());
        for tag in [
            Value::Null,
            json!({}),
            json!({"token":"label","retry":{"attempt":1,"total":5},"nested":[null,true,{"type":"compact","images":"opaque"}]}),
        ] {
            let mut candidate = value.clone();
            candidate["tag"] = tag.clone();
            if let Some(message) = candidate.get_mut("message").and_then(Value::as_object_mut) {
                if tag.is_null() {
                    message.remove("tag");
                } else {
                    message.insert("tag".into(), tag);
                }
            }
            roundtrip(&candidate);
        }
        for tag in [
            json!(""),
            json!("compact"),
            json!(false),
            json!(42),
            json!([]),
        ] {
            let mut candidate = value.clone();
            candidate["tag"] = tag;
            assert!(serde_json::from_value::<ServerMessage>(candidate).is_err());
        }
    }
}

#[test]
fn nongenerated_full_keeps_null_execution_tag_and_persisted_message_tag() {
    let mut value = full();
    value["generation"] = Value::Null;
    value["tag"] = Value::Null;
    value["history_sequence"] = json!(7);
    value["message"] =
        json!({"type":"tag","sequence":7,"tag":{"token":"group","retry":{"attempt":1,"total":5}}});
    roundtrip(&value);
    value["tag"] = tag();
    assert!(serde_json::from_value::<ServerMessage>(value).is_err());
}

#[test]
fn assistant_stop_reasons_are_standard_and_driver_tags_stay_opaque() {
    for reason in ["completed", "tool_calls", "length", "content_filter"] {
        let mut value = full();
        value["message"]["stop_reason"] = json!(reason);
        roundtrip(&value);
    }
    for reason in [
        json!("cancelled"),
        json!("compact"),
        json!("custom"),
        json!("error"),
        json!(null),
        json!(42),
    ] {
        let mut value = full();
        value["message"]["stop_reason"] = reason.clone();
        assert!(serde_json::from_value::<ServerMessage>(value).is_err());
        assert!(
            serde_json::from_value::<margatroid_protocol::AgentMessageDto>(
                json!({"type":"assistant","content":"answer","stop_reason":reason})
            )
            .is_err()
        );
    }
    let mut message: ServerMessage = serde_json::from_value(full()).unwrap();
    if let ServerMessage::AgentMessageFullSync {
        message: margatroid_protocol::AgentMessageDto::Assistant { stop_reason, .. },
        ..
    } = &mut message
    {
        *stop_reason = Some("custom".into());
    } else {
        panic!("assistant full expected");
    }
    assert!(encode_server_message(&message).is_err());
    let opaque =
        json!({"token":"test","stop_reason":"driver-custom","nested":{"stop_reason":"cancelled"}});
    let mut value = full();
    value["tag"] = opaque.clone();
    value["message"]["tag"] = opaque;
    roundtrip(&value);
}
