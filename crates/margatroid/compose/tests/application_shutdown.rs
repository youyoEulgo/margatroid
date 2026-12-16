#![allow(dead_code, unused_imports)]
use address::{Address, WorldAddressExt};
use agent_core::{Agent, AgentHandle, AgentState, StartAgent, StopAgent, WorldAgentExt};
use compose::{ApplicationOptions, build_app};
use core_plugin::{App, Entity};
use mcl_core::{MclCommand, MclInstruction, MclValue};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use storage_core::AgentStorage;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tool_core::{
    TaskFinish, ToolError, ToolErrorKind, ToolExecuteResponse, ToolExecutionLimits, ToolTaskHandle,
    ToolTasks,
};
use workspace_core::{
    CreateWorkspace, Workspace, WorkspaceAgent, WorkspaceDatabase, WorkspaceState,
};

fn runner() -> PathBuf {
    let path = std::env::var_os("MARGATROID_TEST_RUNNER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target/debug/margatroid")
        });
    assert!(
        path.is_file(),
        "build the actual runner with cargo build -p margatroid, or set MARGATROID_TEST_RUNNER: {}",
        path.display()
    );
    path.canonicalize().unwrap()
}
fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
fn prepare_root(root: &Path) {
    write(root, "config.toml", "[server]\nbind='127.0.0.1:0'\n");
    write(
        root,
        "models.toml",
        "[[models]]\nid='offline'\nmodel='unused'\nprovider='openai'\napi_type='chat_completions'\nbase_url='http://127.0.0.1:1/v1'\napi_key='test'\ncontext_window='128k'\n",
    );
    for name in [
        "tools",
        "prompts",
        "sandboxes",
        "skills",
        "workspaces",
        "project",
    ] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
}
async fn drive<T>(app: &mut App, rx: &mut oneshot::Receiver<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        app.tick();
        match rx.try_recv() {
            Ok(value) => return value,
            Err(oneshot::error::TryRecvError::Empty) => {}
            Err(error) => panic!("reply lost: {error}"),
        }
        assert!(Instant::now() < deadline, "lifecycle reply timed out");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}
