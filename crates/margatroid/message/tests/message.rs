use std::sync::Arc;

use margatroid_message::{AgentMessage, MessageSequence};
use serde_json::{from_value, json, to_value};

#[test]
fn four_variants_round_trip_as_an_array() {
    let array = json!([
        {"type":"system","tag":{"a":1},"extension":{"b":[true]},"content":"s"},
        {"type":"user","content":"u","data":[{"media_type":"image/png","data":"AA=="}]},
        {"type":"assistant","request_id":"r","reasoning":"why","content":"a",
         "tool_calls":[{"id":"1","tool_name":"t","arguments":"{}"}],
         "usage":{"input_tokens":7,"output_tokens":2,"cache_hit_tokens":1},
         "stop_reason":"tool_calls"},
        {"type":"tool_call","tool_call_id":"1","tool_name":"t","content":"ok",
         "data":[{"media_type":"audio/wav","data":"AA=="}],"failed":false}
    ]);
    let messages: MessageSequence = from_value(array.clone()).unwrap();
    assert_eq!(to_value(&messages).unwrap(), array);
    assert!(messages.has_reasoning() && messages.has_tool_calls() && messages.has_data());
    assert!(messages.index(1).unwrap().has_data());
    let result = messages.index(-1).unwrap();
    assert!(matches!(&*result.items()[0], AgentMessage::ToolCall { .. }));
    assert!(result.has_data() && !result.has_tool_calls() && !result.has_reasoning());
}

#[test]
fn absent_lists_default_to_empty() {
    let messages: MessageSequence = from_value(json!([
        {"type":"user","content":""}, {"type":"assistant","reasoning":""}
    ]))
    .unwrap();
    assert!(!messages.has_data() && !messages.has_tool_calls() && !messages.has_reasoning());
    assert_eq!(
        to_value(messages).unwrap(),
        json!([
            {"type":"user","content":"","data":[]},
            {"type":"assistant","reasoning":"","tool_calls":[]}
        ])
    );
}

#[test]
fn rejects_unknown_types_fields_and_invalid_metadata() {
    for value in [
        json!({"type":"user","content":"forged","sequence":1}),
        json!({"type":"user","content":"forged","sequence":null}),
        json!({"type":"inject","messages":[]}),
        json!({"type":"error","content":"e"}),
        json!({"type":"tag","tag":{}}),
        json!({"type":"user","content":"","images":[]}),
        json!({"type":"system","content":"","tag":null}),
        json!({"type":"assistant","extension":[]}),
        json!({"type":"assistant","stop_reason":"other"}),
        json!({"type":"assistant","stop_reason":null}),
        json!({"type":"assistant","usage":{"input_tokens":1,"output_tokens":1,"extra":1}}),
        json!({"type":"assistant","tool_calls":[{"id":"1","tool_name":"t","arguments":"","x":0}]}),
        json!({"type":"user","content":"","data":[{"media_type":"m","data":"","x":0}]}),
    ] {
        assert!(
            from_value::<MessageSequence>(json!([value])).is_err(),
            "{value}"
        );
    }
}

#[test]
fn python_bounds_and_shared_items() {
    let messages = MessageSequence::new(
        (0..3)
            .map(|i| AgentMessage::System {
                created_at_ms: None,
                tag: None,
                extension: None,
                content: i.to_string(),
            })
            .collect(),
    );
    assert_eq!(messages.len(), 3);
    assert_eq!(messages.index(-3), messages.index(0));
    for i in [i64::MIN, -4, 3, i64::MAX] {
        assert!(messages.index(i).is_none());
    }
    assert_eq!(messages.slice(Some(i64::MIN), Some(i64::MAX)), messages);
    assert!(messages.slice(Some(2), Some(1)).empty());
    assert!(messages.slice(None, Some(-4)).empty());
    let first = messages.index(0).unwrap();
    assert_eq!(first.len(), 1);
    assert!(Arc::ptr_eq(&first.items()[0], &messages.items()[0]));
    let joined = messages
        .slice(None, Some(-1))
        .concat(&messages.slice(Some(-1), None));
    assert_eq!(joined, messages);
    for (a, b) in joined.items().iter().zip(messages.clone().items()) {
        assert!(Arc::ptr_eq(a, b));
    }
    let empty = MessageSequence::new(vec![]);
    assert!(empty.index(-1).is_none());
    assert_eq!(empty.slice(None, None), empty);
    assert_eq!(to_value(empty).unwrap(), json!([]));
}

