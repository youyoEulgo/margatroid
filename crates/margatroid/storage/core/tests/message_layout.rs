use rusqlite::Connection;
use serde_json::{json, Value};
use storage_core::*;

fn open(dir: &std::path::Path) -> AgentStorage {
    open_storage(&dir.join("state.sqlite"), &dir.join("setting.toml"), "").unwrap()
}
fn selector() -> MessageSelector {
    MessageSelector {
        block: "session".into(),
        field: "messages".into(),
        instance: None,
        selection: MessageSelection::All,
    }
}
#[test]
fn normalized_columns_round_trip_every_role_without_redundant_payload() {
    let d = tempfile::tempdir().unwrap();
    let storage = open(d.path());
    let messages = vec![
        json!({"type":"system","content":"instructions","meta":"keep","tag":{"token":"system"}}),
        json!({"type":"user","content":"question","data":[{"media_type":"image/png","data":"AA=="}],"tag":{"token":"user"}}),
        json!({"type":"assistant","reasoning":"think once","content":"answer","data":{"custom":true},"tool_calls":[{"id":"call","tool_name":"read","arguments":"{}"}],"usage":{"input_tokens":1},"tag":{"token":"assistant"}}),
        json!({"type":"tool_call","tool_call_id":"call","tool_name":"read","content":"result","data":[],"failed":false,"tag":{"token":"tool"}}),
        json!({"type":"inject","messages":[{"type":"user","content":"nested","tag":{"nested":true}}],"meta":1,"tag":{"token":"inject"}}),
        json!({"type":"error","message":"failure","request_id":"request","tag":{"token":"error"}}),
        json!({"type":"tag","tag":{"token":"request","retry":{"attempt":1,"total":5}}}),
    ];
    let saved = append_message_history(&storage, &messages, Some("turn")).unwrap();
    for (i, (saved, original)) in saved.iter().zip(&messages).enumerate() {
        let mut expected = original.clone();
        expected["sequence"] = json!(i + 1);
        assert_eq!(*saved, expected);
    }
    execute_storage(
        &storage,
        StorageOperation::CreateBlock {
            name: "session".into(),
            fields: vec!["messages".into()],
            instance: None,
        },
    )
    .unwrap();
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(saved.clone())],
            target: selector(),
        },
    )
    .unwrap();
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![selector()]
            }
        )
        .unwrap(),
        StorageValue::Messages(saved.clone())
    );
    let db = Connection::open(d.path().join("state.sqlite")).unwrap();
    let raw: (String, String, String, String) = db
        .query_row(
            "SELECT role,content,tool_call,payload FROM agent_messages WHERE sequence=3",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(raw.0, "assistant");
    assert_eq!(
        serde_json::from_str::<Value>(&raw.1).unwrap(),
        json!({"reasoning":"think once","content":"answer"})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&raw.2).unwrap(),
        messages[2]["tool_calls"]
    );
    assert_eq!(
        serde_json::from_str::<Value>(&raw.3).unwrap(),
        json!({"usage":{"input_tokens":1},"tag":{"token":"assistant"}})
    );
    let block =
        Connection::open(d.path().join("state.sqlite.blocks/session/timeline.sqlite")).unwrap();
    let rows: Vec<(Option<i64>, String)> = block
        .prepare("SELECT sequence,payload FROM f0 ORDER BY position")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(rows.len(), 7);
    assert_eq!(rows[2].0, Some(3));
    assert_eq!(rows[2].1, raw.3);
    let StorageValue::HistoryEntries(history) =
        execute_storage(&storage, StorageOperation::ReadAgentMessages).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        history
            .into_iter()
            .map(|r| r.record.payload)
            .collect::<Vec<_>>(),
        saved
    );
    drop(block);
    drop(db);
    drop(storage);
    let reopened = open(d.path());
    assert_eq!(
        execute_storage(
            &reopened,
            StorageOperation::ReadMessages {
                selectors: vec![selector()]
            }
        )
        .unwrap(),
        StorageValue::Messages(saved)
    );
}
#[test]
fn history_appends_are_new_and_block_sequences_are_optional_driver_metadata() {
    let d = tempfile::tempdir().unwrap();
    let storage = open(d.path());
    let saved = append_message_history(
        &storage,
        &[json!({"type":"user","content":"original"})],
        None,
    )
    .unwrap();
    assert_eq!(saved[0]["sequence"], 1);
    let edited = json!({"type":"user","content":"edited","sequence":1});
    for (index, message) in [
        saved[0].clone(),
        edited.clone(),
        json!({"type":"user","content":"foreign","sequence":99}),
    ]
    .iter()
    .enumerate()
    {
        let row = append_message_history(&storage, std::slice::from_ref(message), None).unwrap();
        assert_eq!(row[0]["sequence"], index + 2);
        assert_eq!(row[0]["content"], message["content"]);
    }
    execute_storage(
        &storage,
        StorageOperation::CreateBlock {
            name: "session".into(),
            fields: vec!["messages".into()],
            instance: None,
        },
    )
    .unwrap();
    let values = vec![
        edited,
        json!({"type":"user","content":"no sequence"}),
        json!({"type":"user","content":"foreign","sequence":99}),
    ];
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(values.clone())],
            target: selector(),
        },
    )
    .unwrap();
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![selector()]
            }
        )
        .unwrap(),
        StorageValue::Messages(values)
    );
    let StorageValue::HistoryEntries(history) =
        execute_storage(&storage, StorageOperation::ReadAgentMessages).unwrap()
    else {
        panic!()
    };
    assert_eq!(history.len(), 4);
    assert_eq!(history[0].record.payload["content"], "original");
    let db =
        Connection::open(d.path().join("state.sqlite.blocks/session/timeline.sqlite")).unwrap();
    let sequence: Vec<Option<i64>> = db
        .prepare("SELECT sequence FROM f0 ORDER BY position")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(sequence, [Some(1), None, Some(99)]);
    for bad in [
        json!({"type":"assistant","content":"x","replay":{}}),
        json!({"type":"user","content":"x","images":[]}),
        json!({"type":"unknown","content":"x"}),
    ] {
        assert!(append_message_history(&storage, &[bad], None).is_err());
    }
}

