use serde_json::json;
use storage_core::*;

#[test]
fn mixed_message_sources_keep_literal_and_stored_order_without_losing_structure() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(&dir.path().join("db"), &dir.path().join("cfg"), "").unwrap();
    create(&storage, "a");
    create(&storage, "b");
    set(&storage, selector("a"), 1);
    set(&storage, selector("b"), 2);
    let a = read_block_versioned(&storage, "a").unwrap().0.remove(0);
    let b = read_block_versioned(&storage, "b").unwrap().0.remove(0);
    let literal = json!({"type":"system","content":"prompt","metadata":[null,true]});
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessageSources {
                sources: vec![
                    MessageSource::Stored(selector("a")),
                    MessageSource::Literal(vec![literal.clone()]),
                    MessageSource::Stored(selector("b")),
                    MessageSource::Literal(vec![]),
                    MessageSource::Stored(selector("a"))
                ]
            }
        )
        .unwrap(),
        StorageValue::Messages(vec![a.clone(), literal, b, a])
    );
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessageSources {
                sources: vec![
                    MessageSource::Literal(vec![message(json!("prefix"))]),
                    MessageSource::Stored(selector("missing"))
                ]
            }
        )
        .unwrap_err()
        .kind,
        StorageErrorKind::BlockMissing
    );
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessageSources { sources: vec![] }
        )
        .unwrap(),
        StorageValue::Messages(vec![])
    );
}
#[test]
fn mixed_literal_and_stored_sources_use_one_snapshot_during_concurrent_storage_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let storage = open_storage(&path, &dir.path().join("cfg"), "").unwrap();
    create(&storage, "a");
    create(&storage, "b");
    set(&storage, selector("a"), 0);
    set(&storage, selector("b"), 0);
    let writer = storage.clone();
    let worker = std::thread::spawn(move || {
        for n in 1..100 {
            set(&writer, selector("a"), n);
        }
    });
    for _ in 0..100 {
        let StorageValue::Messages(values) = execute_storage(
            &storage,
            StorageOperation::ReadMessageSources {
                sources: vec![
                    MessageSource::Stored(selector("a")),
                    MessageSource::Literal(vec![message(json!("prompt"))]),
                    MessageSource::Stored(selector("a")),
                ],
            },
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(values.len(), 3);
        assert_eq!(values[0], values[2]);
        assert_eq!(values[1], message(json!("prompt")));
    }
    worker.join().unwrap();
}

fn selector(block: &str) -> MessageSelector {
    MessageSelector {
        block: block.into(),
        selection: MessageSelection::All,
    }
}
fn create(storage: &AgentStorage, name: &str) {
    execute_storage(storage, StorageOperation::CreateBlock { name: name.into() }).unwrap();
}
fn set(storage: &AgentStorage, target: MessageSelector, value: i64) {
    execute_storage(
        storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(vec![message(json!(value))])],
            target,
        },
    )
    .unwrap();
}

fn without_time(mut row: serde_json::Value) -> serde_json::Value {
    assert!(
        row.as_object_mut()
            .unwrap()
            .remove("created_at_ms")
            .unwrap()
            .as_u64()
            .unwrap()
            > 0
    );
    row
}

fn message(value: serde_json::Value) -> serde_json::Value {
    json!({"type":"user","content":value.to_string()})
}

#[test]
fn versioned_edits_check_the_whole_block_and_preserve_snapshots() {
    use sha2::{Digest, Sha256};
    let d = tempfile::tempdir().unwrap();
    let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
    create(&s, "a");
    let original: Vec<_> = (0..4).map(|i| message(json!(i))).collect();
    execute_storage(
        &s,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(original.clone())],
            target: selector("a"),
        },
    )
    .unwrap();
    snapshot_block(&s, Some("before")).unwrap();
    let read = || read_block_versioned(&s, "a").unwrap();
    let edit = |rev, i, value| edit_block_message(&s, "a", rev, i, value);
    let before = read();
    let mut original = original;
    for (row, saved) in original.iter_mut().zip(&before.0) {
        assert!(saved["created_at_ms"].as_u64().unwrap() > 0);
        row["created_at_ms"] = saved["created_at_ms"].clone();
    }
    assert_eq!(before.0, original);
    let digest = Sha256::digest(serde_json::to_vec(&original).unwrap());
    assert_eq!(before.1, format!("{digest:x}"));
    for index in [4, u64::MAX] {
        assert_eq!(
            edit(&before.1, index, None).unwrap_err().kind,
            StorageErrorKind::InvalidRange
        );
    }
    for invalid in [
        json!({"type":"user","content":"x","sequence":1}),
        json!({"type":"user","content":"x","sequence":null}),
        json!({"type":"inject","messages":[original[1]]}),
        json!({"type":"user","content":42}),
    ] {
        assert_eq!(
            edit(&before.1, 1, Some(invalid)).unwrap_err().kind,
            StorageErrorKind::InvalidRecord
        );
    }
    assert_eq!(read(), before);
    let replacement = json!({"type":"assistant","content":"new","tag":{"k":1}});
    edit(&before.1, 1, Some(replacement.clone())).unwrap();
    let mut expected = original.clone();
    expected[1] = replacement;
    let after = read();
    expected[1]["created_at_ms"] = after.0[1]["created_at_ms"].clone();
    assert_eq!(after.0, expected);
    assert_eq!(
        edit(&before.1, 0, None).unwrap_err().kind,
        StorageErrorKind::BlockConflict
    );
    edit(&after.1, 0, None).unwrap();
    assert_eq!(read().0, expected[1..]);
    restore_block(&s, 1).unwrap();
    assert_eq!(read(), before);
}

