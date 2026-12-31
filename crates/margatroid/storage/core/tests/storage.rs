use rusqlite::Connection;
use serde_json::{json, Value};
use std::fs;
use storage_core::*;

#[test]
fn multi_selector_read_has_one_snapshot_during_concurrent_storage_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let storage = open_storage(&path, &dir.path().join("cfg"), "").unwrap();
    create(&storage, "b");
    replace(&storage, "b", vec![message(json!(0))]);
    let writer = storage.clone();
    let thread = std::thread::spawn(move || {
        for n in 1..100 {
            replace(&writer, "b", vec![message(json!(n))]);
        }
    });
    for _ in 0..100 {
        let StorageValue::Messages(values) = execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![selector("b"), selector("b")],
            },
        )
        .unwrap() else {
            panic!()
        };
        assert_eq!(values.len(), 2);
        assert_eq!(values[0], values[1]);
    }
    thread.join().unwrap();
}

fn selector(block: &str) -> MessageSelector {
    MessageSelector {
        block: block.into(),
        selection: MessageSelection::All,
    }
}
fn create(storage: &AgentStorage, block: &str) {
    assert_eq!(
        execute_storage(
            storage,
            StorageOperation::CreateBlock { name: block.into() }
        )
        .unwrap(),
        StorageValue::Unit
    );
}
fn replace(storage: &AgentStorage, block: &str, values: Vec<Value>) {
    execute_storage(
        storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(values)],
            target: selector(block),
        },
    )
    .unwrap();
}
fn read(storage: &AgentStorage, block: &str) -> Vec<Value> {
    match execute_storage(
        storage,
        StorageOperation::ReadMessages {
            selectors: vec![selector(block)],
        },
    )
    .unwrap()
    {
        StorageValue::Messages(mut v) => {
            for row in &mut v {
                assert!(
                    row.as_object_mut()
                        .unwrap()
                        .remove("created_at_ms")
                        .unwrap()
                        .as_u64()
                        .unwrap()
                        > 0
                );
            }
            v
        }
        _ => panic!(),
    }
}
#[test]
fn persistent_reopen_retains_messages_and_create_only_opens() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("agent/db.sqlite");
    let settings = dir.path().join("agent/settings.toml");
    let message = json!({"type":"assistant","tool_calls":[{"id":"x","tool_name":"tool","arguments":"{}"}],"content":"你好","tag":{"label":"你好"}});
    {
        let storage = open_storage(&db, &settings, "model='initial'\n").unwrap();
        create(&storage, "conversation");
        replace(&storage, "conversation", vec![message.clone()]);
    }
    let storage = open_storage(&db, &settings, "model='different'\n").unwrap();
    create(&storage, "conversation");
    assert_eq!(read(&storage, "conversation"), vec![message]);
    assert!(!settings.exists());
    assert_eq!(config(&storage)["model"], "different");
}
fn config(s: &AgentStorage) -> Value {
    let StorageValue::Config(table) = execute_storage(s, StorageOperation::ReadConfig).unwrap()
    else {
        panic!()
    };
    json!(table)
}
#[test]
fn failed_settings_initialization_does_not_reset_database_on_retry() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let cfg = dir.path().join("cfg");
    assert!(open_storage(&db, &cfg, "broken=[").is_err());
    assert!(!db.exists());
    assert!(!cfg.exists());
    let storage = open_storage(&db, &cfg, "").unwrap();
    create(&storage, "saved");
}
#[test]
fn config_text_validates_bytes_and_revision_without_disclosing_content() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("setting.toml");
    let original = "# 私密\r\nx=1";
    let storage = open_storage(&dir.path().join("db"), &cfg, original).unwrap();
    let StorageValue::ConfigText { content, revision } =
        execute_storage(&storage, StorageOperation::ReadConfigText).unwrap()
    else {
        panic!()
    };
    assert_eq!(content, "x = 1\n");
    assert_eq!(revision.len(), 64);
    let update = |content| {
        execute_storage(
            &storage,
            StorageOperation::UpdateConfig {
                content,
                revision: revision.clone(),
            },
        )
    };
    let limit = format!("#{}", "密".repeat((1024 * 1024 - 1) / 3));
    let diagnostic = update("# header\nsecret = ] # private".into()).unwrap_err();
    assert_eq!(diagnostic.message, "invalid TOML at line 2, column 10");
    for bad in ["secret = 'private".into(), format!("{limit}!")] {
        let error = update(bad).unwrap_err();
        assert_eq!(error.kind, StorageErrorKind::ConfigInvalid);
        assert!(!error.message.contains("private"));
        assert_eq!(config(&storage), json!({"x":1}));
    }
    assert_eq!(update(limit).unwrap(), StorageValue::Unit);
    assert_eq!(config(&storage), json!({}));
    let error = update("x=2".into()).unwrap_err();
    assert_eq!(error.kind, StorageErrorKind::ConfigConflict);
    assert!(!cfg.exists());
}

