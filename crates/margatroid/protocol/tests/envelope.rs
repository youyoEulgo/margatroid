use margatroid_protocol::{
    ClientMessage, ServerMessage, encode_server_message, parse_client_message,
};
use serde_json::json;

#[test]
fn large_block_request_and_message_result_have_no_envelope_byte_limit() {
    const FORMER_LIMIT: usize = 32 * 1024 * 1024;
    let content = "x".repeat(FORMER_LIMIT + 1);
    let text = json!({
        "type":"agent.block.set", "id":"large-request",
        "message":{
            "address":"/demo/coder", "block":"conversation",
            "messages":[{"type":"user","content":content}]
        }
    })
    .to_string();
    assert!(text.len() > FORMER_LIMIT);
    let parsed =
        parse_client_message(&text).expect("valid requests are not limited by envelope bytes");
    let ClientMessage::AgentBlockSet { message, .. } = parsed else {
        panic!("expected block request")
    };
    assert_eq!(
        json!(message.messages)[0]["content"]
            .as_str()
            .unwrap()
            .len(),
        FORMER_LIMIT + 1
    );
    drop(text);
    drop(message);

    let server: ServerMessage = serde_json::from_value(json!({
        "type":"agent.evaluate.result", "id":"large-result", "success":true,
        "data":[{"type":"user","content":content}]
    }))
    .unwrap();
    let text =
        encode_server_message(&server).expect("complete Block results have no envelope byte limit");
    assert!(text.len() > FORMER_LIMIT);
    let decoded: ServerMessage = serde_json::from_str(&text).expect("large results roundtrip");
    assert_eq!(
        serde_json::to_value(decoded).unwrap()["data"][0]["content"]
            .as_str()
            .unwrap()
            .len(),
        FORMER_LIMIT + 1
    );
}

#[test]
fn inference_error_preserves_machine_code_and_size_details() {
    let value = json!({"type":"agent.tool.call.result","id":"budget","success":false,"error":{"message":"request body too large","code":"RequestBodyTooLarge","details":{"http_status":413,"request_id":"upstream-id"}}});
    let message: ServerMessage = serde_json::from_value(value.clone()).unwrap();
    let encoded = encode_server_message(&message).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
        value
    );
}

#[test]
fn client_argument_structure_limits_remain_enforced() {
    let text = json!({
        "type":"agent.config.set","id":"too-many-nodes",
        "message":{"address":"/demo/coder","path":"context","value":vec![0;100_001]}
    })
    .to_string();
    let error = parse_client_message(&text).unwrap_err();
    assert_eq!(
        error.to_string(),
        "InvalidRequest: argument structure exceeds limits"
    );
}