#[test]
fn temp_create_opens_existing_content_and_payload_duplicates_are_rejected() {
    let d = tempfile::tempdir().unwrap();
    let storage = open(d.path());
    let create = || StorageOperation::CreateBlock {
        name: "entry".into(),
        fields: vec!["pending".into()],
        instance: Some("vm".into()),
    };
    execute_storage(&storage, create()).unwrap();
    let target = MessageSelector {
        block: "entry".into(),
        field: "pending".into(),
        instance: Some("vm".into()),
        selection: MessageSelection::All,
    };
    let value = json!({"type":"user","content":"keep"});
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(vec![value.clone()])],
            target: target.clone(),
        },
    )
    .unwrap();
    execute_storage(&storage, create()).unwrap();
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![target]
            }
        )
        .unwrap(),
        StorageValue::Messages(vec![value])
    );
    assert!(!d.path().join("state.sqlite.blocks").exists());
    append_message_history(
        &storage,
        &[json!({"type":"assistant","content":"answer","reasoning":"thought"})],
        None,
    )
    .unwrap();
    let db = Connection::open(d.path().join("state.sqlite")).unwrap();
    for key in [
        "content",
        "reasoning",
        "data",
        "replay",
        "images",
        "sequence",
        "type",
        "tool_calls",
    ] {
        db.execute(
            "UPDATE agent_messages SET payload=?1",
            [json!({key:"duplicate"}).to_string()],
        )
        .unwrap();
        assert_eq!(
            execute_storage(&storage, StorageOperation::ReadAgentMessages)
                .unwrap_err()
                .kind,
            StorageErrorKind::SchemaMismatch
        );
    }
}

