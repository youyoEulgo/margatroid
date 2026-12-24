use rusqlite::Connection;
use storage_core::*;

#[test]
fn new_database_contains_only_v11_tables_and_reopens() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    drop(open_storage(&path, &directory.path().join("settings.toml"), "").unwrap());
    let db = Connection::open(&path).unwrap();
    let tables: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        tables,
        [
            "agent_data",
            "agent_logs",
            "agent_session",
            "agent_usage",
            "block_snapshots",
            "page_pool",
            "pages",
            "snapshot_intent"
        ]
    );
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM pragma_table_info('block_snapshots') WHERE name='fields_json'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0
    );
    let columns: Vec<String> = db
        .prepare("PRAGMA table_info(pages)")
        .unwrap()
        .query_map([], |r| r.get(1))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        columns,
        [
            "page_id",
            "role",
            "content",
            "data",
            "tool_call",
            "payload",
            "created_at_ms",
        ]
    );
    assert_eq!(SCHEMA_VERSION, 11);
    assert_eq!(
        db.query_row(
            "SELECT length(identity) FROM page_pool WHERE id=1",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        16
    );
    for values in [
        "'user',NULL,'{}'",
        "'user','text',NULL",
        "'','text','{}'",
        "NULL,'text','{}'",
        "'inject','text','{}'",
        "'error','text','{}'",
        "'tag','text','{}'",
        "'user','text','[]'",
    ] {
        assert!(db
            .execute(
                &format!("INSERT INTO pages(role,content,payload) VALUES({values})"),
                []
            )
            .is_err());
    }
    drop(db);
    drop(open_storage(&path, &directory.path().join("settings.toml"), "").unwrap());
}

#[test]
fn incompatible_database_is_rejected_without_migration_or_backup() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE unrelated(value TEXT);INSERT INTO unrelated VALUES('keep');")
        .unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        open_storage(&path, &directory.path().join("settings.toml"), "")
            .err()
            .unwrap()
            .kind,
        StorageErrorKind::SchemaMismatch
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[test]
fn old_three_table_database_is_rejected_without_alter_or_backup() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE agent_messages(sequence INTEGER PRIMARY KEY,turn TEXT,type TEXT NOT NULL CHECK(length(type)>0),content TEXT NOT NULL,payload TEXT NOT NULL,created_at_ms INTEGER NOT NULL CHECK(created_at_ms>=0));CREATE TABLE mcl_records(sequence INTEGER PRIMARY KEY,source TEXT NOT NULL CHECK(length(source)>0),turn TEXT,content TEXT NOT NULL,payload TEXT NOT NULL,created_at_ms INTEGER NOT NULL CHECK(created_at_ms>=0));CREATE TABLE blocks(name TEXT PRIMARY KEY NOT NULL CHECK(length(name)>0),fields_json TEXT NOT NULL CHECK(json_valid(fields_json) AND json_type(fields_json)='object'));INSERT INTO blocks VALUES('keep','{}');PRAGMA user_version=2;").unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    let error = open_storage(&path, &directory.path().join("settings.toml"), "")
        .err()
        .unwrap();
    assert_eq!(error.kind, StorageErrorKind::SchemaMismatch);
    assert!(error.message.contains("version 11"));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[test]
fn changed_agent_log_columns_or_constraints_are_rejected_without_rewriting() {
    for mutation in [
        "ALTER TABLE agent_logs ADD COLUMN unexpected TEXT",
        "DROP TABLE agent_logs;CREATE TABLE agent_logs(sequence INTEGER PRIMARY KEY,created_at_ms INTEGER NOT NULL,level TEXT NOT NULL,source TEXT NOT NULL,stage TEXT NOT NULL,message TEXT NOT NULL,details_json TEXT,context_json TEXT,origin TEXT,raw_error TEXT,traceback TEXT)",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        let settings = directory.path().join("settings.toml");
        drop(open_storage(&path, &settings, "").unwrap());
        let db = Connection::open(&path).unwrap();
        db.execute_batch(mutation).unwrap();
        drop(db);
        let before = std::fs::read(&path).unwrap();
        assert_eq!(open_storage(&path, &settings, "").err().unwrap().kind, StorageErrorKind::SchemaMismatch);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 3);
    }
}

