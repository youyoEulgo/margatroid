use margatroid_protocol::{ServerMessage, encode_server_message};
use serde_json::{Value, json};

fn tag() -> Value {
    json!({"token":"summary-1","compact":{}})
}
fn chunk() -> Value {
    json!({"type":"agent.message.chunk.sync","sequence":1,"address":"/demo/assistant","turn":null,"tag":tag(),"generation":"summary-1","content":"summary text","reasoning":""})
}
fn full() -> Value {
    json!({"type":"agent.message.full.sync","address":"/demo/assistant","turn":null,"tag":tag(),"generation":"summary-1","message":{"type":"assistant","tag":tag(),"content":"summary text","tool_calls":[]}})
}
fn roundtrip(value: &Value) {
    let message: ServerMessage = serde_json::from_value(value.clone()).unwrap();
    let encoded = encode_server_message(&message).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&encoded).unwrap(), *value);
}

#[test]
fn tagged_generation_roundtrips_but_error_full_is_rejected() {
    roundtrip(&chunk());
    roundtrip(&full());
    let mut error = full();
    error["message"] = json!({"type":"error","tag":tag(),"code":"RequestBodyTooLarge","message":"HTTP 413","request_id":"summary-1","details":{"http_status":413}});
    error["error"] = json!({"code":"RequestBodyTooLarge","message":"HTTP 413"});
    assert!(serde_json::from_value::<ServerMessage>(error).is_err());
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
fn full_rejects_persistent_and_failure_fields() {
    for message in [
        json!({"type":"user","content":"input","tag":tag()}),
        json!({"type":"error","message":"failed","tag":tag()}),
    ] {
        let mut value = full();
        value["message"] = message;
        assert!(serde_json::from_value::<ServerMessage>(value).is_err());
    }
    for key in ["history_sequence", "error", "generation"] {
        let mut value = full();
        value[key] = Value::Null;
        assert!(serde_json::from_value::<ServerMessage>(value).is_err());
    }
    let mut value = full();
    value["message"]["sequence"] = json!(7);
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

#[test]
fn extensions_are_optional_objects_on_all_four_message_types() {
    let extension =
        json!({"type":"compact","tag":null,"data":[{"media_type":42}],"replay":{"opaque":true}});
    let messages = [
        json!({"type":"system","content":"instructions"}),
        json!({"type":"user","content":"question","data":[]}),
        json!({"type":"assistant","content":"answer","tool_calls":[]}),
        json!({"type":"tool_call","tool_call_id":"call","tool_name":"read","content":"result","data":[],"failed":false}),
    ];
    for mut message in messages {
        message["extension"] = extension.clone();
        let decoded: margatroid_protocol::AgentMessageDto =
            serde_json::from_value(message.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), message);
        let mut value =
            json!({"type":"agent.evaluate.result","id":"eval","success":true,"data":[message]});
        roundtrip(&value);
        for sequence in [json!(1), Value::Null] {
            let mut numbered = message.clone();
            numbered["sequence"] = sequence;
            assert!(
                serde_json::from_value::<margatroid_protocol::AgentMessageDto>(numbered.clone())
                    .is_err()
            );
            for kind in [
                "agent.evaluate.result",
                "agent.tool.call.result",
                "agent.block.read.result",
            ] {
                let data = if kind == "agent.block.read.result" {
                    json!({"revision":"a".repeat(64),"messages":[numbered]})
                } else {
                    json!([numbered])
                };
                let result = json!({"type":kind,"id":"test","success":true,"data":data});
                assert!(serde_json::from_value::<ServerMessage>(result).is_err());
            }
        }
        for invalid in [Value::Null, json!("value"), json!([]), json!(false)] {
            let mut invalid_message = message.clone();
            invalid_message["extension"] = invalid;
            assert!(
                serde_json::from_value::<margatroid_protocol::AgentMessageDto>(
                    invalid_message.clone()
                )
                .is_err()
            );
            value["data"][0] = invalid_message;
            assert!(serde_json::from_value::<ServerMessage>(value.clone()).is_err());
        }
    }
}
