use crate::*;

#[test]
fn busy_close_keeps_connection_for_retry_and_blocks_business_access() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    let settings = dir.path().join("setting.toml");
    let storage = open_storage(&path, &settings, "").unwrap();
    let clone = storage.clone();
    let mut statement = std::ptr::null_mut();
    {
        let guard = storage.database.shared.connection.lock().unwrap();
        let connection = guard.as_ref().unwrap();
        // A deliberately unfinalized SQLite statement makes sqlite3_close return BUSY.
        // It is confined to this test and finalized before retrying the same connection.
        let result = unsafe {
            rusqlite::ffi::sqlite3_prepare_v2(
                connection.handle(),
                c"SELECT 1".as_ptr(),
                -1,
                &mut statement,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(result, rusqlite::ffi::SQLITE_OK);
    }
    assert_eq!(close_storage(&storage).unwrap_err().kind, K::CloseFailed);
    assert!(storage.database.shared.connection.lock().unwrap().is_some());
    assert!(!clone.is_open());
    assert_eq!(
        execute_storage(&clone, StorageOperation::ReadConfig)
            .unwrap_err()
            .kind,
        K::Closed
    );
    assert_eq!(
        open_storage(&path, &settings, "").err().unwrap().kind,
        K::Closed
    );
    assert_eq!(
        unsafe { rusqlite::ffi::sqlite3_finalize(statement) },
        rusqlite::ffi::SQLITE_OK
    );
    close_storage(&clone).unwrap();
    assert!(storage.database.shared.connection.lock().unwrap().is_none());
    close_storage(&storage).unwrap();
}

#[test]
fn close_waits_for_active_management_gate_and_releases_pages() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(
        &dir.path().join("state.sqlite"),
        &dir.path().join("setting.toml"),
        "",
    )
    .unwrap();
    assert!(storage.database.shared.pages.lock().unwrap().is_some());
    let guard = storage.database.shared.connection.lock().unwrap();
    let closer = storage.clone();
    let (started, start) = std::sync::mpsc::channel();
    let (done, completion) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        started.send(()).unwrap();
        let result = close_storage(&closer);
        done.send(result).unwrap();
    });
    start.recv().unwrap();
    assert!(matches!(
        completion.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    drop(guard);
    completion.recv().unwrap().unwrap();
    worker.join().unwrap();
    assert!(storage.database.shared.pages.lock().unwrap().is_none());
    assert!(!storage.is_open());
}

#[test]
fn open_slot_serializes_one_path_without_blocking_other_databases() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("state.sqlite");
    let settings = dir.path().join("setting.toml");
    let slot = path_slot(&DATABASES, &path).unwrap();
    let held = slot.lock().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let stores = std::thread::scope(|scope| {
        let mut opens = vec![];
        for _ in 0..8 {
            opens.push(scope.spawn(|| open_storage(&path, &settings, "").unwrap()));
        }
        let other = dir.path().join("other");
        scope.spawn(move || {
            let db =
                open_storage(&other.join("state.sqlite"), &other.join("setting.toml"), "").unwrap();
            tx.send(db).unwrap();
        });
        let independent = rx.recv_timeout(Duration::from_secs(5));
        drop(held);
        let other = independent.expect("independent database blocked on another path");
        let stores: Vec<_> = opens.into_iter().map(|t| t.join().unwrap()).collect();
        assert!(!stores[0].same_database(&other));
        assert!(stores.iter().all(|s| s.same_database(&stores[0])));
        stores
    });
    drop(slot);
    let next = open_storage(&path, &settings, "").unwrap();
    assert!(next.same_database(&stores[0]));
    close_storage(&next).unwrap();
    let fresh = open_storage(&path, &settings, "").unwrap();
    assert!(!fresh.same_database(&next));
    assert!(fresh.is_open() && stores.iter().all(|s| !s.is_open()));
    drop(stores);
    drop(next);
    drop(fresh);
    path_slot(&DATABASES, &dir.path().join("new-key")).unwrap();
    assert!(!DATABASES.get().unwrap().lock().unwrap().contains_key(&path));
}

#[test]
fn failed_open_does_not_poison_or_publish_a_partial_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("state.sqlite");
    let settings = dir.path().join("setting.toml");
    let slot = path_slot(&DATABASES, &path).unwrap();
    let raw = Connection::open(&path).unwrap();
    raw.execute_batch("PRAGMA user_version=10").unwrap();
    assert_eq!(
        open_storage(&path, &settings, "").err().unwrap().kind,
        K::SchemaMismatch
    );
    assert!(slot.lock().unwrap().upgrade().is_none());
    drop(raw);
    std::fs::remove_file(&path).unwrap();
    let db = open_storage(&path, &settings, "").unwrap();
    assert!(Arc::ptr_eq(
        &slot.lock().unwrap().upgrade().unwrap(),
        &db.database.shared
    ));
}
