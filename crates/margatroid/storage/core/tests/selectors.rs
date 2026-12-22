use serde_json::json;
use storage_core::*;

#[test]
fn mixed_message_sources_keep_literal_and_stored_order_without_losing_structure() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(&dir.path().join("db"), &dir.path().join("cfg"), "").unwrap();
    create(&storage, "a", None);
    create(&storage, "b", Some("current"));
    set(&storage, selector("a", None), 1);
    set(&storage, selector("b", Some("current")), 2);
    let literal = json!({"type":"system","content":"prompt","metadata":[null,true]});
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessageSources {
                sources: vec![
                    MessageSource::Stored(selector("a", Some("current"))),
                    MessageSource::Literal(vec![literal.clone()]),
                    MessageSource::Stored(selector("b", Some("current"))),
                    MessageSource::Literal(vec![]),
                    MessageSource::Stored(selector("a", Some("current")))
                ]
            }
        )
        .unwrap(),
        StorageValue::Messages(vec![
            message(json!(1)),
            literal,
            message(json!(2)),
            message(json!(1))
        ])
    );
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessageSources {
                sources: vec![
                    MessageSource::Literal(vec![message(json!("prefix"))]),
                    MessageSource::Stored(selector("missing", Some("current")))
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
    create(&storage, "a", None);
    create(&storage, "b", Some("current"));
    set(&storage, selector("a", None), 0);
    set(&storage, selector("b", Some("current")), 0);
    let writer = storage.clone();
    let worker = std::thread::spawn(move || {
        for n in 1..100 {
            set(&writer, selector("a", None), n);
        }
    });
    for _ in 0..100 {
        let StorageValue::Messages(values) = execute_storage(
            &storage,
            StorageOperation::ReadMessageSources {
                sources: vec![
                    MessageSource::Stored(selector("a", Some("current"))),
                    MessageSource::Literal(vec![message(json!("prompt"))]),
                    MessageSource::Stored(selector("a", Some("current"))),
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

fn selector(block: &str, instance: Option<&str>) -> MessageSelector {
    MessageSelector {
        block: block.into(),
        instance: instance.map(Into::into),
        selection: MessageSelection::All,
    }
}
fn create(storage: &AgentStorage, name: &str, instance: Option<&str>) {
    execute_storage(
        storage,
        StorageOperation::CreateBlock {
            name: name.into(),
            instance: instance.map(Into::into),
        },
    )
    .unwrap();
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
#[test]
fn current_vm_selector_falls_back_to_persistent_without_exposing_other_vm_temporary_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(&dir.path().join("db"), &dir.path().join("cfg"), "").unwrap();
    create(&storage, "persistent", None);
    create(&storage, "temp", Some("current-vm"));
    create(&storage, "temp", Some("other-vm"));
    create(&storage, "other-only", Some("other-vm"));
    set(&storage, selector("persistent", None), 1);
    set(&storage, selector("temp", Some("current-vm")), 2);
    set(&storage, selector("temp", Some("other-vm")), 3);
    set(&storage, selector("other-only", Some("other-vm")), 4);
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![
                    selector("persistent", Some("current-vm")),
                    selector("temp", Some("current-vm"))
                ]
            }
        )
        .unwrap(),
        StorageValue::Messages(vec![message(json!(1)), message(json!(2))])
    );
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![selector("other-only", Some("current-vm"))]
            }
        )
        .unwrap_err()
        .kind,
        StorageErrorKind::BlockMissing
    );
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![selector("temp", None)]
            }
        )
        .unwrap_err()
        .kind,
        StorageErrorKind::BlockMissing
    );
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![
                MessageSource::Stored(selector("persistent", Some("current-vm"))),
                MessageSource::Stored(selector("temp", Some("current-vm"))),
            ],
            target: selector("persistent", Some("current-vm")),
        },
    )
    .unwrap();
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![selector("persistent", None)]
            }
        )
        .unwrap(),
        StorageValue::Messages(vec![message(json!(1)), message(json!(2))])
    );
    let before = execute_storage(
        &storage,
        StorageOperation::ReadMessages {
            selectors: vec![selector("persistent", None)],
        },
    )
    .unwrap();
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReplaceMessages {
                sources: vec![MessageSource::Stored(selector(
                    "other-only",
                    Some("current-vm")
                ))],
                target: selector("persistent", Some("current-vm"))
            }
        )
        .unwrap_err()
        .kind,
        StorageErrorKind::BlockMissing
    );
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![selector("persistent", None)]
            }
        )
        .unwrap(),
        before
    );
}
#[test]
fn persistent_and_current_temp_selectors_share_one_snapshot_during_concurrent_storage_updates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let storage = open_storage(&path, &dir.path().join("cfg"), "").unwrap();
    create(&storage, "persistent", None);
    create(&storage, "temp", Some("current-vm"));
    set(&storage, selector("persistent", None), 0);
    set(&storage, selector("temp", Some("current-vm")), 0);
    let writer = storage.clone();
    let worker = std::thread::spawn(move || {
        for n in 1..100 {
            set(&writer, selector("persistent", None), n);
        }
    });
    for _ in 0..100 {
        let StorageValue::Messages(values) = execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![
                    selector("persistent", Some("current-vm")),
                    selector("persistent", Some("current-vm")),
                    selector("temp", Some("current-vm")),
                ],
            },
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(values.len(), 3);
        assert_eq!(values[0], values[1]);
        assert_eq!(values[2], message(json!(0)));
    }
    worker.join().unwrap();
}