#[test]
fn unsupported_schema_version_is_rejected_without_rewriting() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    drop(open_storage(&path, &directory.path().join("settings.toml"), "").unwrap());
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA user_version=1;").unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        open_storage(&path, &directory.path().join("settings.toml"), "")
            .err()
            .unwrap()
            .kind,
        StorageErrorKind::SchemaMismatch
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn version_three_json_block_database_is_rejected_unchanged() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    let settings = directory.path().join("settings.toml");
    drop(open_storage(&path, &settings, "").unwrap());
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE block_snapshots;CREATE TABLE blocks(name TEXT PRIMARY KEY NOT NULL,fields_json TEXT NOT NULL);INSERT INTO blocks VALUES('session','{\"conversation\":[]}');PRAGMA user_version=3;").unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        open_storage(&path, &settings, "").err().unwrap().kind,
        StorageErrorKind::SchemaMismatch
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!directory.path().join("state.sqlite.blocks").exists());
}

#[test]
fn version_five_database_is_rejected_without_migration() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    let settings = directory.path().join("setting.toml");
    drop(open_storage(&path, &settings, "").unwrap());
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE agent_session;PRAGMA user_version=5;")
        .unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        open_storage(&path, &settings, "").err().unwrap().kind,
        StorageErrorKind::SchemaMismatch
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 3);
}

#[test]
fn old_versions_or_legacy_block_mapping_is_rejected_without_migration() {
    for mutation in [
        "PRAGMA user_version=6",
        "PRAGMA user_version=7",
        "PRAGMA user_version=8",
        "PRAGMA user_version=9",
        "PRAGMA user_version=10",
        "CREATE TABLE mcl_records(sequence INTEGER PRIMARY KEY)",
        "DROP TABLE agent_data;PRAGMA user_version=8",
        "DROP TABLE agent_data",
        "ALTER TABLE agent_data ADD COLUMN unexpected TEXT",
        "DELETE FROM agent_usage",
        "UPDATE agent_usage SET totals='{}'",
        "DELETE FROM page_pool",
        "CREATE TABLE agent_messages(sequence INTEGER PRIMARY KEY)",
        "ALTER TABLE block_snapshots ADD COLUMN fields_json TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(fields_json) AND json_type(fields_json)='object')",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        let settings = directory.path().join("setting.toml");
        drop(open_storage(&path, &settings, "").unwrap());
        Connection::open(&path).unwrap().execute_batch(mutation).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert_eq!(
            open_storage(&path, &settings, "").err().unwrap().kind,
            StorageErrorKind::SchemaMismatch
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 3);
    }
}

#[test]
fn session_state_survives_close_reopen_and_preserves_opaque_extension() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    let settings = directory.path().join("setting.toml");
    let storage = open_storage(&path, &settings, "").unwrap();
    let initial = read_session_state(&storage).unwrap();
    assert_eq!(initial.identity.len(), 64);
    assert!(initial.identity.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(initial.extension, None);
    let other = open_storage(&directory.path().join("other/state.sqlite"), &settings, "").unwrap();
    assert_ne!(
        initial.identity,
        read_session_state(&other).unwrap().identity
    );
    let mut changes = subscribe_record_changes(&storage);
    let baseline = *changes.borrow_and_update();
    // Storage does not parse, normalize or otherwise interpret this envelope.
    let extension =
        "  {\"source\":\"provider/api/model\",\"value\":{\"session\":\"你好\"}}\n\0opaque";
    write_session_extension(&storage, Some(extension)).unwrap();
    let saved = AgentSessionState {
        identity: initial.identity.clone(),
        extension: Some(extension.into()),
    };
    assert_eq!(read_session_state(&storage).unwrap(), saved);
    let shared = open_storage(&path, &settings, "").unwrap();
    assert_eq!(read_session_state(&shared).unwrap(), saved);
    close_storage(&storage).unwrap();
    assert_eq!(
        read_session_state(&shared).unwrap_err().kind,
        StorageErrorKind::Closed
    );
    assert_eq!(
        write_session_extension(&shared, None).unwrap_err().kind,
        StorageErrorKind::Closed
    );
    let reopened = open_storage(&path, &settings, "").unwrap();
    assert_eq!(read_session_state(&reopened).unwrap(), saved);
    write_session_extension(&reopened, Some("")).unwrap();
    assert_eq!(
        read_session_state(&reopened).unwrap().extension.as_deref(),
        Some("")
    );
    write_session_extension(&reopened, None).unwrap();
    assert_eq!(read_session_state(&reopened).unwrap(), initial);
    assert_eq!(read_record_watermarks(&reopened).unwrap(), baseline);
    assert!(!changes.has_changed().unwrap());
    close_storage(&reopened).unwrap();
    assert_eq!(
        read_session_state(&open_storage(&path, &settings, "").unwrap()).unwrap(),
        initial
    );
}