#[test]
fn tagged_assistant_preserves_compaction_semantics_as_driver_metadata() {
    let d = tempfile::tempdir().unwrap();
    let storage = open(d.path());
    let message = json!({"type":"assistant","tag":{"token":"compact-generation","compact":{}},"content":"compressed context","reasoning":"summary reasoning","request_id":"compact-generation","stop_reason":"completed","tool_calls":[],"usage":{"input_tokens":20,"output_tokens":3}});
    let saved = append_message_history(&storage, std::slice::from_ref(&message), None).unwrap();
    let mut expected = message;
    expected["sequence"] = json!(1);
    assert_eq!(saved, vec![expected.clone()]);
    let db = Connection::open(d.path().join("state.sqlite")).unwrap();
    let (role, text, payload): (String, String, String) = db
        .query_row(
            "SELECT role,content,payload FROM agent_messages WHERE sequence=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(role, "assistant");
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        json!({"content":"compressed context","reasoning":"summary reasoning"})
    );
    assert!(serde_json::from_str::<Value>(&payload)
        .unwrap()
        .get("content")
        .is_none());
    drop(db);
    drop(storage);
    let reopened = open(d.path());
    let StorageValue::HistoryEntries(rows) =
        execute_storage(&reopened, StorageOperation::ReadAgentMessages).unwrap()
    else {
        panic!("history");
    };
    assert_eq!(rows[0].record.payload, expected);
}

#[test]
fn invalid_tag_and_container_messages_roll_back_the_entire_append() {
    let directory = tempfile::tempdir().unwrap();
    let storage = open(directory.path());
    let valid = json!({"type":"user","content":"first","tag":{}});
    let mut invalid = vec![
        json!({"type":"compact","content":"removed"}),
        json!({"type":"tag"}),
        json!({"type":"tag","tag":null}),
        json!({"type":"tag","tag":{},"content":"forbidden"}),
        json!({"type":"tag","tag":{},"messages":[]}),
        json!({"type":"tag","tag":{},"reasoning":"forbidden"}),
        json!({"type":"tag","tag":{},"custom":"forbidden"}),
    ];
    for kind in [
        "system",
        "user",
        "assistant",
        "tool_call",
        "error",
        "inject",
    ] {
        for tag in [Value::Null, json!([]), json!("token"), json!(5)] {
            let mut value = match kind {
                "error" => json!({"type":kind,"message":"failure"}),
                "inject" => json!({"type":kind,"messages":[]}),
                _ => json!({"type":kind,"content":"message"}),
            };
            value["tag"] = tag;
            invalid.push(value);
        }
    }
    for nested in [
        json!({"type":"inject","messages":[]}),
        json!({"type":"tag","tag":{}}),
        json!({"type":"error","message":"failure"}),
        json!({"type":"compact","content":"removed"}),
        json!({"type":"user","content":"nested","tag":null}),
    ] {
        invalid.push(json!({"type":"inject","messages":[nested],"tag":{"token":"batch"}}));
    }
    for value in invalid {
        assert_eq!(
            append_message_history(&storage, &[valid.clone(), value], None)
                .unwrap_err()
                .kind,
            StorageErrorKind::InvalidRecord
        );
        let StorageValue::HistoryEntries(rows) =
            execute_storage(&storage, StorageOperation::ReadAgentMessages).unwrap()
        else {
            panic!("history")
        };
        assert!(rows.is_empty());
    }
    let saved = append_message_history(&storage, &[json!({"type":"tag","tag":{}})], None).unwrap();
    assert_eq!(saved, vec![json!({"type":"tag","tag":{},"sequence":1})]);
    let db = Connection::open(directory.path().join("state.sqlite")).unwrap();
    let row: (String, String, Option<String>, Option<String>, String) = db
        .query_row(
            "SELECT role,content,data,tool_call,payload FROM agent_messages",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "tag".into(),
            String::new(),
            None,
            None,
            json!({"tag":{}}).to_string()
        )
    );
}