fn message(value: serde_json::Value) -> serde_json::Value {
    json!({"type":"user","content":value.to_string()})
}

#[test]
fn versioned_edits_check_the_whole_block_and_preserve_history_and_snapshots() {
    use sha2::{Digest, Sha256};
    for instance in [None, Some("vm")] {
        let d = tempfile::tempdir().unwrap();
        let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
        create(&s, "a", instance);
        let input: Vec<_> = (0..4).map(|i| message(json!(i))).collect();
        let original = append_message_history(&s, &input, None).unwrap();
        let history = execute_storage(&s, StorageOperation::ReadHistoryEntries).unwrap();
        execute_storage(
            &s,
            StorageOperation::ReplaceMessages {
                sources: vec![MessageSource::Literal(original.clone())],
                target: selector("a", instance),
            },
        )
        .unwrap();
        snapshot_block(&s, "a", instance).unwrap();
        let read = || read_block_versioned(&s, "a", Some("vm")).unwrap();
        let edit = |rev, i, value| edit_block_message(&s, "a", Some("vm"), rev, i, value);
        let before = read();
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
            original[1].clone(),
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
        assert_eq!(after.0, expected);
        assert_eq!(
            edit(&before.1, 0, None).unwrap_err().kind,
            StorageErrorKind::BlockConflict
        );
        edit(&after.1, 0, None).unwrap();
        assert_eq!(read().0, expected[1..]);
        assert_eq!(
            execute_storage(&s, StorageOperation::ReadHistoryEntries).unwrap(),
            history
        );
        restore_block(&s, "a", instance, 1).unwrap();
        assert_eq!(read(), before);
        assert_eq!(d.path().join("db.blocks/a").exists(), instance.is_none());
    }
}

#[test]
fn persistent_edit_uses_local_writes_and_rolls_back_a_failed_shift() {
    let d = tempfile::tempdir().unwrap();
    let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
    create(&s, "a", None);
    execute_storage(
        &s,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(
                (0..4).map(|i| message(json!(i))).collect(),
            )],
            target: selector("a", None),
        },
    )
    .unwrap();
    let db = rusqlite::Connection::open(d.path().join("db.blocks/a/timeline.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_insert BEFORE INSERT ON messages BEGIN SELECT RAISE(ABORT,'insert'); END;
         CREATE TRIGGER local_delete BEFORE DELETE ON messages WHEN OLD.position != 1
         BEGIN SELECT RAISE(ABORT,'unrelated delete'); END;
         CREATE TRIGGER local_update BEFORE UPDATE ON messages WHEN OLD.position IN (0,3)
         BEGIN SELECT RAISE(ABORT,'blocked update'); END;",
    )
    .unwrap();
    let read = || read_block_versioned(&s, "a", None).unwrap();
    edit_block_message(&s, "a", None, &read().1, 1, Some(message(json!(9)))).unwrap();
    let before = read();
    assert_eq!(
        edit_block_message(&s, "a", None, &before.1, 1, None)
            .unwrap_err()
            .kind,
        StorageErrorKind::WriteFailed
    );
    assert_eq!(read(), before);
    db.execute_batch("DROP TRIGGER local_update").unwrap();
    edit_block_message(&s, "a", None, &before.1, 1, None).unwrap();
    assert_eq!(
        read().0,
        [message(json!(0)), message(json!(2)), message(json!(3))]
    );
}

