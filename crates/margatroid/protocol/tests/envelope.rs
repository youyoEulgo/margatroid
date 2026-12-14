use margatroid_protocol::{
    ClientMessage, ServerMessage, encode_server_message, parse_client_message,
};
use serde_json::json;

#[test]
fn large_mcl_request_and_message_result_have_no_envelope_byte_limit() {
    const FORMER_LIMIT: usize = 32 * 1024 * 1024;
    let content = "x".repeat(FORMER_LIMIT + 1);
    let text = json!({
        "type":"mcl.execute", "id":"large-request",
        "message":{
            "address":"/demo/coder", "command":"INJECT ? TO session.conversation[-1]",
            "arguments":[[{"type":"user","content":content}]]
        }
    })
    .to_string();
    assert!(text.len() > FORMER_LIMIT);
    let parsed =
        parse_client_message(&text).expect("valid requests are not limited by envelope bytes");
    let ClientMessage::MclExecute { message, .. } = parsed else {
        panic!("expected MCL request")
    };
    assert_eq!(
        message.arguments[0][0]["content"].as_str().unwrap().len(),
        FORMER_LIMIT + 1
    );
    drop(text);
    drop(message);

    let server: ServerMessage = serde_json::from_value(json!({
        "type":"mcl.execute.result", "id":"large-result", "success":true,
        "data":{"kind":"messages","value":[{"type":"user","content":content}]}
    }))
    .unwrap();
    let text =
        encode_server_message(&server).expect("complete Block results have no envelope byte limit");
    assert!(text.len() > FORMER_LIMIT);
    let decoded: ServerMessage = serde_json::from_str(&text).expect("large results roundtrip");
    assert_eq!(
        serde_json::to_value(decoded).unwrap()["data"]["value"][0]["content"]
            .as_str()
            .unwrap()
            .len(),
        FORMER_LIMIT + 1
    );
}

#[test]
fn inference_error_preserves_machine_code_and_size_details() {
    let value = json!({"type":"mcl.execute.result","id":"budget","success":true,"data":{"kind":"inference","value":{"message":{"type":"error","message":"request body too large","request_id":"original","code":"RequestBodyTooLarge","details":{"http_status":413,"request_id":"upstream-id"}},"stop_reason":"error"}}});
    let message: ServerMessage = serde_json::from_value(value.clone()).unwrap();
    let encoded = encode_server_message(&message).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
        value
    );
}

#[test]
fn server_audit_records_preserve_contexts_above_the_client_argument_node_limit() {
    let context =
        json!([{"type":"user","content":"compact","extension":{"values":vec![0; 100_001]}}]);
    let record = json!({
        "sequence":1,"turn":null,"source":"/demo/coder",
        "content":"INJECT ? TO msg.compact_context","created_at_ms":1,
        "payload":{"arguments":[context],"succeeded":true}
    });
    for frame in [
        json!({"type":"agent.mcl.sync","address":"/demo/coder","records":[record.clone()]}),
        json!({"type":"agent.mcl.res","id":"audit","success":true,"address":"/demo/coder","records":[record],"next_before_sequence":null,"next_after_sequence":null}),
    ] {
        let message: ServerMessage = serde_json::from_value(frame.clone())
            .expect("persisted internal contexts are not client request arguments");
        let text = encode_server_message(&message).unwrap();
        let decoded: ServerMessage = serde_json::from_str(&text).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
    }
}

#[test]
fn server_audit_batch_is_not_limited_by_the_combined_argument_node_count() {
    let records = (1..=50)
        .map(|sequence| {
            json!({
                "sequence":sequence,"turn":null,"source":"/demo/coder",
                "content":"INJECT ? TO msg.compact_context","created_at_ms":1,
                "payload":{"arguments":[vec![0; 2_500]],"succeeded":true}
            })
        })
        .collect::<Vec<_>>();
    let message: ServerMessage = serde_json::from_value(json!({
        "type":"agent.mcl.sync","address":"/demo/coder","records":records
    }))
    .unwrap();
    let text = encode_server_message(&message).unwrap();
    let decoded: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(decoded["records"].as_array().unwrap().len(), 50);
    assert_eq!(
        decoded["records"][49]["payload"]["arguments"][0]
            .as_array()
            .unwrap()
            .len(),
        2_500
    );
}

#[test]
fn client_argument_structure_limits_remain_enforced() {
    let text = json!({
        "type":"mcl.execute","id":"too-many-nodes",
        "message":{"address":"/demo/coder","command":"CONFIG SET ? ?","arguments":["context",vec![0;100_001]]}
    }).to_string();
    let error = parse_client_message(&text).unwrap_err();
    assert_eq!(
        error.to_string(),
        "InvalidRequest: argument structure exceeds limits"
    );
}