#[test]
fn tags_and_flat_injected_messages_survive_snapshot_restore_without_column_changes() {
    let directory = tempfile::tempdir().unwrap();
    let storage = open(directory.path());
    execute_storage(
        &storage,
        StorageOperation::CreateBlock {
            name: "session".into(),
            fields: vec!["messages".into()],
            instance: None,
        },
    )
    .unwrap();
    let batch = json!({"type":"inject","tag":{"token":"batch"},"messages":[
        {"type":"system","content":"instructions","tag":{"s":true}},
        {"type":"user","content":"question","tag":{"u":true}},
        {"type":"assistant","content":"answer","tag":{"a":true}},
        {"type":"tool_call","content":"result","tool_call_id":"call","tool_name":"tool","tag":{"t":true}}
    ]});
    let values = vec![
        json!({"type":"tag","tag":{"token":"generation","inference":{}}}),
        batch,
    ];
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(values.clone())],
            target: selector(),
        },
    )
    .unwrap();
    snapshot_block(&storage, "session", None).unwrap();
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(vec![
                json!({"type":"user","content":"replacement"}),
            ])],
            target: selector(),
        },
    )
    .unwrap();
    restore_block(&storage, "session", None, 1).unwrap();
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![selector()]
            }
        )
        .unwrap(),
        StorageValue::Messages(values)
    );
}

#[test]
fn obsolete_compact_rows_and_invalid_persisted_tags_fail_explicitly() {
    let directory = tempfile::tempdir().unwrap();
    let storage = open(directory.path());
    append_message_history(
        &storage,
        &[json!({"type":"assistant","content":"answer","tag":{"token":"test"}})],
        None,
    )
    .unwrap();
    let db = Connection::open(directory.path().join("state.sqlite")).unwrap();
    db.execute("UPDATE agent_messages SET role='compact'", [])
        .unwrap();
    assert_eq!(
        execute_storage(&storage, StorageOperation::ReadAgentMessages)
            .unwrap_err()
            .kind,
        StorageErrorKind::SchemaMismatch
    );
    db.execute(
        "UPDATE agent_messages SET role='assistant',payload='{\"tag\":null}'",
        [],
    )
    .unwrap();
    assert_eq!(
        execute_storage(&storage, StorageOperation::ReadAgentMessages)
            .unwrap_err()
            .kind,
        StorageErrorKind::SchemaMismatch
    );
}

#[test]
fn assistant_standard_stop_reasons_roundtrip_and_invalid_batches_are_atomic() {
    let directory = tempfile::tempdir().unwrap();
    let storage = open(directory.path());
    let messages=["completed","tool_calls","length","content_filter"].map(|reason|json!({"type":"assistant","content":"answer","stop_reason":reason,"tag":{"stop_reason":"driver-custom"}}));
    let saved = append_message_history(&storage, &messages, None).unwrap();
    let StorageValue::HistoryEntries(entries) =
        execute_storage(&storage, StorageOperation::ReadAgentMessages).unwrap()
    else {
        panic!("history expected")
    };
    assert_eq!(
        entries
            .into_iter()
            .map(|entry| entry.record.payload)
            .collect::<Vec<_>>(),
        saved
    );
    for reason in [
        json!("cancelled"),
        json!("custom"),
        json!("error"),
        json!(null),
        json!(42),
    ] {
        assert_eq!(
            append_message_history(
                &storage,
                &[
                    json!({"type":"user","content":"must roll back"}),
                    json!({"type":"assistant","content":"answer","stop_reason":reason})
                ],
                None
            )
            .unwrap_err()
            .kind,
            StorageErrorKind::InvalidRecord
        );
    }
    let db = Connection::open(directory.path().join("state.sqlite")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM agent_messages", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        4
    );
    db.execute(
        "UPDATE agent_messages SET payload='{\"stop_reason\":\"cancelled\"}' WHERE sequence=1",
        [],
    )
    .unwrap();
    assert_eq!(
        execute_storage(&storage, StorageOperation::ReadAgentMessages)
            .unwrap_err()
            .kind,
        StorageErrorKind::SchemaMismatch
    );
}

