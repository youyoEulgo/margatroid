use margatroid_message::TokenUsage;
use rusqlite::Connection;
use serde_json::json;
use storage_core::*;

fn open(dir: &std::path::Path) -> AgentStorage {
    open_storage(&dir.join("state.sqlite"), &dir.join("setting.toml"), "").unwrap()
}

fn usage(cache_hit_tokens: Option<u64>) -> TokenUsage {
    TokenUsage {
        input_tokens: 10,
        output_tokens: 3,
        cache_hit_tokens,
    }
}

#[test]
fn usage_counts_successes_not_pages_and_survives_reopen() {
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
    let seq = serde_json::from_value(
        json!([{"type":"assistant","content":"answer","usage":usage(Some(5))}]),
    )
    .unwrap();
    with_pages(&storage, |p| p.save(&seq)).unwrap();
    restore_block(&storage, 1).unwrap();
    assert_eq!(token_usage(&storage), expected);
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
fn inference_pages_and_usage_commit_together_but_rejected_pages_still_count() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open(dir.path());
    let db = Connection::open(dir.path().join("state.sqlite")).unwrap();
    let version = || {
        db.query_row("PRAGMA data_version", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let count = || {
        db.query_row("SELECT count(*) FROM pages", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let mut updates = subscribe_usage(&storage);
    let message = |content| {
        serde_json::from_value(
            json!([{"type":"assistant","content":content,"usage":usage(Some(2))}]),
        )
        .unwrap()
    };
    let before = version();
    let refs = save_with_usage(&storage, &message("ok"), &usage(Some(2))).unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(count(), 1);
    assert_eq!(version(), before + 1);
    assert_eq!(updates.borrow_and_update().revision, 1);
    assert_eq!(
        save_with_usage(&storage, &message(" "), &usage(None))
            .unwrap_err()
            .kind,
        StorageErrorKind::InvalidRecord
    );
    assert_eq!(updates.borrow_and_update().revision, 2);
    for (i, action) in ["FAIL", "ROLLBACK"].iter().enumerate() {
        db.execute_batch(&format!("CREATE TRIGGER reject_page AFTER INSERT ON pages BEGIN SELECT RAISE({action},'reject page'); END;")).unwrap();
        let failure = save_with_usage(&storage, &message("fails"), &usage(None)).unwrap_err();
        assert!(failure.message.contains("reject page"));
        assert_eq!(count(), 1);
        assert_eq!(updates.borrow_and_update().revision, 3 + i as u64);
        db.execute_batch("DROP TRIGGER reject_page").unwrap();
    }
    db.execute_batch("CREATE TRIGGER reject_usage AFTER UPDATE ON agent_usage BEGIN SELECT RAISE(ABORT,'reject usage'); END;").unwrap();
    assert!(save_with_usage(&storage, &message("reject"), &usage(None)).is_err());
    assert_eq!(count(), 1);
    assert!(!updates.has_changed().unwrap());
    db.execute_batch("DROP TRIGGER reject_usage").unwrap();
    close_storage(&storage).unwrap();
    let reopened = open(dir.path());
    let total = token_usage(&reopened);
    assert_eq!(
        (total.revision, total.input_tokens, total.cache_hit_tokens),
        (4, 40, 2)
    );
}
