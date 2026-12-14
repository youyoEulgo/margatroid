use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use app_runtime_plugin::RuntimePlugin;
use async_runtime_plugin::AsyncRuntimePlugin;
use core_plugin::{App, Entity};
use sandbox_resource_core::{
    ImportSandbox, SandboxResourceError, SandboxResourceErrorKind as Kind, Sandboxes,
};
use sandbox_resource_plugin::SandboxResourcePlugin;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "margatroid-sandbox-plugin-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn entry(&self, name: &str) -> PathBuf {
        let directory = self.0.join(name);
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("main.sh"), "#!/bin/sh\nexec \"$@\"\n").unwrap();
        directory.join("main.sh")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if self.0.parent() == Some(std::env::temp_dir().as_path())
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("margatroid-sandbox-plugin-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

fn app() -> App {
    let mut app = App::new();
    app.world_mut()
        .insert_resource(sandbox_resource_core::SandboxObserverFactory::new(|_| {
            (Arc::new(|_| {}), Arc::new(|_| {}))
        }));
    app.world_mut()
        .insert_resource(sandbox_resource_core::SandboxObserverFactory::new(|_| {
            (Arc::new(|_| {}), Arc::new(|_| {}))
        }));
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(AsyncRuntimePlugin)
        .add_plugin(SandboxResourcePlugin::default());
    app
}

fn import_request(
    owner: Entity,
    alias: &str,
    path: PathBuf,
) -> (
    ImportSandbox,
    oneshot::Receiver<Result<(), SandboxResourceError>>,
) {
    let (sender, receiver) = oneshot::channel();
    (
        ImportSandbox {
            owner,
            alias: alias.into(),
            path,
            cancel: CancellationToken::new(),
            reply: Arc::new(Mutex::new(Some(sender))),
        },
        receiver,
    )
}

fn finish(
    app: &mut App,
    receiver: &mut oneshot::Receiver<Result<(), SandboxResourceError>>,
) -> Result<(), SandboxResourceError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.tick();
        match receiver.try_recv() {
            Ok(result) => return result,
            Err(oneshot::error::TryRecvError::Empty) => {}
            Err(error) => panic!("reply disconnected: {error}"),
        }
        assert!(Instant::now() < deadline, "import reply timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn await_validation(app: &App) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.world().event_snapshot().normal_event_count == 0 {
        assert!(Instant::now() < deadline, "validation timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn publishes_only_canonical_path_and_same_alias_can_be_replaced() {
    let fixture = Fixture::new();
    let first = fixture.entry("first");
    let second = fixture.entry("second");
    let mut app = app();
    let owner = app.world_mut().spawn();
    let mut collection = Sandboxes::new(crate::test_probe());
    collection.insert("other".into(), PathBuf::from("/unopened/other"));
    app.world_mut().insert_component(owner, collection);
    for path in [&first, &second] {
        let (request, mut reply) = import_request(owner, "sample", path.clone());
        app.world().emit_event(request);
        finish(&mut app, &mut reply).unwrap();
        assert_eq!(
            app.world()
                .get_component::<Sandboxes>(owner)
                .unwrap()
                .get("sample"),
            Some(path.canonicalize().unwrap().as_path())
        );
        assert_eq!(
            app.world()
                .get_component::<Sandboxes>(owner)
                .unwrap()
                .get("other"),
            Some(std::path::Path::new("/unopened/other"))
        );
    }
}

#[test]
fn failed_validation_preserves_existing_alias_and_reports_actual_path() {
    let fixture = Fixture::new();
    let first = fixture.entry("first");
    let broken = fixture.entry("broken");
    fs::write(&broken, "  ").unwrap();
    let mut app = app();
    let owner = app.world_mut().spawn();
    let mut collection = Sandboxes::new(crate::test_probe());
    collection.insert("sample".into(), first.clone());
    app.world_mut().insert_component(owner, collection);
    let (request, mut reply) = import_request(owner, "sample", broken);
    app.world().emit_event(request);
    let error = finish(&mut app, &mut reply).unwrap_err();
    assert_eq!(error.kind, Kind::InvalidDefinition);
    assert!(error.path.is_some());
    assert_eq!(
        app.world()
            .get_component::<Sandboxes>(owner)
            .unwrap()
            .get("sample"),
        Some(first.as_path())
    );
}

#[test]
fn cancellation_after_validation_prevents_publication_and_preserves_old_path() {
    let fixture = Fixture::new();
    let old = fixture.entry("old");
    let new = fixture.entry("new");
    let mut app = app();
    let owner = app.world_mut().spawn();
    let mut collection = Sandboxes::new(crate::test_probe());
    collection.insert("sample".into(), old.clone());
    app.world_mut().insert_component(owner, collection);
    let (request, mut reply) = import_request(owner, "sample", new);
    let cancel = request.cancel.clone();
    app.world().emit_event(request);
    app.tick();
    await_validation(&app);
    assert!(matches!(
        reply.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    cancel.cancel();
    assert_eq!(
        finish(&mut app, &mut reply).unwrap_err().kind,
        Kind::Cancelled
    );
    assert_eq!(
        app.world()
            .get_component::<Sandboxes>(owner)
            .unwrap()
            .get("sample"),
        Some(old.as_path())
    );
}

#[test]
fn completed_validation_cannot_write_into_reused_entity_index() {
    let fixture = Fixture::new();
    let path = fixture.entry("sample");
    let mut app = app();
    let owner = app.world_mut().spawn();
    let (request, mut reply) = import_request(owner, "sample", path);
    app.world().emit_event(request);
    app.tick();
    await_validation(&app);
    app.world_mut().despawn(owner);
    let replacement = app.world_mut().spawn();
    assert_eq!(owner.index(), replacement.index());
    assert_ne!(owner.generation(), replacement.generation());
    assert_eq!(
        finish(&mut app, &mut reply).unwrap_err().kind,
        Kind::OwnerMissing
    );
    assert!(!app.world().contains_component::<Sandboxes>(replacement));
}

#[test]
fn validates_owner_alias_and_precancelled_requests_before_worker_submission() {
    let mut app = app();
    let owner = app.world_mut().spawn();
    for alias in ["", "1sample", "a.b", "a/b", "a b", "中文"] {
        let (request, mut reply) = import_request(owner, alias, PathBuf::from("/missing"));
        app.world().emit_event(request);
        assert_eq!(
            finish(&mut app, &mut reply).unwrap_err().kind,
            Kind::InvalidAlias
        );
    }
    let (request, mut reply) = import_request(owner, "valid", PathBuf::from("/missing"));
    request.cancel.cancel();
    app.world().emit_event(request);
    assert_eq!(
        finish(&mut app, &mut reply).unwrap_err().kind,
        Kind::Cancelled
    );
    app.world_mut().despawn(owner);
    let (request, mut reply) = import_request(owner, "valid", PathBuf::from("/missing"));
    app.world().emit_event(request);
    assert_eq!(
        finish(&mut app, &mut reply).unwrap_err().kind,
        Kind::OwnerMissing
    );
}

#[test]
fn duplicated_requests_claim_the_original_reply_only_once() {
    let fixture = Fixture::new();
    let path = fixture.entry("sample");
    let mut app = app();
    let owner = app.world_mut().spawn();
    let (request, mut reply) = import_request(owner, "_sample-2", path);
    let retained = request.reply.clone();
    app.world().emit_event(request.clone());
    app.world().emit_event(request);
    finish(&mut app, &mut reply).unwrap();
    assert!(retained.lock().unwrap().is_none());
    assert_eq!(
        app.world()
            .get_component::<Sandboxes>(owner)
            .unwrap()
            .iter()
            .count(),
        1
    );
}

#[test]
fn invalid_paths_do_not_create_collections() {
    let fixture = Fixture::new();
    let mut app = app();
    let owner = app.world_mut().spawn();
    for path in [
        PathBuf::from("relative/main.sh"),
        fixture.0.join("missing"),
        fixture.0.clone(),
    ] {
        let (request, mut reply) = import_request(owner, "sample", path);
        app.world().emit_event(request);
        assert!(finish(&mut app, &mut reply).is_err());
        assert!(!app.world().contains_component::<Sandboxes>(owner));
    }
}

#[test]
#[should_panic(expected = "AsyncRuntimePlugin is required")]
fn installation_requires_async_runtime() {
    let mut app = App::new();
    app.world_mut()
        .insert_resource(sandbox_resource_core::SandboxObserverFactory::new(|_| {
            (Arc::new(|_| {}), Arc::new(|_| {}))
        }));
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(SandboxResourcePlugin::default());
}

#[test]
#[should_panic(expected = "already installed")]
fn duplicate_installation_is_rejected() {
    let mut app = app();
    app.add_plugin(SandboxResourcePlugin::default());
}

#[test]
fn configured_budget_is_enforced_on_the_configured_schedule() {
    let fixture = Fixture::new();
    let path = fixture.entry("sample");
    let mut app = App::new();
    app.world_mut()
        .insert_resource(sandbox_resource_core::SandboxObserverFactory::new(|_| {
            (Arc::new(|_| {}), Arc::new(|_| {}))
        }));
    let limits = sandbox_resource_core::SandboxReadLimits { script_bytes: 1 };
    app.add_plugin(RuntimePlugin::default())
        .add_plugin(AsyncRuntimePlugin);
    app.add_plugin(
        SandboxResourcePlugin::new()
            .with_schedule(RuntimePlugin::POST_UPDATE)
            .with_limits(limits),
    );
    let owner = app.world_mut().spawn();
    let (request, mut reply) = import_request(owner, "sample", path);
    app.world().emit_event(request);
    assert_eq!(
        finish(&mut app, &mut reply).unwrap_err().kind,
        Kind::TooLarge
    );
    assert!(!app.world().contains_component::<Sandboxes>(owner));
}

#[cfg(unix)]
#[test]
fn canonicalizes_a_real_entry_symlink_before_publication() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new();
    let entry = fixture.entry("sample");
    let link = fixture.0.join("entry-link");
    symlink(&entry, &link).unwrap();
    let mut app = app();
    let owner = app.world_mut().spawn();
    let (request, mut reply) = import_request(owner, "sample", link);
    app.world().emit_event(request);
    finish(&mut app, &mut reply).unwrap();
    assert_eq!(
        app.world()
            .get_component::<Sandboxes>(owner)
            .unwrap()
            .get("sample"),
        Some(entry.canonicalize().unwrap().as_path())
    );
}

fn test_probe() -> sandbox_resource_core::SandboxChanged {
    Arc::new(|_| {})
}

#[test]
fn shutdown_before_publication_completes_the_original_reply() {
    let mut app = app();
    let owner = app.world_mut().spawn();
    let (request, mut reply) = import_request(owner, "sample", PathBuf::from("/unopened/entry"));
    app.world().emit_event(request);
    app.tick();
    await_validation(&app);
    assert!(matches!(
        reply.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    drop(app);
    assert_eq!(
        reply.try_recv().unwrap().unwrap_err().kind,
        Kind::WorkerFailed
    );
}

#[test]
fn missing_executor_completes_the_original_reply() {
    let mut app = app();
    app.world_mut()
        .remove_resource::<async_runtime_plugin::AsyncRuntimeHandle>();
    assert_submission_failure(app);
}

#[test]
fn draining_executor_completes_the_original_reply() {
    let mut app = app();
    app.world_mut()
        .get_resource_mut::<async_runtime_plugin::AsyncRuntimeHandle>()
        .unwrap()
        .begin_drain();
    assert_submission_failure(app);
}

fn assert_submission_failure(mut app: App) {
    let owner = app.world_mut().spawn();
    let path = PathBuf::from("/unopened/entry");
    let (request, mut reply) = import_request(owner, "sample", path.clone());
    app.world().emit_event(request);
    app.tick();
    let error = reply.try_recv().unwrap().unwrap_err();
    assert_eq!(error.kind, Kind::WorkerFailed);
    assert_eq!(error.path, Some(path));
}