#[test]
fn extensions_roundtrip_all_roles_and_remain_single_payload_fields() {
    let directory = tempfile::tempdir().unwrap();
    let storage = open(directory.path());
    let extension = json!({"provider":"example","value":{"type":"compact","tag":null,"data":[{"media_type":42}],"replay":{"opaque":true}}});
    let mut messages = vec![
        json!({"type":"system","content":"instructions"}),
        json!({"type":"user","content":"question"}),
        json!({"type":"assistant","content":"answer","tool_calls":[]}),
        json!({"type":"tool_call","tool_call_id":"call","tool_name":"read","content":"result","failed":false}),
        json!({"type":"error","message":"failure"}),
        json!({"type":"inject","messages":[{"type":"user","content":"nested","extension":{"inner":true}}]}),
        json!({"type":"tag","tag":{"token":"group"}}),
    ];
    for message in &mut messages {
        message["extension"] = extension.clone();
    }
    let saved = append_message_history(&storage, &messages, None).unwrap();
    let db = Connection::open(directory.path().join("state.sqlite")).unwrap();
    for (index, message) in saved.iter().enumerate() {
        assert_eq!(message["extension"], extension);
        let payload: String = db
            .query_row(
                "SELECT payload FROM agent_messages WHERE sequence=?1",
                [index as i64 + 1],
                |row| row.get(0),
            )
            .unwrap();
        let payload: Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(payload["extension"], extension);
        assert!(payload.get("type").is_none());
        assert!(payload.get("content").is_none());
    }
    execute_storage(
        &storage,
        StorageOperation::CreateBlock {
            name: "session".into(),
            fields: vec!["messages".into()],
            instance: None,
        },
    )
    .unwrap();
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(saved.clone())],
            target: selector(),
        },
    )
    .unwrap();
    snapshot_block(&storage, "session", None).unwrap();
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(vec![])],
            target: selector(),
        },
    )
    .unwrap();
    restore_block(&storage, "session", None, 1).unwrap();
    drop(db);
    drop(storage);
    let reopened = open(directory.path());
    assert_eq!(
        execute_storage(
            &reopened,
            StorageOperation::ReadMessages {
                selectors: vec![selector()]
            }
        )
        .unwrap(),
        StorageValue::Messages(saved.clone())
    );
    let StorageValue::HistoryEntries(history) =
        execute_storage(&reopened, StorageOperation::ReadAgentMessages).unwrap()
    else {
        panic!("history")
    };
    assert_eq!(
        history
            .into_iter()
            .map(|row| row.record.payload)
            .collect::<Vec<_>>(),
        saved
    );
}

#[test]
fn invalid_extensions_reject_the_entire_history_batch_and_persisted_rows() {
    let directory = tempfile::tempdir().unwrap();
    let storage = open(directory.path());
    for extension in [Value::Null, json!("opaque"), json!([]), json!(1)] {
        let batch = [
            json!({"type":"user","content":"first"}),
            json!({"type":"assistant","content":"second","extension":extension}),
        ];
        assert_eq!(
            append_message_history(&storage, &batch, None)
                .unwrap_err()
                .kind,
            StorageErrorKind::InvalidRecord
        );
    }
    let db = Connection::open(directory.path().join("state.sqlite")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM agent_messages", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    append_message_history(
        &storage,
        &[json!({"type":"tag","tag":{},"extension":{}})],
        None,
    )
    .unwrap();
    db.execute(
        r#"UPDATE agent_messages SET payload='{"tag":{},"extension":null}'"#,
        [],
    )
    .unwrap();
    assert_eq!(
        execute_storage(&storage, StorageOperation::ReadAgentMessages)
            .unwrap_err()
            .kind,
        StorageErrorKind::SchemaMismatch
    );
}
