use margatroid_message::MessageSequence;
use rusqlite::Connection;
use serde_json::{json, Value};
use storage_core::*;

fn open(dir: &std::path::Path) -> AgentStorage {
    open_storage(&dir.join("state.sqlite"), &dir.join("setting.toml"), "").unwrap()
}

#[test]
fn normalized_pages_round_trip_all_roles_tags_and_extensions_on_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    let mut values = vec![
        json!({"type":"system","content":"instructions"}),
        json!({"type":"user","content":"question","data":[{"media_type":"image/png","data":"AA=="}]}),
        json!({"type":"assistant","request_id":"r1","reasoning":"think once","content":"answer","tool_calls":[{"id":"call","tool_name":"read","arguments":"{}"}],"usage":{"input_tokens":1,"output_tokens":2,"cache_hit_tokens":null}}),
        json!({"type":"tool_call","tool_call_id":"call","tool_name":"read","content":"result","data":[],"failed":false}),
    ];
    for reason in ["completed", "tool_calls", "length", "content_filter"] {
        let calls = if reason == "tool_calls" {
            vec![json!({"id":"call","tool_name":"read","arguments":"{}"})]
        } else {
            vec![]
        };
        values.push(
            json!({"type":"assistant","content":"answer","stop_reason":reason,"tool_calls":calls}),
        );
    }
    for (i, value) in values.iter_mut().enumerate() {
        value["tag"] = json!({"compact":i,"nested":[true,null]});
        value["extension"] = json!({"opaque":{"id":i}});
    }
    let messages: MessageSequence = serde_json::from_value(json!(values)).unwrap();
    let refs = with_pages(&storage, |p| p.save(&messages)).unwrap();
    close_storage(&storage).unwrap();
    let reopened = open(dir.path());
    let loaded = with_pages(&reopened, |p| p.materialize(&refs)).unwrap();
    assert_eq!(serde_json::to_value(loaded).unwrap(), json!(values));
    let db = Connection::open(dir.path().join("state.sqlite")).unwrap();
    let mut query = db
        .prepare("SELECT role,content,data,tool_call,payload FROM pages ORDER BY page_id")
        .unwrap();
    let mut rows = query.query([]).unwrap();
    for value in &values {
        let row = rows.next().unwrap().unwrap();
        let text: String = row.get(1).unwrap();
        let payload: Value = serde_json::from_str(&row.get::<_, String>(4).unwrap()).unwrap();
        let mut expected = value.as_object().unwrap().clone();
        for key in ["type", "content", "reasoning", "data", "tool_calls"] {
            expected.remove(key);
        }
        assert_eq!(
            row.get::<_, String>(4).unwrap(),
            Value::Object(expected).to_string()
        );
        assert_eq!(row.get::<_, String>(0).unwrap(), value["type"]);
        assert_eq!(payload["extension"], value["extension"]);
        assert_eq!(payload["tag"], value["tag"]);
        for key in [
            "type",
            "sequence",
            "reasoning",
            "content",
            "data",
            "tool_calls",
        ] {
            assert!(payload.get(key).is_none());
        }
        for (column, key) in [(2, "data"), (3, "tool_calls")] {
            let raw: Option<String> = row.get(column).unwrap();
            assert_eq!(raw, value.get(key).map(Value::to_string));
            assert_eq!(
                raw.map(|v| serde_json::from_str::<Value>(&v).unwrap())
                    .as_ref(),
                value.get(key)
            );
        }
        if value["type"] == "assistant" {
            let body: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(text, body.to_string());
            assert_eq!(body.get("content"), value.get("content"));
            assert_eq!(body.get("reasoning"), value.get("reasoning"));
        } else {
            assert_eq!(text, value["content"]);
        }
    }
    assert!(rows.next().unwrap().is_none());
}