#[test]
fn config_key_edits_preserve_siblings_and_repeated_delete_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("setting.toml");
    let original =
        "# header\r\nz= 'first'\r\n[a]\r\n# keep\r\nold=1\r\n'k'  =  2 # suffix\r\ni={ x=3, y=4 }";
    let storage = open_storage(&dir.path().join("db"), &cfg, original).unwrap();
    for path in ["a.k", "a.i.x"] {
        execute_storage(
            &storage,
            StorageOperation::SetConfig {
                path: path.into(),
                value: 9.into(),
            },
        )
        .unwrap();
    }
    let expected = json!({"z":"first","a":{"k":9,"i":{"x":9,"y":4}}});
    for path in ["a.old", "a.old", "missing.key"] {
        assert_eq!(
            execute_storage(
                &storage,
                StorageOperation::DeleteConfig { path: path.into() }
            )
            .unwrap(),
            StorageValue::Unit
        );
        assert_eq!(config(&storage), expected);
    }
}

#[test]
fn config_operations_ignore_files_preserve_failures_and_share_database_lock() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let cfg = dir.path().join("settings.toml");
    let a = open_storage(&db, &cfg, "scalar=1\n").unwrap();
    let b = open_storage(&db, &cfg, "scalar=1").unwrap();
    execute_storage(
        &a,
        StorageOperation::SetConfig {
            path: "driver.model.name".into(),
            value: "模型".into(),
        },
    )
    .unwrap();
    let before = config(&a);
    assert_eq!(
        execute_storage(
            &a,
            StorageOperation::SetConfig {
                path: "scalar.child".into(),
                value: 1.into()
            }
        )
        .unwrap_err()
        .kind,
        StorageErrorKind::ConfigTypeMismatch
    );
    assert_eq!(config(&a), before);
    for path in ["", "a..b", "a[0]", " trailing"] {
        assert_eq!(
            execute_storage(&a, StorageOperation::DeleteConfig { path: path.into() })
                .unwrap_err()
                .kind,
            StorageErrorKind::ConfigPathInvalid
        );
    }
    fs::write(&cfg, "external='current'\n").unwrap();
    assert_eq!(config(&b), before);
    execute_storage(
        &a,
        StorageOperation::DeleteConfig {
            path: "missing.child".into(),
        },
    )
    .unwrap();
    let workers: Vec<_> = (0..12)
        .map(|i| {
            let s = if i % 2 == 0 { a.clone() } else { b.clone() };
            std::thread::spawn(move || {
                execute_storage(
                    &s,
                    StorageOperation::SetConfig {
                        path: format!("values.k{i}"),
                        value: i.into(),
                    },
                )
                .unwrap()
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let StorageValue::Config(table) = execute_storage(&a, StorageOperation::ReadConfig).unwrap()
    else {
        panic!()
    };
    assert_eq!(table["values"].as_table().unwrap().len(), 12);
    execute_storage(
        &a,
        StorageOperation::DeleteConfig {
            path: "values.k0".into(),
        },
    )
    .unwrap();
    assert!(config(&b)["values"].get("k0").is_none());
}
#[test]
fn self_reference_sources_snapshot_range_and_sql_failure_preserve_messages() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let storage = open_storage(&db, &dir.path().join("cfg"), "").unwrap();
    create(&storage, "b");
    replace(&storage, "b", vec![message(json!(1)), message(json!(2))]);
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![
                MessageSource::Stored(selector("b")),
                MessageSource::Stored(selector("b")),
            ],
            target: selector("b"),
        },
    )
    .unwrap();
    let before = read(&storage, "b");
    assert_eq!(
        before,
        vec![
            message(json!(1)),
            message(json!(2)),
            message(json!(1)),
            message(json!(2))
        ]
    );
    for selection in [
        MessageSelection::Index(i64::MAX),
        MessageSelection::Index(i64::MIN),
        MessageSelection::Range(3, 2),
        MessageSelection::Range(-1, 2),
    ] {
        let mut target = selector("b");
        target.selection = selection;
        assert_eq!(
            execute_storage(
                &storage,
                StorageOperation::ReplaceMessages {
                    sources: vec![],
                    target
                }
            )
            .unwrap_err()
            .kind,
            StorageErrorKind::InvalidRange
        );
        assert_eq!(read(&storage, "b"), before);
    }
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReplaceMessages {
                sources: vec![
                    MessageSource::Literal(vec![message(json!(99))]),
                    MessageSource::Stored(selector("missing"))
                ],
                target: selector("b")
            }
        )
        .unwrap_err()
        .kind,
        StorageErrorKind::BlockMissing
    );
    let file = dir.path().join("snapshots/@.sqlite");
    Connection::open(file).unwrap().execute_batch("CREATE TRIGGER fail_update BEFORE DELETE ON block_1 BEGIN SELECT RAISE(ABORT,'failure'); END;").unwrap();
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReplaceMessages {
                sources: vec![],
                target: selector("b")
            }
        )
        .unwrap_err()
        .kind,
        StorageErrorKind::WriteFailed
    );
    assert_eq!(read(&storage, "b"), before);
}
#[test]
fn negative_indices_and_insertion_boundaries_have_explicit_semantics() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(&dir.path().join("db"), &dir.path().join("cfg"), "").unwrap();
    create(&storage, "b");
    replace(&storage, "b", vec![message(json!(1)), message(json!(2))]);
    let second = read_block_versioned(&storage, "b").unwrap().0[1].clone();
    let mut s = selector("b");
    s.selection = MessageSelection::Index(-1);
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages {
                selectors: vec![s.clone()]
            }
        )
        .unwrap(),
        StorageValue::Messages(vec![second.clone()])
    );
    execute_storage(
        &storage,
        StorageOperation::ReplaceMessages {
            sources: vec![MessageSource::Literal(vec![message(json!(3))])],
            target: s,
        },
    )
    .unwrap();
    assert_eq!(
        read(&storage, "b"),
        vec![message(json!(1)), message(json!(2)), message(json!(3))]
    );
    let mut s = selector("b");
    s.selection = MessageSelection::Range(-3, -1);
    assert_eq!(
        execute_storage(
            &storage,
            StorageOperation::ReadMessages { selectors: vec![s] }
        )
        .unwrap(),
        StorageValue::Messages(vec![
            second,
            read_block_versioned(&storage, "b").unwrap().0[2].clone()
        ])
    );
}
fn message(value: Value) -> Value {
    json!({"type":"user","content":value.to_string()})
}

