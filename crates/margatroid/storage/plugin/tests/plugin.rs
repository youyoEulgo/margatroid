#[path = "../../../test_runtime.rs"]
mod test_runtime;
use sekaio::{Entity, Schedule};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use storage_core::*;
use test_runtime::TestApp;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

fn app() -> TestApp {
    let mut update = Schedule::new(sekaio_runtime_core::Update);
    update.add_system(storage_plugin::storage_system);
    TestApp::new(vec![update])
}
fn request(
    app: &TestApp,
    owner: Entity,
    operation: StorageOperation,
    cancel: CancellationToken,
) -> oneshot::Receiver<Result<StorageValue, StorageError>> {
    let (tx, rx) = oneshot::channel();
    app.world().emit_event(StorageRequest {
        owner,
        operation,
        cancel,
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    rx
}
fn wait(
    app: &mut TestApp,
    rx: &mut oneshot::Receiver<Result<StorageValue, StorageError>>,
) -> Result<StorageValue, StorageError> {
    app.tick();
    wait_without_tick(rx)
}
fn wait_without_tick(
    rx: &mut oneshot::Receiver<Result<StorageValue, StorageError>>,
) -> Result<StorageValue, StorageError> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match rx.try_recv() {
            Ok(result) => return result,
            Err(oneshot::error::TryRecvError::Closed) => panic!("reply lost"),
            Err(_) => {}
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}
#[test]
fn oneshot_worker_persists_and_cancel_after_commit_keeps_success() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let cfg = dir.path().join("cfg");
    let storage = open_storage(&db, &cfg, "").unwrap();
    let mut app = app();
    let owner = app.world_mut().spawn();
    app.world_mut().insert_component(owner, storage);
    let cancel = CancellationToken::new();
    let mut rx = request(
        &app,
        owner,
        StorageOperation::CreateBlock { name: "b".into() },
        cancel.clone(),
    );
    assert_eq!(wait(&mut app, &mut rx).unwrap(), StorageValue::Unit);
    cancel.cancel();
    drop(app);
    let reopened = open_storage(&db, &cfg, "").unwrap();
    assert_eq!(
        execute_storage(
            &reopened,
            StorageOperation::ReadMessages {
                selectors: vec![MessageSelector {
                    block: "b".into(),
                    selection: MessageSelection::All
                }]
            }
        )
        .unwrap(),
        StorageValue::Messages(vec![])
    );
}
#[test]
fn accepted_read_replies_without_another_tick_or_live_owner() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(&dir.path().join("db"), &dir.path().join("cfg"), "").unwrap();
    let mut app = app();
    let owner = app.world_mut().spawn();
    app.world_mut().insert_component(owner, storage);
    let mut rx = request(
        &app,
        owner,
        StorageOperation::ReadMessages { selectors: vec![] },
        CancellationToken::new(),
    );
    app.tick();
    app.world_mut().despawn(owner);
    assert_eq!(
        wait_without_tick(&mut rx).unwrap(),
        StorageValue::Messages(vec![])
    );
}
#[test]
fn generation_mismatch_and_cancelled_request_never_execute() {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(&dir.path().join("db"), &dir.path().join("cfg"), "").unwrap();
    let mut app = app();
    let old = app.world_mut().spawn();
    app.world_mut().despawn(old);
    let owner = app.world_mut().spawn();
    app.world_mut().insert_component(owner, storage.clone());
    let operation = StorageOperation::CreateBlock { name: "b".into() };
    let mut rx = request(&app, old, operation.clone(), CancellationToken::new());
    assert_eq!(
        wait(&mut app, &mut rx).unwrap_err().kind,
        StorageErrorKind::OwnerMissing
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let mut rx = request(&app, owner, operation, cancel);
    assert_eq!(
        wait(&mut app, &mut rx).unwrap_err().kind,
        StorageErrorKind::Cancelled
    );
}
#[test]
fn actual_write_errors_return_through_original_oneshot_without_another_tick() {
    let dir = tempfile::tempdir().unwrap();
    let storage =
        open_storage(&dir.path().join("db"), &dir.path().join("cfg"), "scalar=1").unwrap();
    let mut app = app();
    let owner = app.world_mut().spawn();
    app.world_mut().insert_component(owner, storage);
    let mut rx = request(
        &app,
        owner,
        StorageOperation::SetConfig {
            path: "scalar.child".into(),
            value: 1.into(),
        },
        CancellationToken::new(),
    );
    assert_eq!(
        wait(&mut app, &mut rx).unwrap_err().kind,
        StorageErrorKind::ConfigTypeMismatch
    );
}
#[test]
fn shutdown_waits_for_real_worker_join_and_delivers_committed_result() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let cfg = dir.path().join("cfg");
    let storage = open_storage(&db, &cfg, "").unwrap();
    // v12 writes configuration through the management connection, not cfg.
    // Hold that gate until shutdown is underway.
    let blocker = storage.clone();
    let (ready, locked) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        with_pages(&blocker, |_| {
            ready.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            std::thread::sleep(Duration::from_millis(50));
            Ok(())
        })
        .unwrap();
    });
    locked.recv_timeout(Duration::from_secs(3)).unwrap();
    let mut app = app();
    let owner = app.world_mut().spawn();
    app.world_mut().insert_component(owner, storage);
    let mut rx = request(
        &app,
        owner,
        StorageOperation::SetConfig {
            path: "saved".into(),
            value: true.into(),
        },
        CancellationToken::new(),
    );
    app.tick();
    let runtime = app
        .world()
        .get_resource::<sekaio_async_runtime_core::AsyncRuntimeHandle>()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while runtime.snapshot().active_tasks == 0 {
        assert!(Instant::now() < deadline, "request was not dispatched");
        std::thread::yield_now();
    }
    // Allow the dispatched future to submit its blocking worker.
    std::thread::sleep(Duration::from_millis(20));
    assert!(matches!(
        rx.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    app.begin_drain();
    assert!(!app.try_join().unwrap());
    let start = Instant::now();
    release.send(()).unwrap();
    while !app.try_join().unwrap() {
        assert!(Instant::now() < deadline, "executor did not drain");
        std::thread::yield_now();
    }
    drop(app);
    assert!(start.elapsed() >= Duration::from_millis(30));
    holder.join().unwrap();
    assert_eq!(rx.try_recv().unwrap().unwrap(), StorageValue::Unit);
    let storage = open_storage(&db, &cfg, "").unwrap();
    let StorageValue::Config(settings) =
        execute_storage(&storage, StorageOperation::ReadConfig).unwrap()
    else {
        panic!("expected config");
    };
    assert_eq!(settings["saved"].as_bool(), Some(true));
    assert!(!cfg.exists());
}
#[test]
fn update_listens_for_requests() {
    assert!(app().has_listener::<StorageRequest>());
}

#[test]
fn closed_executor_rejects_submission() {
    let mut app = app();
    app.begin_drain();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !app.try_join().unwrap() {
        assert!(Instant::now() < deadline, "executor did not close");
        std::thread::yield_now();
    }
    assert_submission_failure(app);
}

#[test]
fn missing_executor_reports_submission_failure_not_cancellation() {
    let mut app = app();
    app.world_mut()
        .remove_resource::<sekaio_async_runtime_core::AsyncRuntimeHandle>();
    assert_submission_failure(app);
}

#[test]
fn draining_executor_reports_submission_failure_not_cancellation() {
    let app = app();
    app.begin_drain();
    assert_submission_failure(app);
}

fn assert_submission_failure(mut app: TestApp) {
    let dir = tempfile::tempdir().unwrap();
    let storage = open_storage(&dir.path().join("db"), &dir.path().join("cfg"), "").unwrap();
    let owner = app.world_mut().spawn();
    app.world_mut().insert_component(owner, storage);
    let mut rx = request(
        &app,
        owner,
        StorageOperation::ReadMessages { selectors: vec![] },
        CancellationToken::new(),
    );
    app.tick();
    assert_eq!(
        rx.try_recv().unwrap().unwrap_err().kind,
        StorageErrorKind::WorkerFailed
    );
}
