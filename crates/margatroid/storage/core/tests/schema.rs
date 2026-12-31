use rusqlite::Connection;
use storage_core::*;

#[test]
fn new_database_contains_only_v12_tables_and_reopens() {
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
            "agent_config",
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
    assert_eq!(SCHEMA_VERSION, 12);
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
    assert!(error.message.contains("version 12"));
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
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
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
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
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
        "DROP TABLE agent_config;PRAGMA user_version=8",
        "DROP TABLE agent_config",
        "ALTER TABLE agent_config ADD COLUMN unexpected TEXT",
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
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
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
fn shared_open_rejects_v8_and_agent_config_constraints_hold() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    let settings = dir.path().join("setting.toml");
    let storage = open_storage(&path, &settings, "").unwrap();
    let db = Connection::open(&path).unwrap();
    assert!(storage.is_open());
    for patch in ["bad", "null", "[]", "1"] {
        assert!(db
            .execute("UPDATE agent_config SET patch=?1", [patch])
            .is_err());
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
fn preflight_rejects_existing_empty_and_mismatched_files_before_any_writes() {
    for version in [None, Some(0), Some(11), Some(12), Some(13)] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("state.sqlite");
        if let Some(version) = version {
            let db = Connection::open(&path).unwrap();
            db.pragma_update(None, "user_version", version).unwrap();
        } else {
            std::fs::File::create(&path).unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        let settings = root.join("missing/setting.toml");
        assert_eq!(
            open_storage(&path, &settings, "").err().unwrap().kind,
            StorageErrorKind::SchemaMismatch
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
    }
}

#[test]
fn mismatched_version_does_not_recover_or_delete_a_journal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("state.sqlite");
    let journal = root.join("state.sqlite-journal");
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 13)
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    let contents = [1u8; 1024];
    std::fs::write(&journal, contents).unwrap();
    assert_eq!(
        open_storage(&path, &root.join("missing/setting.toml"), "[")
            .err()
            .unwrap()
            .kind,
        StorageErrorKind::SchemaMismatch
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(std::fs::read(&journal).unwrap(), contents);
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 2);
}