#[test]
fn session_write_failure_rolls_back_and_noop_does_not_write() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.sqlite");
    let storage = open_storage(&path, &directory.path().join("setting.toml"), "").unwrap();
    write_session_extension(&storage, Some("original")).unwrap();
    let original = read_session_state(&storage).unwrap();
    let mut changes = subscribe_record_changes(&storage);
    changes.borrow_and_update();
    let external = Connection::open(&path).unwrap();
    external.execute_batch("CREATE TRIGGER fail_session BEFORE UPDATE ON agent_session BEGIN SELECT RAISE(ABORT,'injected'); END;").unwrap();
    write_session_extension(&storage, Some("original")).unwrap();
    assert_eq!(
        write_session_extension(&storage, Some("changed"))
            .unwrap_err()
            .kind,
        StorageErrorKind::WriteFailed
    );
    assert_eq!(read_session_state(&storage).unwrap(), original);
    assert!(!changes.has_changed().unwrap());
    external.execute_batch("DROP TRIGGER fail_session").unwrap();
    write_session_extension(&storage, None).unwrap();
    assert_eq!(
        read_session_state(&storage).unwrap(),
        AgentSessionState {
            extension: None,
            ..original
        }
    );
}

#[test]
fn invalid_session_row_is_rejected_on_read_write_and_open_without_repair() {
    for mutation in [
        "DELETE FROM agent_session",
        "UPDATE agent_session SET id=2",
        "UPDATE agent_session SET identity=''",
        "UPDATE agent_session SET identity=x'ff'",
        "UPDATE agent_session SET extension=x'ff'",
        "INSERT INTO agent_session VALUES(2,'extra',NULL)",
        "ALTER TABLE agent_session ADD COLUMN unexpected TEXT",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("state.sqlite");
        let settings = directory.path().join("setting.toml");
        let storage = open_storage(&path, &settings, "").unwrap();
        let external = Connection::open(&path).unwrap();
        external
            .execute_batch("PRAGMA ignore_check_constraints=ON")
            .unwrap();
        external.execute_batch(mutation).unwrap();
        drop(external);
        let before = std::fs::read(&path).unwrap();
        if !mutation.starts_with("ALTER") {
            assert_eq!(
                read_session_state(&storage).unwrap_err().kind,
                StorageErrorKind::SchemaMismatch,
                "{mutation}"
            );
            assert_eq!(
                write_session_extension(&storage, Some("replacement"))
                    .unwrap_err()
                    .kind,
                StorageErrorKind::SchemaMismatch,
                "{mutation}"
            );
            assert_eq!(
                open_storage(&path, &settings, "").err().unwrap().kind,
                StorageErrorKind::SchemaMismatch,
                "{mutation}"
            );
        }
        close_storage(&storage).unwrap();
        assert_eq!(
            open_storage(&path, &settings, "").err().unwrap().kind,
            StorageErrorKind::SchemaMismatch,
            "{mutation}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before, "{mutation}");
    }
}

#[test]
fn shared_open_rejects_v8_and_agent_data_constraints_hold() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    let settings = dir.path().join("setting.toml");
    let storage = open_storage(&path, &settings, "").unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO agent_data(key,value) VALUES('a','null')").unwrap();
    assert_eq!(get_agent_data(&storage, "a", false).unwrap(), Some(serde_json::Value::Null));
    assert_eq!(get_agent_data(&storage, "a", true).unwrap(), None);
    for values in [
        "NULL,'1','private'",
        "'a','1','workspace'",
        "'b',NULL,'private'",
        "'b','bad','private'",
        "'b','1',NULL",
        "'b','1','public'",
    ] {
        assert!(db.execute(&format!("INSERT INTO agent_data VALUES({values})"), []).is_err());
    }
    db.execute_batch("PRAGMA user_version=8").unwrap();
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        open_storage(&path, &settings, "").err().unwrap().kind,
        StorageErrorKind::SchemaMismatch
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn agent_data_visibility_persistence_and_snapshot_independence() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    let settings = dir.path().join("setting.toml");
    let storage = open_storage(&path, &settings, "").unwrap();
    let changes = subscribe_record_changes(&storage);
    let usage = subscribe_usage(&storage);
    let value = json!({"内容": [true, 42, null]});
    set_agent_data(&storage, vec![
        ("z".into(), value.clone(), false),
        ("a".into(), json!(null), true),
    ]).unwrap();
    assert_eq!(list_agent_data(&storage, false).unwrap(), ["a", "z"]);
    assert_eq!(list_agent_data(&storage, true).unwrap(), ["a"]);
    assert_eq!(get_agent_data(&storage, "z", false).unwrap(), Some(value));
    assert_eq!(get_agent_data(&storage, "z", true).unwrap(), None);
    assert_eq!(get_agent_data(&storage, "missing", true).unwrap(), None);
    assert_eq!(get_agent_data(&storage, "a", true).unwrap(), Some(json!(null)));
    snapshot_block(&storage, None).unwrap();
    set_agent_data(&storage, vec![
        ("z".into(), json!(1), true),
        ("a".into(), json!(2), false),
    ]).unwrap();
    restore_block(&storage, 1).unwrap();
    assert_eq!(list_agent_data(&storage, true).unwrap(), ["z"]);
    assert_eq!(get_agent_data(&storage, "a", true).unwrap(), None);
    delete_agent_data(&storage, "a").unwrap();
    delete_agent_data(&storage, "a").unwrap();
    assert!(!changes.has_changed().unwrap());
    assert!(!usage.has_changed().unwrap());
    close_storage(&storage).unwrap();
    assert_eq!(list_agent_data(&storage, false).unwrap_err().kind, StorageErrorKind::Closed);
    let reopened = open_storage(&path, &settings, "").unwrap();
    assert_eq!(list_agent_data(&reopened, false).unwrap(), ["z"]);
    assert_eq!(get_agent_data(&reopened, "z", true).unwrap(), Some(json!(1)));
}