#[test]
fn persistent_edit_uses_local_writes_and_rolls_back_a_failed_delete() {
    let d = tempfile::tempdir().unwrap();
    let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
    create(&s, "a");
    execute_storage(
        &s,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(
                (0..4).map(|i| message(json!(i))).collect(),
            )],
            target: selector("a"),
        },
    )
    .unwrap();
    let db = rusqlite::Connection::open(d.path().join("snapshots/@.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_insert BEFORE INSERT ON block_1 BEGIN SELECT RAISE(ABORT,'insert'); END;
         CREATE TRIGGER local_delete BEFORE DELETE ON block_1 WHEN OLD.position != 2
         BEGIN SELECT RAISE(ABORT,'unrelated delete'); END;
         CREATE TRIGGER local_update BEFORE DELETE ON block_1
         BEGIN SELECT RAISE(ABORT,'blocked update'); END;",
    )
    .unwrap();
    let read = || read_block_versioned(&s, "a").unwrap();
    edit_block_message(&s, "a", &read().1, 1, Some(message(json!(9)))).unwrap();
    let before = read();
    assert_eq!(
        edit_block_message(&s, "a", &before.1, 1, None)
            .unwrap_err()
            .kind,
        StorageErrorKind::WriteFailed
    );
    assert_eq!(read(), before);
    db.execute_batch("DROP TRIGGER local_update").unwrap();
    edit_block_message(&s, "a", &before.1, 1, None).unwrap();
    assert_eq!(
        read().0,
        [
            before.0[0].clone(),
            before.0[2].clone(),
            before.0[3].clone()
        ]
    );
}

#[test]
fn move_preserves_order_and_snapshots() {
    use serde_json::Value;
    let d = tempfile::tempdir().unwrap();
    let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
    create(&s, "src");
    create(&s, "dst");
    set(&s, selector("dst"), 0);
    set(&s, selector("src"), 1);
    snapshot_block(&s, None).unwrap();
    assert!(move_block_messages::<Value>(&s, "src", "src").is_err());
    assert!(move_block_messages::<Value>(&s, "src", "missing").is_err());
    move_block_messages::<Value>(&s, "src", "dst").unwrap();
    assert_eq!(take_block_message::<Value>(&s, "src").unwrap(), None);
    for n in [0, 1] {
        assert_eq!(
            take_block_message::<Value>(&s, "dst")
                .unwrap()
                .map(without_time),
            Some(message(json!(n)))
        );
    }
    assert_eq!(take_block_message::<Value>(&s, "dst").unwrap(), None);
    restore_block(&s, 1).unwrap();
    assert_eq!(
        take_block_message::<Value>(&s, "src")
            .unwrap()
            .map(without_time),
        Some(message(json!(1)))
    );
    assert_eq!(
        take_block_message::<Value>(&s, "dst")
            .unwrap()
            .map(without_time),
        Some(message(json!(0)))
    );
}

#[test]
fn failed_destination_commit_rolls_back_both_timelines() {
    use serde_json::Value;
    let d = tempfile::tempdir().unwrap();
    let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
    for (name, n) in [("src", 1), ("dst", 2)] {
        create(&s, name);
        set(&s, selector(name), n);
    }
    // Hold a shared lock: BEGIN IMMEDIATE and writes succeed but COMMIT must fail.
    let reader = rusqlite::Connection::open(d.path().join("snapshots/@.sqlite")).unwrap();
    reader
        .execute_batch("BEGIN; SELECT * FROM block_1;")
        .unwrap();
    assert_eq!(
        move_block_messages::<Value>(&s, "src", "dst")
            .unwrap_err()
            .kind,
        StorageErrorKind::WriteFailed
    );
    drop(reader);
    for (name, n) in [("src", 1), ("dst", 2)] {
        assert_eq!(
            take_block_message::<Value>(&s, name)
                .unwrap()
                .map(without_time),
            Some(message(json!(n)))
        );
        assert_eq!(take_block_message::<Value>(&s, name).unwrap(), None);
    }
}

#[test]
fn concurrent_moves_appends_and_takes_deliver_each_message_once() {
    use serde_json::Value;
    let d = tempfile::tempdir().unwrap();
    let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
    create(&s, "src");
    create(&s, "dst");
    let transfer = || move_block_messages::<Value>(&s, "src", "dst").unwrap();
    let take = || take_block_message::<Value>(&s, "dst").unwrap();
    let mut received = std::thread::scope(|scope| {
        scope.spawn(|| {
            for n in 0..32 {
                let mut target = selector("src");
                target.selection = MessageSelection::Index(-1);
                set(&s, target, n);
            }
        });
        scope.spawn(|| {
            for _ in 0..16 {
                transfer();
            }
        });
        let consumer = || (0..16).filter_map(|_| take()).collect::<Vec<_>>();
        let other = scope.spawn(consumer);
        let mut items = consumer();
        items.extend(other.join().unwrap());
        items
    });
    transfer();
    received.extend(std::iter::from_fn(take));
    received.sort_by_key(|v| v["content"].as_str().unwrap().parse::<i64>().unwrap());
    assert_eq!(
        received.into_iter().map(without_time).collect::<Vec<_>>(),
        (0..32).map(|n| message(json!(n))).collect::<Vec<_>>()
    );
}