#[test]
fn invalid_assistants_never_create_pages_through_either_write_path() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    let db = Connection::open(dir.path().join("state.sqlite")).unwrap();
    with_pages(&storage, |p| p.create_block("recent")).unwrap();
    let call = json!({"id":"call","tool_name":"read","arguments":"{}"});
    for bad in [
        json!({"type":"assistant"}),
        json!({"type":"assistant","reasoning":"partial","stop_reason":"completed"}),
        json!({"type":"assistant","reasoning":"partial","content":"  ","extension":{"x":true}}),
        json!({"type":"assistant","content":"text","stop_reason":"tool_calls"}),
        json!({"type":"assistant","tool_calls":[call,call]}),
        json!({"type":"assistant","tool_calls":[{"id":" ","tool_name":"read","arguments":"{}"}]}),
        json!({"type":"assistant","tool_calls":[{"id":"t","tool_name":"read","arguments":"{"}]}),
        json!({"type":"assistant","tool_calls":[{"id":"t","tool_name":"read","arguments":"[]"}]}),
        json!({"type":"tool_call","tool_call_id":"","tool_name":"read","content":"error","failed":true}),
    ] {
        let batch = json!([{"type":"user","content":"valid"},bad]);
        let typed: MessageSequence = serde_json::from_value(batch.clone()).unwrap();
        assert_eq!(
            with_pages(&storage, |p| p.save(&typed)).unwrap_err().kind,
            StorageErrorKind::InvalidRecord
        );
        let op = StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(batch.as_array().unwrap().clone())],
            target: MessageSelector {
                block: "recent".into(),
                selection: MessageSelection::All,
            },
        };
        assert_eq!(
            execute_storage(&storage, op).unwrap_err().kind,
            StorageErrorKind::InvalidRecord
        );
        assert_eq!(
            db.query_row("SELECT count(*) FROM pages", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    let valid: MessageSequence = serde_json::from_value(json!([
        {"type":"assistant","reasoning":"thought","tool_calls":[call],"stop_reason":"tool_calls"},
        {"type":"tool_call","tool_call_id":"call","tool_name":"read","content":"","failed":false},
        {"type":"assistant","content":"accepted partial"}
    ]))
    .unwrap();
    assert_eq!(with_pages(&storage, |p| p.save(&valid)).unwrap().len(), 3);
}

#[test]
fn malformed_persisted_page_fields_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    let db = Connection::open(dir.path().join("state.sqlite")).unwrap();
    db.execute_batch("DROP TRIGGER immutable_update").unwrap();
    let messages = serde_json::from_value(json!([{"type":"assistant","content":"ok"}])).unwrap();
    let refs = with_pages(&storage, |p| p.save(&messages)).unwrap();
    for payload in [
        json!({"content":"duplicate"}),
        json!({"reasoning":"duplicate"}),
        json!({"type":"error"}),
        json!({"sequence":1}),
        json!({"images":[]}),
        json!({"tool_calls":[]}),
        json!({"data":[]}),
        json!({"replay":{}}),
        json!({"tag":false}),
        json!({"extension":null}),
        json!({"stop_reason":"compact"}),
        json!({"extension":{"nested":[1,2,3]},"unexpected":true}),
        json!({"extension":{},"usage":{"input_tokens":false}}),
    ] {
        db.execute("UPDATE pages SET payload=?1", [payload.to_string()])
            .unwrap();
        assert_eq!(
            with_pages(&storage, |p| p.materialize(&refs))
                .unwrap_err()
                .kind,
            StorageErrorKind::SchemaMismatch,
            "{payload}"
        );
    }
}

#[test]
fn unsupported_roles_and_invalid_metadata_do_not_commit_partial_pages() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    let db = Connection::open(dir.path().join("state.sqlite")).unwrap();
    with_pages(&storage, |p| p.create_block("session")).unwrap();
    for bad in [
        json!({"type":"tag","tag":{}}),
        json!({"type":"error","message":"oops"}),
        json!({"type":"inject","messages":[]}),
        json!({"type":"compact"}),
        json!({"type":"assistant","stop_reason":"retry"}),
        json!({"type":"assistant","stop_reason":null}),
        json!({"type":"user","content":"bad","extension":[]}),
        json!({"type":"user","content":"bad","tag":null}),
        json!({"type":"user","content":"bad","sequence":1}),
        json!({"type":"user","content":"bad","images":[]}),
    ] {
        let operation = StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(vec![
                json!({"type":"system","content":"valid"}),
                bad,
            ])],
            target: MessageSelector {
                block: "session".into(),
                selection: MessageSelection::All,
            },
        };
        assert_eq!(
            execute_storage(&storage, operation).unwrap_err().kind,
            StorageErrorKind::InvalidRecord
        );
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM pages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}