#[test]
fn projection_releases_each_batch_before_loading_the_next() {
    use std::sync::{Mutex, Weak};
    struct Pages(Mutex<Weak<String>>);
    impl margatroid_message::PageSource<Arc<String>> for Pages {
        fn load(&self, indices: &[usize]) -> Result<Vec<Arc<String>>, String> {
            assert!(indices.len() <= 16);
            let mut previous = self.0.lock().unwrap();
            assert!(previous.upgrade().is_none());
            let batch: Vec<_> = indices.iter().map(|n| Arc::new(n.to_string())).collect();
            *previous = Arc::downgrade(&batch[0]);
            Ok(batch)
        }
    }
    let seq = MessageSequence::deferred(Arc::new(Pages(Mutex::default())), 65);
    let values = seq
        .try_map_loaded(
            |s| s.parse::<usize>().map_err(|e| e.to_string()),
            std::convert::identity,
        )
        .unwrap();
    assert_eq!(values, (0..65).collect::<Vec<_>>());
}

#[test]
fn owned_json_export_transfers_metadata_and_preserves_all_fields() {
    let row: AgentMessage=from_value(json!({"type":"assistant","content":"text","extension":{"big":"a".repeat(65536)},"tag":{"key":7}})).unwrap();
    let expected = to_value(&row).unwrap();
    let AgentMessage::Assistant {
        extension: Some(ref map),
        ..
    } = row
    else {
        panic!()
    };
    let ptr = map["big"].as_str().unwrap().as_ptr();
    let value = row.into_json().unwrap();
    assert_eq!(value["extension"]["big"].as_str().unwrap().as_ptr(), ptr);
    assert_eq!(value, expected);
}

#[test]
fn a_match_cannot_hide_a_late_load_failure() {
    struct Source;
    impl margatroid_message::PageSource<Arc<AgentMessage>> for Source {
        fn load(&self, indices: &[usize]) -> Result<Vec<Arc<AgentMessage>>, String> {
            if indices.contains(&16) {
                return Err("page missing".to_string());
            }
            let row: AgentMessage =
                from_value(json!({"type":"assistant","reasoning":"yes"})).unwrap();
            Ok(vec![Arc::new(row); indices.len()])
        }
    }
    let seq = MessageSequence::deferred(Arc::new(Source), 17);
    assert_eq!(
        seq.try_any(AgentMessage::has_reasoning).unwrap_err(),
        "page missing"
    );
    assert_eq!(seq.export_json().unwrap_err(), "page missing");
}

#[test]
fn inline_media_limits_apply_to_final_base64_and_decoded_message_total() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use margatroid_message::{media, validate_media, Media};
    let mut bytes = vec![0; media::MAX_MEDIA_BASE64_BYTES / 4 * 3];
    bytes[..5].copy_from_slice(b"%PDF-");
    let item = Media {
        media_type: "application/pdf".into(),
        data: STANDARD.encode(&bytes),
    };
    assert_eq!(item.data.len(), 10 * 1024 * 1024);
    assert!(validate_media(std::slice::from_ref(&item)).is_ok());
    assert!(validate_media(&vec![item; 3]).is_err());
    bytes.push(0);
    assert!(media::validate_item("application/pdf", &STANDARD.encode(&bytes)).is_err());
}