#[test]
fn move_preserves_order_and_snapshots_for_all_lifecycle_pairs() {
    use serde_json::Value;
    for (from, to) in [
        (None, None),
        (None, Some("vm")),
        (Some("vm"), None),
        (Some("vm"), Some("vm")),
    ] {
        let d = tempfile::tempdir().unwrap();
        let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
        create(&s, "src", from);
        create(&s, "dst", to);
        set(&s, selector("dst", to), 0);
        set(&s, selector("src", from), 1);
        snapshot_block(&s, "src", from).unwrap();
        assert!(move_block_messages::<Value>(&s, "src", "src", "vm").is_err());
        assert!(move_block_messages::<Value>(&s, "src", "missing", "vm").is_err());
        move_block_messages::<Value>(&s, "src", "dst", "vm").unwrap();
        assert_eq!(take_block_message::<Value>(&s, "src", from).unwrap(), None);
        for n in [0, 1] {
            assert_eq!(
                take_block_message::<Value>(&s, "dst", to).unwrap(),
                Some(message(json!(n)))
            );
        }
        assert_eq!(take_block_message::<Value>(&s, "dst", to).unwrap(), None);
        restore_block(&s, "src", from, 1).unwrap();
        assert_eq!(
            take_block_message::<Value>(&s, "src", from).unwrap(),
            Some(message(json!(1)))
        );
        for (name, instance) in [("src", from), ("dst", to)] {
            if instance.is_some() {
                assert!(!d.path().join("db.blocks").join(name).exists());
            }
        }
    }
}

#[test]
fn failed_destination_commit_rolls_back_both_timelines() {
    use serde_json::Value;
    let d = tempfile::tempdir().unwrap();
    let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
    for (name, n) in [("src", 1), ("dst", 2)] {
        create(&s, name, None);
        set(&s, selector(name, None), n);
    }
    // Hold a shared lock: BEGIN IMMEDIATE and writes succeed but COMMIT must fail.
    let reader =
        rusqlite::Connection::open(d.path().join("db.blocks/dst/timeline.sqlite")).unwrap();
    reader
        .execute_batch("BEGIN; SELECT * FROM messages;")
        .unwrap();
    assert_eq!(
        move_block_messages::<Value>(&s, "src", "dst", "vm")
            .unwrap_err()
            .kind,
        StorageErrorKind::WriteFailed
    );
    drop(reader);
    for (name, n) in [("src", 1), ("dst", 2)] {
        assert_eq!(
            take_block_message::<Value>(&s, name, None).unwrap(),
            Some(message(json!(n)))
        );
        assert_eq!(take_block_message::<Value>(&s, name, None).unwrap(), None);
    }
}

#[test]
fn concurrent_moves_appends_and_takes_deliver_each_message_once() {
    use serde_json::Value;
    let d = tempfile::tempdir().unwrap();
    let s = open_storage(&d.path().join("db"), &d.path().join("cfg"), "").unwrap();
    create(&s, "src", Some("vm"));
    create(&s, "dst", None);
    let transfer = || move_block_messages::<Value>(&s, "src", "dst", "vm").unwrap();
    let take = || take_block_message::<Value>(&s, "dst", None).unwrap();
    let mut received = std::thread::scope(|scope| {
        scope.spawn(|| {
            for n in 0..32 {
                let mut target = selector("src", Some("vm"));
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
        received,
        (0..32).map(|n| message(json!(n))).collect::<Vec<_>>()
    );
}
