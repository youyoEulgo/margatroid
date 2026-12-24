#![allow(dead_code, unused_imports)]
use address::{Address, WorldAddressExt};
use agent_core::{Agent, AgentHandle, AgentState, StartAgent, StopAgent, WorldAgentExt};
use compose::{ApplicationOptions, build_app};
use core_plugin::{App, Entity};
use mcl_core::{Expression, HostAction, MclSource, MessageAction, MessageGateway};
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
async fn reopen_keeps_registered_identity_blocks_and_named_whole_agent_snapshot() {
    let (root, mut app, workspace) = fixture().await;
    let (first, record, source) = mount(&mut app, workspace, "coder", "driver-one").await;
    let entity = first.entity();
    let old_instance = app
        .world()
        .get_component::<Agent>(entity)
        .unwrap()
        .instance()
        .to_owned();
    let session_identity = app
        .world()
        .get_component::<Agent>(entity)
        .unwrap()
        .session_identity()
        .to_owned();
    let extension = serde_json::to_string(
        &json!({"source":{"provider":"test"},"value":"opaque-provider-state"}),
    )
    .unwrap();
    app.world_mut()
        .agent_set_session_extension(entity, &old_instance, Some(extension.clone()))
        .unwrap();
    let gateway = app
        .world()
        .get_resource::<MessageGateway>()
        .unwrap()
        .clone();
    let host = |action| gateway.host(source.clone(), entity, CancellationToken::new(), action);
    let mut message = json!({"type":"user","content":"persistent content","tag":{"token":"first"},"extension":{"opaque":"message-state"},"data":[]});
    let mut note = json!({"type":"system","content":"snapshot content"});
    let saved = serde_json::from_value(json!([message])).unwrap();
    for action in [
        HostAction::Create {
            block: "saved".into(),
        },
        HostAction::Append {
            block: "saved".into(),
            messages: saved,
        },
        HostAction::Create {
            block: "notes".into(),
        },
        HostAction::Append {
            block: "notes".into(),
            messages: serde_json::from_value(json!([note])).unwrap(),
        },
        HostAction::Snapshot {
            name: Some("checkpoint".into()),
        },
        HostAction::Clear {
            block: "notes".into(),
        },
        HostAction::SetDriverState(Some(json!({"stage":"before-restart"}))),
    ] {
        drive_gateway(&mut app, host(action)).await.unwrap();
    }
    assert_eq!(
        app.world()
            .get_component::<Agent>(entity)
            .unwrap()
            .driver_state(),
        Some(json!({"stage":"before-restart"}))
    );
    let old_storage = app
        .world()
        .get_component::<AgentStorage>(entity)
        .unwrap()
        .clone();
    message["created_at_ms"] = storage_core::read_block_versioned(&old_storage, "saved")
        .unwrap()
        .0[0]["created_at_ms"]
        .clone();
    assert!(message["created_at_ms"].is_u64());
    stop(&mut app, "/demo/coder").await;
    assert!(!old_storage.is_open());
    assert!(
        storage_core::execute_storage(&old_storage, storage_core::StorageOperation::ReadMclRecords)
            .is_err()
    );
    let (second, reused, source) = mount(&mut app, workspace, "coder", "driver-two").await;
    assert_eq!(record.id, reused.id);
    assert_ne!(entity, second.entity());
    assert_ne!(
        old_instance,
        app.world()
            .get_component::<Agent>(second.entity())
            .unwrap()
            .instance()
    );
    let restored_agent = app.world().get_component::<Agent>(second.entity()).unwrap();
    assert_eq!(restored_agent.driver_state(), None);
    assert_eq!(restored_agent.session_identity(), session_identity);
    assert_eq!(restored_agent.session_extension(), Some(extension.as_str()));
    let storage_session = storage_core::read_session_state(
        app.world()
            .get_component::<AgentStorage>(second.entity())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(storage_session.identity, session_identity);
    assert_eq!(
        storage_session.extension.as_deref(),
        Some(extension.as_str())
    );
    assert!(
        app.world_mut()
            .agent_set_session_extension(second.entity(), &old_instance, Some("stale".into()))
            .is_err()
    );
    let evaluate = |block: &str| {
        gateway.call(
            source.clone(),
            second.entity(),
            CancellationToken::new(),
            MessageAction::Evaluate(Expression::parse(block).unwrap()),
        )
    };
    let restored = drive_gateway(&mut app, evaluate("saved")).await.unwrap();
    assert_eq!(
        serde_json::to_value(restored.materialize().unwrap()).unwrap(),
        json!([message])
    );
    assert!(
        drive_gateway(&mut app, evaluate("notes"))
            .await
            .unwrap()
            .empty()
    );
    let entity = second.entity();
    let host = |action| gateway.host(source.clone(), entity, CancellationToken::new(), action);
    let mcl_core::HostOutput::Value(list) = drive_gateway(&mut app, host(HostAction::Snapshots))
        .await
        .unwrap()
    else {
        panic!("snapshot listing expected")
    };
    let checkpoint = &list["snapshots"][0];
    assert_eq!(checkpoint["name"], "checkpoint");
    let id = checkpoint["snapshot_id"].as_u64().unwrap();
    let clear = HostAction::Clear {
        block: "saved".into(),
    };
    drive_gateway(&mut app, host(clear)).await.unwrap();
    drive_gateway(&mut app, host(HostAction::Restore { id }))
        .await
        .unwrap();
    note["created_at_ms"] = storage_core::read_block_versioned(
        app.world().get_component::<AgentStorage>(entity).unwrap(),
        "notes",
    )
    .unwrap()
    .0[0]["created_at_ms"]
        .clone();
    assert!(note["created_at_ms"].is_u64());
    for (block, expected) in [("saved", message), ("notes", note)] {
        let rows = drive_gateway(&mut app, evaluate(block)).await.unwrap();
        assert_eq!(
            serde_json::to_value(rows.materialize().unwrap()).unwrap(),
            json!([expected])
        );
    }
    shutdown(&mut app).await;
    let database = root
        .path()
        .join("workspaces/demo/agents/normal/coder/state.sqlite");
    assert!(database.is_file());
    let reopened =
        WorkspaceDatabase::open(root.path().join("workspaces/demo/workspace.sqlite")).unwrap();
    assert_eq!(reopened.agent_by_node("coder").unwrap().id, record.id);
    reopened.close().unwrap();
}