#[test]
fn agent_data_limits_duplicates_and_sql_failure_preserve_existing_rows() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    let storage = open_storage(&path, &dir.path().join("setting.toml"), "").unwrap();
    let invalid = StorageErrorKind::InvalidRequest;
    let key = "é".repeat(64);
    let value = json!("\n".repeat(32767)); // Escapes plus quotes: 65536 bytes.
    set_agent_data(&storage, vec![(key.clone(), value.clone(), false)]).unwrap();
    let first = (key.clone(), json!(0), true);
    for bad in ["", " \u{3000}", "a\0b", "a\n", "x\u{85}", &format!("{key}a")] {
        assert_eq!(get_agent_data(&storage, bad, false).unwrap_err().kind, invalid);
        assert_eq!(delete_agent_data(&storage, bad).unwrap_err().kind, invalid);
        let batch = vec![first.clone(), (bad.into(), json!(1), true)];
        assert_eq!(set_agent_data(&storage, batch).unwrap_err().kind, invalid);
    }
    for second in [
        (key.clone(), json!(1), false),
        ("large".into(), json!("x".repeat(65535)), false),
    ] {
        assert_eq!(set_agent_data(&storage, vec![first.clone(), second]).unwrap_err().kind, invalid);
    }
    let batch = |n| (0..n).map(|i| (i.to_string(), json!(i), true)).collect();
    assert_eq!(set_agent_data(&storage, batch(65)).unwrap_err().kind, invalid);
    Connection::open(&path).unwrap().execute_batch(
        "CREATE TRIGGER fail_data BEFORE INSERT ON agent_data WHEN NEW.key='fail'
         BEGIN SELECT RAISE(ABORT,'injected'); END;",
    ).unwrap();
    let batch_with_failure = vec![first, ("fail".into(), json!(2), false)];
    assert_eq!(set_agent_data(&storage, batch_with_failure).unwrap_err().kind, StorageErrorKind::WriteFailed);
    assert_eq!(get_agent_data(&storage, &key, false).unwrap(), Some(value));
    assert!(list_agent_data(&storage, true).unwrap().is_empty());
    set_agent_data(&storage, batch(64)).unwrap();
    assert_eq!(list_agent_data(&storage, true).unwrap().len(), 64);
}
