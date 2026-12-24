use storage_core::*;

fn query(before: Option<u64>, after: Option<u64>, limit: usize) -> RecordRange {
    RecordRange {
        before_sequence: before,
        after_sequence: after,
        limit,
    }
}
fn append_log(storage: &AgentStorage) {
    append_agent_log(
        storage,
        AgentLogRecord {
            created_at_ms: Some(0),
            level: AgentLogLevel::Info,
            source: AgentLogSource::Driver,
            stage: "test".into(),
            message: "new log".into(),
            details_json: None,
            context_json: None,
            origin: None,
            raw_error: None,
            traceback: None,
        },
    )
    .unwrap();
}
#[test]
fn ranges_stay_stable_after_appends() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(
        &dir.path().join("state.sqlite"),
        &dir.path().join("setting.toml"),
        "",
    )
    .unwrap();
    for _ in 0..5 {
        append_log(&storage);
    }
    let latest = read_agent_log_page(&storage, query(None, None, 2)).unwrap();
    assert_eq!(
        latest
            .records
            .iter()
            .map(|r| r.sequence)
            .collect::<Vec<_>>(),
        [4, 5]
    );
    assert_eq!(latest.next_before_sequence, Some(4));
    assert_eq!(latest.next_after_sequence, None);
    append_log(&storage);
    let older = read_agent_log_page(&storage, query(Some(4), None, 2)).unwrap();
    assert_eq!(
        older.records.iter().map(|r| r.sequence).collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(older.next_before_sequence, Some(2));
    assert_eq!(older.next_after_sequence, None);
    let range = read_agent_log_page(&storage, query(Some(5), Some(1), 2)).unwrap();
    assert_eq!(
        range.records.iter().map(|r| r.sequence).collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(range.next_after_sequence, Some(3));
    assert_eq!(range.next_before_sequence, None);
    assert!(range.records.iter().all(|r| r.record.message == "new log"));
    assert_eq!(read_record_watermarks(&storage).unwrap().agent_log, 6);
}

#[test]
fn ranges_validate_boundaries_and_empty_pages() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(
        &dir.path().join("state.sqlite"),
        &dir.path().join("setting.toml"),
        "",
    )
    .unwrap();
    for range in [
        query(None, None, 0),
        query(Some(3), Some(3), 1),
        query(Some(2), Some(3), 1),
        query(None, Some(u64::MAX), 1),
    ] {
        assert_eq!(
            read_agent_log_page(&storage, range).unwrap_err().kind,
            StorageErrorKind::InvalidRange
        );
    }
    let page = read_agent_log_page(&storage, query(Some(1), Some(0), 10)).unwrap();
    assert!(page.records.is_empty());
    assert_eq!(page.next_before_sequence, None);
    assert_eq!(page.next_after_sequence, None);
}

#[test]
fn record_change_watch_notifies_only_after_new_records_commit() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(
        &dir.path().join("state.sqlite"),
        &dir.path().join("setting.toml"),
        "",
    )
    .unwrap();
    let mut changes = subscribe_record_changes(&storage);
    assert!(!changes.has_changed().unwrap());
    append_log(&storage);
    assert!(changes.has_changed().unwrap());
    assert_eq!(changes.borrow_and_update().agent_log, 1);
    append_log(&storage);
    assert_eq!(changes.borrow_and_update().agent_log, 2);
    read_agent_log_page(&storage, query(None, None, 50)).unwrap();
    read_record_watermarks(&storage).unwrap();
    assert!(!changes.has_changed().unwrap());
    let mut invalid = read_agent_log_page(&storage, query(None, None, 1))
        .unwrap()
        .records
        .remove(0)
        .record;
    invalid.created_at_ms = Some(u64::MAX);
    assert!(append_agent_log(&storage, invalid).is_err());
    assert!(!changes.has_changed().unwrap());
    assert_eq!(read_record_watermarks(&storage).unwrap().agent_log, 2);
    append_log(&storage);
    assert_eq!(changes.borrow_and_update().agent_log, 3);
    let reopened = open_storage(
        &dir.path().join("state.sqlite"),
        &dir.path().join("setting.toml"),
        "",
    )
    .unwrap();
    assert!(storage.same_database(&reopened));
    append_log(&reopened);
    assert_eq!(changes.borrow_and_update().agent_log, 4);
}
