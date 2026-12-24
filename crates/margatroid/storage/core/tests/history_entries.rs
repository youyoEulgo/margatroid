use margatroid_message::TokenUsage;
use rusqlite::Connection;
use serde_json::json;
use storage_core::*;

fn open(dir: &std::path::Path) -> AgentStorage {
    open_storage(&dir.join("state.sqlite"), &dir.join("setting.toml"), "").unwrap()
}

fn record(text: &str) -> HistoryRecord {
    HistoryRecord {
        source: Some("client:margatroid/test:dev".into()),
        turn: Some("turn-1".into()),
        kind: "mcl".into(),
        content: "GET".into(),
        payload: json!({"text":text,"nested":[true, null, "中文"]}),
        created_at_ms: Some(0),
    }
}

fn append(
    storage: &AgentStorage,
    records: Vec<HistoryRecord>,
) -> Result<StorageValue, StorageError> {
    execute_storage(storage, StorageOperation::AppendHistory { records })
}

fn entries(storage: &AgentStorage) -> Vec<StoredHistoryRecord> {
    let StorageValue::HistoryEntries(entries) =
        execute_storage(storage, StorageOperation::ReadMclRecords).unwrap()
    else {
        panic!()
    };
    entries
}

fn usage(cache_hit_tokens: Option<u64>) -> TokenUsage {
    TokenUsage {
        input_tokens: 10,
        output_tokens: 3,
        cache_hit_tokens,
    }
}

#[test]
fn usage_counts_successes_not_pages_or_audit_and_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    let mut updates = subscribe_usage(&storage);
    let records = subscribe_record_changes(&storage);
    assert_eq!(token_usage(&storage), AgentTokenUsage::default());
    snapshot_block(&storage, None).unwrap();
    for hits in [None, Some(0), Some(7)] {
        record_usage(&storage, &usage(hits)).unwrap();
    }
    let expected = AgentTokenUsage {
        revision: 3,
        inference_count: 3,
        input_tokens: 30,
        output_tokens: 9,
        cache_hit_tokens: 7,
        cache_reported_input_tokens: 20,
    };
    assert!(!records.has_changed().unwrap());
    assert!(updates.has_changed().unwrap());
    assert_eq!(*updates.borrow_and_update(), expected);
    append(&storage, vec![record("GET x")]).unwrap();
    let seq = serde_json::from_value(json!([{"type":"assistant","content":"answer","usage":usage(Some(5))}])).unwrap();
    with_pages(&storage, |p| p.save(&seq)).unwrap();
    restore_block(&storage, 1).unwrap();
    assert_eq!(token_usage(&storage), expected);
    assert_eq!(entries(&storage).len(), 1);
    assert!(!updates.has_changed().unwrap());
    close_storage(&storage).unwrap();
    let reopened = open(dir.path());
    assert_eq!(token_usage(&reopened), expected);
    assert_eq!(*subscribe_usage(&reopened).borrow(), expected);
    let db = Connection::open(dir.path().join("state.sqlite")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM agent_usage", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn usage_serializes_concurrent_updates_and_saturates_u64_totals() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..5 {
                    record_usage(&storage, &usage(Some(1))).unwrap();
                }
            });
        }
    });
    assert_eq!(token_usage(&storage).input_tokens, 200);
    let large = TokenUsage {
        input_tokens: u64::MAX,
        ..usage(Some(u64::MAX))
    };
    record_usage(&storage, &large).unwrap();
    close_storage(&storage).unwrap();
    let total = token_usage(&open(dir.path()));
    assert_eq!(total.revision, 21);
    assert_eq!(total.inference_count, 21);
    assert_eq!(total.cache_hit_tokens, u64::MAX);
    assert_eq!(total.input_tokens, u64::MAX);
    assert_eq!(total.cache_reported_input_tokens, u64::MAX);
}

#[test]
fn rollback_never_publishes_or_retains_usage() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    record_usage(&storage, &usage(None)).unwrap();
    let expected = token_usage(&storage);
    let updates = subscribe_usage(&storage);
    let db = Connection::open(dir.path().join("state.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail AFTER UPDATE ON agent_usage BEGIN SELECT RAISE(ABORT,'fail'); END;",
    )
    .unwrap();
    assert_eq!(
        record_usage(&storage, &usage(Some(3))).unwrap_err().kind,
        StorageErrorKind::WriteFailed
    );
    assert!(!updates.has_changed().unwrap());
    assert_eq!(token_usage(&storage), expected);
    db.execute_batch("DROP TRIGGER fail").unwrap();
    close_storage(&storage).unwrap();
    assert_eq!(token_usage(&open(dir.path())), expected);
}

#[test]
fn audit_preserves_duplicates_metadata_and_real_sequences_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    let row = record("GET x");
    let mut timed = record("GET y");
    timed.created_at_ms = None;
    append(&storage, vec![row.clone(), row.clone(), timed]).unwrap();
    let saved = entries(&storage);
    assert_eq!(saved.len(), 3);
    assert_eq!(saved[0].record, row);
    assert_eq!(saved[1].record, row);
    assert!(saved[2].record.created_at_ms.unwrap() > 0);
    assert_eq!(
        saved.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        [1, 2, 3]
    );
    close_storage(&storage).unwrap();
    let reopened = open(dir.path());
    assert_eq!(entries(&reopened), saved);
    assert_eq!(subscribe_record_changes(&reopened).borrow().mcl, 3);
    assert_eq!(
        read_mcl_page(
            &reopened,
            RecordRange {
                before_sequence: None,
                after_sequence: None,
                limit: 10
            }
        )
        .unwrap()
        .records,
        saved
    );
}

#[test]
fn invalid_sources_payloads_kinds_and_sql_failures_rollback_whole_batch() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    let changes = subscribe_record_changes(&storage);
    let good = record("GET x");
    for bad in [
        HistoryRecord {
            kind: "message".into(),
            payload: json!({"type":"user","content":"x"}),
            ..good.clone()
        },
        HistoryRecord {
            kind: "other".into(),
            ..good.clone()
        },
        HistoryRecord {
            source: None,
            ..good.clone()
        },
        HistoryRecord {
            source: Some(String::new()),
            ..good.clone()
        },
        HistoryRecord {
            source: Some("bad\nsource".into()),
            ..good.clone()
        },
        HistoryRecord {
            payload: json!({"text":false}),
            ..good.clone()
        },
        HistoryRecord {
            created_at_ms: Some(u64::MAX),
            ..good.clone()
        },
    ] {
        assert_eq!(
            append(&storage, vec![good.clone(), bad]).unwrap_err().kind,
            StorageErrorKind::InvalidRecord
        );
    }
    let db = Connection::open(dir.path().join("state.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail AFTER INSERT ON mcl_records WHEN NEW.sequence=2 BEGIN SELECT RAISE(ABORT,'fail'); END;").unwrap();
    assert_eq!(
        append(&storage, vec![good.clone(), good.clone()])
            .unwrap_err()
            .kind,
        StorageErrorKind::WriteFailed
    );
    assert!(!changes.has_changed().unwrap());
    assert!(entries(&storage).is_empty());
    append(&storage, vec![good]).unwrap();
    assert_eq!(entries(&storage)[0].sequence, 1);
    db.execute_batch("UPDATE mcl_records SET payload='{}'")
        .unwrap();
    assert_eq!(
        execute_storage(&storage, StorageOperation::ReadMclRecords)
            .unwrap_err()
            .kind,
        StorageErrorKind::SchemaMismatch
    );
}