#[test]
fn config_patch_pins_masks_merges_resets_and_survives_restore() {
    use StorageOperation::*;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.sqlite");
    let path = dir.path().join("setting.toml");
    let defaults = "tools.grep='b'\ntools.bash='a'\narray=[1,2]\nwrapper='d'";
    let s = open_storage(&db, &path, defaults).unwrap();
    snapshot_block(&s, None).unwrap();
    for (k, v) in [
        ("tools.bash", toml::Value::from("a")),
        ("array", toml::Value::Array(vec![9.into()])),
        ("xxapi", "c".into()),
    ] {
        execute_storage(
            &s,
            SetConfig {
                path: k.into(),
                value: v,
            },
        )
        .unwrap();
    }
    execute_storage(
        &s,
        DeleteConfig {
            path: "tools.grep".into(),
        },
    )
    .unwrap();
    restore_block(&s, 1).unwrap();
    assert_eq!(
        config(&s),
        json!({"tools":{"bash":"a"},"array":[9],"wrapper":"d","xxapi":"c"})
    );
    let StorageValue::ConfigText { revision, content } =
        execute_storage(&s, ReadConfigText).unwrap()
    else {
        panic!()
    };
    execute_storage(
        &s,
        UpdateConfig {
            content: content.replace("\"c\"", "\"x\""),
            revision,
        },
    )
    .unwrap();
    drop(s);
    let s = open_storage(
        &db,
        &path,
        "tools.grep='new'\ntools.bash='changed'\nwrapper='w'\ntools.new=true",
    )
    .unwrap();
    assert_eq!(
        config(&s),
        json!({"tools":{"bash":"a","new":true},"array":[9],"wrapper":"w","xxapi":"x"})
    );
    execute_storage(
        &s,
        ResetConfig {
            path: "tools.grep".into(),
        },
    )
    .unwrap();
    assert_eq!(config(&s)["tools"]["grep"], "new");
    assert!(!path.exists());
}

#[test]
fn full_edit_can_replace_a_masked_table_without_restoring_hidden_defaults() {
    use StorageOperation::*;
    let dir = tempfile::tempdir().unwrap();
    let s = open_storage(
        &dir.path().join("db"),
        &dir.path().join("setting.toml"),
        "tools.shell='local'",
    )
    .unwrap();
    execute_storage(
        &s,
        DeleteConfig {
            path: "tools".into(),
        },
    )
    .unwrap();
    let StorageValue::ConfigText { revision, .. } = execute_storage(&s, ReadConfigText).unwrap()
    else {
        panic!()
    };
    execute_storage(
        &s,
        UpdateConfig {
            content: "tools.read='file'".into(),
            revision,
        },
    )
    .unwrap();
    assert_eq!(config(&s), json!({"tools":{"read":"file"}}));
}
