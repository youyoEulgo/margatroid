#![allow(dead_code, unused_imports)]
use address::{Address, WorldAddressExt};
use agent_core::{Agent, AgentHandle, AgentState, StartAgent, StopAgent, WorldAgentExt};
use compose::{ApplicationOptions, build_app};
use core_plugin::{App, Entity};
use mcl_core::{EffectStep, HostAction, MclSource, MessageAction, MessageGateway};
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
) -> (AgentHandle, WorkspaceAgent, MclSource) {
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
    let task = create_task(app, workspace, task_id);
    let source = MclSource::Entity {
        entity: workspace,
        address: app
            .world()
            .get_component::<Address>(workspace)
            .unwrap()
            .as_str()
            .into(),
        instance: Some(task.execution_id().to_owned()),
    };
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
    (handle, record, source)
}
async fn stop(app: &mut App, address: &str) {
    let (tx, mut rx) = oneshot::channel();
    app.world().emit_event(StopAgent {
        entity: app.world().entity_by_address(address).unwrap(),
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    drive(app, &mut rx).await.unwrap();
}
async fn drive_gateway<T>(app: &mut App, request: impl Future<Output = T>) -> T {
    tokio::pin!(request);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        tokio::select! {
            result = &mut request => return result,
            _ = tokio::time::sleep(Duration::from_millis(1)) => app.tick(),
        }
        assert!(Instant::now() < deadline, "gateway reply timed out");
    }
}
async fn shutdown(app: &mut App) {
    tokio::time::timeout(Duration::from_secs(10), compose::shutdown_app(app))
        .await
        .expect("application shutdown timed out")
        .unwrap();
}

#[tokio::test]
async fn mcl_reaches_domains_and_stale_explicit_turns_never_start_work() {
    let (_root, mut app, workspace) = fixture().await;
    let (handle, _, source) = mount(&mut app, workspace, "coder", "driver").await;
    let entity = handle.entity();
    let gateway = app
        .world()
        .get_resource::<MessageGateway>()
        .unwrap()
        .clone();
    let host = |action| gateway.host(source.clone(), entity, CancellationToken::new(), action);
    let execute = |step, input| {
        gateway.call(
            source.clone(),
            entity,
            CancellationToken::new(),
            MessageAction::Execute(Arc::new(step), serde_json::from_value(input).unwrap()),
        )
    };
    drive_gateway(
        &mut app,
        host(HostAction::SetModel(json!({"model":"offline"}))),
    )
    .await
    .unwrap();
    for ready in [false, true] {
        if ready {
            drive_gateway(&mut app, host(HostAction::Ready))
                .await
                .unwrap();
        }
        let turn = Some("stale-turn".to_owned());
        let inference = execute(
            EffectStep::Inference {
                turn: turn.clone(),
                tag: None,
            },
            json!([{"type":"user","content":"stale"}]),
        );
        let result = drive_gateway(&mut app, inference).await.unwrap();
        assert_eq!(result.len(), 1);
        let rows = serde_json::to_value(result.materialize().unwrap()).unwrap();
        assert_eq!(rows[0]["stop_reason"], "completed");
        assert!(rows[0]["content"].is_null());
        assert_eq!(rows[0]["tool_calls"], json!([]));
        let tools = execute(
            EffectStep::ToolCall { turn },
            json!([{"type":"assistant","tool_calls":[
                {"id":"stale-call","tool_name":"unregistered","arguments":"{}"}
            ]}]),
        );
        let result = drive_gateway(&mut app, tools).await.unwrap();
        assert_eq!(result.len(), 1);
        let rows = serde_json::to_value(result.materialize().unwrap()).unwrap();
        assert_eq!(rows[0]["failed"], true);
        assert_eq!(rows[0]["content"], "Tool call aborted.");
        assert!(
            app.world()
                .get_component::<ToolTasks>(entity)
                .unwrap()
                .list()
                .is_empty()
        );
        assert!(
            app.world()
                .get_component::<inference_core::ActiveInference>(entity)
                .unwrap()
                .current
                .is_none()
        );
        assert!(
            app.world()
                .get_component::<Agent>(entity)
                .unwrap()
                .turn()
                .is_none()
        );
    }
    let inference = execute(
        EffectStep::Inference {
            turn: None,
            tag: None,
        },
        json!([{"type":"user","content":"provider unreachable"}]),
    );
    let failure = drive_gateway(&mut app, inference).await.unwrap_err();
    assert_eq!(failure.kind, "RequestFailed");
    assert!(failure.retryable);
    assert_eq!(
        app.world().get_component::<Agent>(entity).unwrap().state(),
        AgentState::Running
    );
    stop(&mut app, "/demo/coder").await;
    shutdown(&mut app).await;
}