async fn tick_until(app: &mut App, condition: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition(app) {
        app.tick();
        assert!(Instant::now() < deadline, "lifecycle state timed out");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}
async fn fixture() -> (tempfile::TempDir, App, Entity) {
    let root = tempfile::tempdir().unwrap();
    prepare_root(root.path());
    let mut app = build_app(ApplicationOptions {
        data_root: root.path().into(),
        runner_path: runner(),
    })
    .unwrap();
    let (tx, mut rx) = oneshot::channel();
    app.world().emit_event(CreateWorkspace {
        address: "/demo".into(),
        alias: "Demo".into(),
        project_root: root.path().join("project"),
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    let workspace = drive(&mut app, &mut rx).await.unwrap();
    (root, app, workspace)
}
fn create_task(app: &App, parent: Entity, id: &str) -> ToolTaskHandle {
    let tasks = app
        .world()
        .get_component::<ToolTasks>(parent)
        .unwrap()
        .clone();
    let owner = tasks.clone();
    let task_id = id.to_owned();
    let runtime = tokio::runtime::Handle::current();
    let running = Arc::new(tokio::sync::Mutex::new(()));
    let finish: TaskFinish = Arc::new(move |handle| {
        let runtime = runtime.clone();
        let owner = owner.clone();
        let task_id = task_id.clone();
        let running = running.clone();
        let (tx, rx) = oneshot::channel();
        runtime.spawn(async move {
            let _run = running.lock().await;
            let result = if handle.is_cleanup_complete() {
                Ok(())
            } else {
                async {
                    handle.finish_children().await?;
                    handle.retry_cleanups().await?;
                    if !owner.complete_cleanup(&task_id, &handle, None) {
                        return Err(ToolError::new(
                            ToolErrorKind::CleanupFailed,
                            "cleanup did not retire task",
                        ));
                    }
                    Ok(())
                }
                .await
            };
            let _ = tx.send(result);
        });
        Box::pin(async move {
            rx.await
                .map_err(|e| ToolError::new(ToolErrorKind::CleanupFailed, e.to_string()))?
        })
    });
    let (tx, _rx) = oneshot::channel();
    let (handle, _input) = ToolTaskHandle::new(
        &ToolExecutionLimits::default(),
        id.into(),
        "test-driver".into(),
        tx,
        tasks.update_context(),
        None,
        finish,
    )
    .unwrap();
    tasks.register(id.into(), handle.clone()).unwrap();
    handle
}
async fn mount(
    app: &mut App,
    workspace: Entity,
    node: &str,
    task_id: &str,
) -> (AgentHandle, WorkspaceAgent) {
    let database = app
        .world()
        .get_component::<Workspace>(workspace)
        .unwrap()
        .database
        .clone();
    let operation = database.try_operation(node).unwrap();
    let candidate = database
        .prepare_agent(
            &operation,
            "/demo".into(),
            Some(node.into()),
            Some("Agent".into()),
            "/test/driver/main.lua".into(),
            json!({"node_name":node}),
        )
        .unwrap();
    let directory = database.agent_directory(&candidate).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    let storage = storage_core::open_storage(
        &directory.join("state.sqlite"),
        &directory.join("setting.toml"),
        "",
    )
    .unwrap();
    let record = database.commit_agent(&operation, candidate).unwrap();
    create_task(app, workspace, task_id);
    let (tx, mut rx) = oneshot::channel();
    app.world().emit_event(StartAgent {
        workspace,
        parent: workspace,
        task_id: task_id.into(),
        address: format!("/demo/{node}"),
        project_root: app
            .world()
            .get_component::<Workspace>(workspace)
            .unwrap()
            .project_root
            .clone(),
        ui_path: directory.join("ui"),
        persistence: storage,
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    let handle = drive(app, &mut rx).await.unwrap();
    drop(operation);
    (handle, record)
}
async fn stop(app: &mut App, address: &str) {
    let (tx, mut rx) = oneshot::channel();
    app.world().emit_event(StopAgent {
        entity: app.world().entity_by_address(address).unwrap(),
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    drive(app, &mut rx).await.unwrap();
}
async fn command(
    app: &mut App,
    source: Entity,
    target: Entity,
    text: &str,
    arguments: Vec<Value>,
) -> MclValue {
    let (tx, mut rx) = oneshot::channel();
    app.world().emit_event(MclCommand {
        id: format!("command:{text}"),
        source: mcl_core::MclSource::Entity {
            entity: source,
            address: app
                .world()
                .get_component::<Address>(source)
                .unwrap()
                .as_str()
                .into(),
            instance: None,
        },
        target,
        instruction: MclInstruction {
            text: text.into(),
            arguments,
        },
        cancel: CancellationToken::new(),
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    drive(app, &mut rx).await.unwrap()
}
async fn shutdown(app: &mut App) {
    tokio::time::timeout(Duration::from_secs(10), compose::shutdown_app(app))
        .await
        .expect("application shutdown timed out")
        .unwrap();
}

struct Delayed;
impl core_plugin::Event for Delayed {}
struct FollowUp;
impl core_plugin::Event for FollowUp {}

#[tokio::test]
async fn shutdown_fast_forwards_delayed_events_after_startup_and_drains_follow_up() {
    use app_runtime_plugin::RuntimePlugin;
    use core_plugin::{World, system};

    let root = tempfile::tempdir().unwrap();
    prepare_root(root.path());
    let mut app = build_app(ApplicationOptions {
        data_root: root.path().into(),
        runner_path: runner(),
    })
    .unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let trace = seen.clone();
    app.add_system(
        RuntimePlugin::STARTUP,
        system(move |_: &mut World| {
            trace.lock().unwrap().push("startup");
        })
        .always(),
    );
    app.add_system(
        RuntimePlugin::STARTUP,
        system(|_: &mut World| panic!("delayed event reached startup")).on::<Delayed>(),
    );
    let trace = seen.clone();
    app.add_system(
        RuntimePlugin::UPDATE,
        system(move |world: &mut World| {
            trace.lock().unwrap().push("delayed");
            world.emit_event_after(FollowUp, u64::MAX);
        })
        .on::<Delayed>(),
    );
    let trace = seen.clone();
    app.add_system(
        RuntimePlugin::UPDATE,
        system(move |_: &mut World| trace.lock().unwrap().push("follow-up")).on::<FollowUp>(),
    );
    app.world().emit_event_after(Delayed, u64::MAX);
    shutdown(&mut app).await;
    assert_eq!(*seen.lock().unwrap(), ["startup", "delayed", "follow-up"]);
    assert_eq!(app.world().event_snapshot().normal_event_count, 0);
}

#[tokio::test]
async fn shutdown_fast_forwards_delayed_create_submitted_during_business_drain() {
    let (root, mut app, workspace) = fixture().await;
    let database = app
        .world()
        .get_component::<Workspace>(workspace)
        .unwrap()
        .database
        .clone();
    let operation = database.try_operation("preparing").unwrap();
    let emitter = app.world().event_emitter();
    let (tx, mut rx) = oneshot::channel();
    let project_root = root.path().join("project");
    let submit = tokio::spawn(async move {
        while database.is_accepting() {
            tokio::task::yield_now().await;
        }
        emitter.emit_event_after(
            CreateWorkspace {
                address: "/late".into(),
                alias: "Late".into(),
                project_root,
                reply: Arc::new(Mutex::new(Some(tx))),
            },
            u64::MAX,
        );
        drop(operation);
    });
    shutdown(&mut app).await;
    submit.await.unwrap();
    let created = rx.try_recv().unwrap().unwrap();
    assert!(!app.world().is_alive(created));
    assert_eq!(app.world().event_snapshot().normal_event_count, 0);
}

#[tokio::test]
async fn shutdown_running_and_error_workspaces_closes_agents_without_deleting_data() {
    for phase in [WorkspaceState::Running, WorkspaceState::Error] {
        let (root, mut app, workspace) = fixture().await;
        let (handle, record) = mount(&mut app, workspace, "coder", "driver-task").await;
        let storage = app
            .world()
            .get_component::<AgentStorage>(handle.entity())
            .unwrap()
            .clone();
        let database = app
            .world()
            .get_component::<Workspace>(workspace)
            .unwrap()
            .database
            .clone();
        let directory = database.agent_directory(&record).unwrap();
        app.world_mut()
            .get_component_mut::<Workspace>(workspace)
            .unwrap()
            .set_state(phase);
        shutdown(&mut app).await;
        assert!(!storage.is_open());
        assert!(!database.is_open());
        assert!(app.world().query_with::<Agent>().result().is_empty());
        assert!(app.world().query_with::<Workspace>().result().is_empty());
        assert!(directory.join("state.sqlite").is_file());
        assert!(
            root.path()
                .join("workspaces/demo/workspace.sqlite")
                .is_file()
        );
        let reopened =
            WorkspaceDatabase::open(root.path().join("workspaces/demo/workspace.sqlite")).unwrap();
        assert_eq!(reopened.agent_by_node("coder").unwrap().id, record.id);
        reopened.close().unwrap();
    }
}
#[tokio::test]
async fn shutdown_waits_for_admitted_preparation_before_closing_database() {
    let (root, mut app, workspace) = fixture().await;
    let database = app
        .world()
        .get_component::<Workspace>(workspace)
        .unwrap()
        .database
        .clone();
    let operation = database.try_operation("preparing").unwrap();
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let marker = released.clone();
    let check = database.clone();
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(check.is_open());
        assert!(!check.is_accepting());
        drop(operation);
        marker.store(true, std::sync::atomic::Ordering::Release);
    });
    shutdown(&mut app).await;
    release.await.unwrap();
    assert!(released.load(std::sync::atomic::Ordering::Acquire));
    assert!(!database.is_open());
    assert!(
        root.path()
            .join("workspaces/demo/workspace.sqlite")
            .is_file()
    );
}

#[tokio::test]
async fn shutdown_before_first_tick_waits_startup_load_and_keeps_existing_data() {
    let root = tempfile::tempdir().unwrap();
    prepare_root(root.path());
    let managed = root.path().join("workspaces/demo");
    for category in ["normal", "temporary", "archived"] {
        std::fs::create_dir_all(managed.join("agents").join(category)).unwrap();
    }
    let database = WorkspaceDatabase::create(
        managed.join("workspace.sqlite"),
        workspace_core::WorkspaceMetadata {
            address: "/demo".into(),
            alias: "Demo".into(),
            project_root: root.path().join("project"),
        },
    )
    .unwrap();
    database.close().unwrap();
    let mut app = build_app(ApplicationOptions {
        data_root: root.path().into(),
        runner_path: runner(),
    })
    .unwrap();
    assert!(
        !app.world()
            .get_resource::<workspace_core::WorkspacePendingWork>()
            .unwrap()
            .is_idle()
    );
    shutdown(&mut app).await;
    assert!(
        app.world()
            .get_resource::<workspace_core::WorkspacePendingWork>()
            .unwrap()
            .is_idle()
    );
    assert!(app.world().query_with::<Workspace>().result().is_empty());
    assert!(managed.join("workspace.sqlite").is_file());
    let reopened = WorkspaceDatabase::open(managed.join("workspace.sqlite")).unwrap();
    assert_eq!(reopened.metadata().unwrap().address, "/demo");
    reopened.close().unwrap();
}

#[tokio::test]
async fn shutdown_settles_already_queued_create_before_closing_its_new_entity() {
    let root = tempfile::tempdir().unwrap();
    prepare_root(root.path());
    let mut app = build_app(ApplicationOptions {
        data_root: root.path().into(),
        runner_path: runner(),
    })
    .unwrap();
    let (sender, mut receiver) = oneshot::channel();
    app.world().emit_event(CreateWorkspace {
        address: "/late".into(),
        alias: "Late".into(),
        project_root: root.path().join("project"),
        reply: Arc::new(Mutex::new(Some(sender))),
    });
    shutdown(&mut app).await;
    let entity = receiver
        .try_recv()
        .expect("accepted create lost its original reply")
        .unwrap();
    assert!(!app.world().is_alive(entity));
    assert!(
        app.world()
            .get_resource::<workspace_core::WorkspacePendingWork>()
            .unwrap()
            .is_idle()
    );
    assert!(
        root.path()
            .join("workspaces/late/workspace.sqlite")
            .is_file()
    );
    let reopened =
        WorkspaceDatabase::open(root.path().join("workspaces/late/workspace.sqlite")).unwrap();
    assert_eq!(reopened.metadata().unwrap().address, "/late");
    reopened.close().unwrap();
}
