mod common;

use address::WorldAddressExt;
use agent_core::{Agent, AgentState, WorldAgentExt};
use app_runtime_plugin::{RuntimePlugin, WorldEventExt};
use async_runtime_plugin::AsyncRuntimePlugin;
use core_plugin::{App, Entity, World};
use inference_core::*;
use lua_runtime_core::*;
use lua_runtime_plugin::LuaRuntimePlugin;
use mcl_core::{
    Effect, EffectStep, Expression, HostAction as Host, HostOutput, MclSource, MessageAction,
    MessageFailure, MessageGateway,
};
use mcl_plugin::MclPlugin;
use sandbox_resource_core::{ImportSandbox, Sandboxes, SelectedSandbox};
use serde_json::{Value, json};
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use storage_core::{AgentStorage, StorageOperation, StorageValue, execute_storage, open_storage};
use storage_plugin::StoragePlugin;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tool_core::{
    ToolExecuteRequest, ToolExecuteResponse, ToolExecutionLimits, ToolTaskHandle, ToolTasks,
};
use tool_resource_core::{ImportTool, Tools};

#[derive(Clone)]
struct RecordedToolRequest {
    id: String,
    agent: Entity,
    turn: Option<String>,
    alias: String,
    call_id: String,
    arguments: Value,
    reply: tool_core::ToolExecuteReply,
}

fn test_finish() -> tool_core::TaskFinish {
    Arc::new(|handle| {
        Box::pin(async move {
            handle.cancel();
            handle.finish_children().await
        })
    })
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolMode {
    WrongCall,
    WrongAlias,
    LoseReply,
    CleanupFailure,
    Pending,
}

struct Fixture {
    app: App,
    owner: Entity,
    root: tempfile::TempDir,
    inference: Arc<Mutex<Vec<InferenceRequest>>>,
    auto_inference: Arc<AtomicBool>,
    inference_submissions: Arc<Mutex<Vec<InferenceRequest>>>,
    tool_submissions: Arc<Mutex<Vec<RecordedToolRequest>>>,
    tools: Arc<Mutex<Vec<RecordedToolRequest>>>,
    tool_error: Arc<Mutex<Option<tool_core::ToolError>>>,
    tool_modes: Arc<Mutex<std::collections::BTreeMap<String, ToolMode>>>,
    imports: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default())
            .add_plugin(AsyncRuntimePlugin)
            .add_plugin(StoragePlugin::new())
            .add_plugin(MclPlugin::new());
        app.world_mut()
            .insert_resource(address::ResourceRoots::new(root.path()));
        let workspace = app.world_mut().spawn();
        let address = app
            .world_mut()
            .register_address(workspace, "/unit")
            .unwrap();
        app.world_mut().insert_component(workspace, address);
        let owner = app.world_mut().spawn();
        let address = app
            .world_mut()
            .register_address(owner, "/unit/test")
            .unwrap();
        app.world_mut().insert_component(owner, address);
        let storage = open_storage(
            &root.path().join("agent.sqlite"),
            &root.path().join("settings.toml"),
            "[compaction]\nthreshold = 0.8\n",
        )
        .unwrap();
        app.world_mut().insert_component(owner, storage);
        app.world_mut().insert_component(
            owner,
            agent_core::Agent::new(
                workspace,
                workspace,
                "driver-task".into(),
                root.path().to_owned(),
            ),
        );
        app.world_mut().agent_ready(owner).unwrap();
        app.world_mut().insert_component(
            owner,
            inference_core::AgentInferenceConfig::new(
                InferenceParameters {
                    model: "test/model".into(),
                    temperature: Some(0.1),
                    max_output_tokens: None,
                    top_p: None,
                    stop: vec![],
                },
                Arc::new(|_| {}),
            ),
        );
        app.world_mut()
            .insert_component(owner, ActiveInference::default());
        app.world_mut().insert_component(owner, ToolTasks::new());
        let inference = Arc::new(Mutex::new(Vec::new()));
        let recorded = inference.clone();
        let inference_submissions = Arc::new(Mutex::new(Vec::new()));
        let submitted = inference_submissions.clone();
        let auto_inference = Arc::new(AtomicBool::new(true));
        let automatic = auto_inference.clone();
        app.add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(move |world: &mut World| {
                let requests = world
                    .event_reader::<InferenceRequest>()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>();
                for request in requests {
                    submitted.lock().unwrap().push(request.clone());
                    if world
                        .get_component::<Agent>(request.agent)
                        .is_none_or(|agent| {
                            !matches!(agent.state(), AgentState::Starting | AgentState::Running)
                                || request.turn.as_ref().is_some_and(|turn| {
                                    turn.is_empty()
                                        || agent.state() != AgentState::Running
                                        || agent.turn().as_ref() != Some(turn)
                                })
                        })
                    {
                        if let Some(sender) = request.reply.lock().unwrap().take() {
                            let _ = sender.send(Ok(InferenceResponse::empty_completed()));
                        }
                        continue;
                    }
                    recorded.lock().unwrap().push(request.clone());
                    if automatic.load(Ordering::Acquire)
                        && let Some(sender) = request.reply.lock().unwrap().take()
                    {
                        let _ = sender.send(Ok(response()));
                    }
                }
            })
            .on::<InferenceRequest>(),
        );
        let tools = Arc::new(Mutex::new(Vec::new()));
        let tool_error = Arc::new(Mutex::new(None::<tool_core::ToolError>));
        let configured_error = tool_error.clone();
        let tool_modes = Arc::new(Mutex::new(
            std::collections::BTreeMap::<String, ToolMode>::new(),
        ));
        let configured_modes = tool_modes.clone();
        let recorded = tools.clone();
        let tool_submissions = Arc::new(Mutex::new(Vec::new()));
        let submitted = tool_submissions.clone();
        app.add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(move |world: &mut World| {
                let requests = world
                    .event_reader::<ToolExecuteRequest>()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>();
                for request in requests {
                    let ToolExecuteRequest::Registered {
                        id,
                        agent,
                        turn,
                        alias,
                        call_id,
                        arguments,
                        reply,
                    } = request
                    else {
                        panic!("MCL must submit registered tools");
                    };
                    let request = RecordedToolRequest {
                        id,
                        agent,
                        turn,
                        alias,
                        call_id,
                        arguments,
                        reply,
                    };
                    submitted.lock().unwrap().push(request.clone());
                    if world
                        .get_component::<Agent>(request.agent)
                        .is_none_or(|agent| {
                            !matches!(agent.state(), AgentState::Starting | AgentState::Running)
                                || request.turn.as_ref().is_some_and(|turn| {
                                    turn.is_empty()
                                        || agent.state() != AgentState::Running
                                        || agent.turn().as_ref() != Some(turn)
                                })
                        })
                    {
                        if let Some(sender) = request.reply.lock().unwrap().take() {
                            let _ = sender.send(Ok(ToolExecuteResponse::aborted(
                                request.call_id.clone(),
                                request.alias.clone(),
                            )));
                        }
                        continue;
                    }
                    if world
                        .get_component::<Tools>(request.agent)
                        .and_then(|tools| tools.get(&request.alias))
                        .is_none()
                    {
                        if let Some(sender) = request.reply.lock().unwrap().take() {
                            let _ = sender.send(Ok(ToolExecuteResponse {
                                call_id: request.call_id.clone(),
                                alias: request.alias.clone(),
                                content: "tool is not imported".into(),
                                images: Vec::new(),
                                failed: true,
                            }));
                        }
                        continue;
                    }
                    recorded.lock().unwrap().push(request.clone());
                    let mode = configured_modes
                        .lock()
                        .unwrap()
                        .get(&request.call_id)
                        .copied();
                    let sender = request.reply.lock().unwrap().take().unwrap();
                    match mode {
                        Some(ToolMode::WrongCall | ToolMode::WrongAlias) => {
                            let _ = sender.send(Ok(ToolExecuteResponse {
                                call_id: if mode == Some(ToolMode::WrongCall) {
                                    "wrong-call".into()
                                } else {
                                    request.call_id
                                },
                                alias: if mode == Some(ToolMode::WrongAlias) {
                                    "wrong-alias".into()
                                } else {
                                    request.alias
                                },
                                content: "untrusted response".into(),
                                images: vec![],
                                failed: false,
                            }));
                            continue;
                        }
                        Some(ToolMode::LoseReply) => continue,
                        Some(ToolMode::CleanupFailure) => {
                            let _ = sender.send(Err(tool_core::ToolError::new(
                                tool_core::ToolErrorKind::CleanupFailed,
                                "cleanup not proven",
                            )));
                            continue;
                        }
                        Some(ToolMode::Pending) | None => {}
                    }
                    if let Some(error) = configured_error.lock().unwrap().clone() {
                        let _ = sender.send(Err(error));
                        continue;
                    }
                    let tasks = world.get_component::<ToolTasks>(request.agent).unwrap();
                    let (handle, _input) = ToolTaskHandle::new(
                        &ToolExecutionLimits::default(),
                        request.call_id.clone(),
                        request.alias.clone(),
                        sender,
                        tasks.update_context(),
                        request.turn.clone(),
                        test_finish(),
                    )
                    .unwrap();
                    if mode != Some(ToolMode::Pending) {
                        handle
                            .return_result(Ok(ToolExecuteResponse {
                                call_id: request.call_id,
                                alias: request.alias,
                                content: request.arguments.to_string(),
                                images: vec![],
                                failed: false,
                            }))
                            .unwrap();
                    }
                    tasks.register(request.id, handle).unwrap();
                }
            })
            .on::<ToolExecuteRequest>(),
        );
        let imports = Arc::new(Mutex::new(Vec::new()));
        let recorded = imports.clone();
        app.add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(move |world: &mut World| {
                for request in world
                    .event_reader::<ImportTool>()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    recorded
                        .lock()
                        .unwrap()
                        .push(format!("tool:{}", request.alias));
                    if !world.contains_component::<Tools>(request.owner) {
                        world.insert_component(request.owner, Tools::new());
                    }
                    world
                        .get_component_mut::<Tools>(request.owner)
                        .unwrap()
                        .insert(request.alias, common::tool(request.path))
                        .unwrap();
                    if let Some(sender) = request.reply.lock().unwrap().take() {
                        let _ = sender.send(Ok(()));
                    }
                }
                for request in world
                    .event_reader::<ImportSandbox>()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    recorded
                        .lock()
                        .unwrap()
                        .push(format!("wrapper:{}", request.alias));
                    if !world.contains_component::<Sandboxes>(request.owner) {
                        world.insert_component(request.owner, Sandboxes::new(Arc::new(|_| {})));
                        if world
                            .get_component::<sandbox_resource_core::SelectedSandbox>(request.owner)
                            .is_none()
                        {
                            world.insert_component(
                                request.owner,
                                sandbox_resource_core::SelectedSandbox::new(None, Arc::new(|_| {})),
                            );
                        }
                    }
                    world
                        .get_component_mut::<Sandboxes>(request.owner)
                        .unwrap()
                        .insert(request.alias, request.path);
                    if let Some(sender) = request.reply.lock().unwrap().take() {
                        let _ = sender.send(Ok(()));
                    }
                }
            })
            .on::<ImportTool>()
            .on::<ImportSandbox>(),
        );
        Self {
            app,
            owner,
            root,
            inference,
            auto_inference,
            inference_submissions,
            tool_submissions,
            tools,
            tool_error,
            tool_modes,
            imports,
        }
    }

    fn gateway(&self) -> MessageGateway {
        self.app
            .world()
            .get_resource::<MessageGateway>()
            .unwrap()
            .clone()
    }

    fn agent(&self) -> &Agent {
        self.app.world().get_component::<Agent>(self.owner).unwrap()
    }

    fn storage(&self) -> &AgentStorage {
        self.app
            .world()
            .get_component::<AgentStorage>(self.owner)
            .unwrap()
    }

    fn audits(&self) -> Vec<storage_core::HistoryRecord> {
        let StorageValue::HistoryEntries(entries) =
            execute_storage(self.storage(), StorageOperation::ReadMclRecords).unwrap()
        else {
            panic!("mcl records")
        };
        entries.into_iter().map(|entry| entry.record).collect()
    }

    // A gateway reply can arrive just before the supervisor releases its permit.
    async fn drain(&self) -> Result<(), agent_core::AgentError> {
        tokio::time::timeout(Duration::from_secs(5), self.agent().operations().drain())
            .await
            .expect("Agent queue did not drain")
    }

    async fn host(&mut self, action: Host) -> Result<HostOutput, MessageFailure> {
        let gateway = self.gateway();
        drive(
            &mut self.app,
            gateway.host(external(), self.owner, Default::default(), action),
        )
        .await
    }

    async fn value(&mut self, action: Host) -> Value {
        value(self.host(action).await.unwrap())
    }

    async fn start(&mut self) -> String {
        let id = self
            .value(Host::StartTurn)
            .await
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(self.agent().turn().as_ref(), Some(&id));
        id
    }

    async fn call(&mut self, action: MessageAction) -> Result<Vec<Value>, MessageFailure> {
        let gateway = self.gateway();
        let result = drive(
            &mut self.app,
            gateway.call(external(), self.owner, Default::default(), action),
        )
        .await?;
        Ok(result.items().iter().map(|m| json!(m)).collect())
    }

    async fn read(&mut self, text: &str) -> Vec<Value> {
        self.call(eval(text)).await.unwrap()
    }

    async fn create(&mut self, block: &str, temporary: bool) {
        self.value(Host::Create {
            block: block.into(),
            temporary,
        })
        .await;
    }

    async fn set(&mut self, block: &str, items: Value) {
        self.value(Host::Set {
            block: block.into(),
            messages: serde_json::from_value(items).unwrap(),
        })
        .await;
    }

    async fn snapshots(&mut self, block: &str) -> Value {
        self.value(Host::Snapshots {
            block: block.into(),
        })
        .await
    }

    async fn snapshot(&mut self, block: &str) {
        self.value(Host::Snapshot {
            block: block.into(),
        })
        .await;
    }

    async fn restore(&mut self, block: &str, id: u64) {
        self.value(Host::Restore {
            block: block.into(),
            id,
        })
        .await;
    }

    fn restart_agent(&mut self) {
        let old = self.agent();
        let component = Agent::new(
            old.workspace(),
            old.parent(),
            old.task_id().to_owned(),
            old.project_root().to_owned(),
        );
        self.app.world_mut().insert_component(self.owner, component);
    }

    fn vm(&mut self, id: &str) -> oneshot::Receiver<Result<(), LuaRuntimeError>> {
        self.restart_agent();
        self.app.world_mut().agent_ready(self.owner).unwrap();
        let wake = DriverWakeSlot::shared();
        let (sender, ready) = oneshot::channel();
        let (_sender, ended) = oneshot::channel();
        self.app.world_mut().insert_component(
            self.owner,
            DriverLuaVm {
                instance: DriverLuaVmInstance {
                    owner: self.owner,
                    start_id: id.into(),
                },
                wake,
                ready: Arc::new(Mutex::new(Some(sender))),
                ended: Some(ended),
                cancel: CancellationToken::new(),
            },
        );
        ready
    }

    fn add_tool(&mut self, alias: &str) {
        if !self.app.world().contains_component::<Tools>(self.owner) {
            self.app
                .world_mut()
                .insert_component(self.owner, Tools::new());
        }
        let directory = self.root.path().join("fixture-tool").join(alias);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("description.md"), "fixture tool").unwrap();
        fs::write(directory.join("input.schema.json"), "{\"type\":\"object\"}").unwrap();
        fs::write(directory.join("main.lua"), "function execute() end").unwrap();
        self.app
            .world_mut()
            .get_component_mut::<Tools>(self.owner)
            .unwrap()
            .insert(alias.into(), common::tool(directory.join("main.lua")))
            .unwrap();
    }

    fn history(&self) -> Vec<storage_core::HistoryRecord> {
        match execute_storage(self.storage(), StorageOperation::ReadHistory).unwrap() {
            StorageValue::History(records) => records,
            _ => panic!("history"),
        }
    }
}

fn external() -> MclSource {
    MclSource::External {
        identity: "/clients/frontend".into(),
        cancel: CancellationToken::new(),
    }
}
fn value(output: HostOutput) -> Value {
    let HostOutput::Value(value) = output else {
        panic!("expected host value")
    };
    value
}
fn eval(text: &str) -> MessageAction {
    MessageAction::Evaluate(Expression::parse(text).unwrap())
}
fn infer(input: Value, turn: Option<String>) -> MessageAction {
    MessageAction::Execute(
        Arc::new(EffectStep::Inference { turn, tag: None }),
        serde_json::from_value(input).unwrap(),
    )
}
fn tools(input: Value, turn: Option<String>) -> MessageAction {
    MessageAction::Execute(
        Arc::new(EffectStep::ToolCall { turn }),
        serde_json::from_value(input).unwrap(),
    )
}
fn config(path: &str, value: Value) -> Host {
    Host::ConfigSet {
        path: path.into(),
        value,
    }
}
fn user(text: &str) -> Value {
    json!({"type":"user","content":text,"data":[]})
}

// Poll the actual gateway future alongside the ECS, without spawning a second reply channel.
async fn drive<T>(app: &mut App, future: impl Future<Output = T>) -> T {
    tokio::pin!(future);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        tokio::select! {
            biased;
            result = &mut future => return result,
            _ = tokio::task::yield_now() => app.tick(),
        }
        assert!(Instant::now() < deadline, "request did not settle");
    }
}
async fn tick_until(app: &mut App, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        app.tick();
        assert!(Instant::now() < deadline);
        tokio::task::yield_now().await;
    }
}

fn response() -> InferenceResponse {
    InferenceResponse {
        extension: None,
        session_extension: None,
        reasoning: Some("reason".into()),
        content: Some("response".into()),
        tool_calls: vec![],
        usage: None,
        stop_reason: InferenceStopReason::Completed,
    }
}

fn attached_inference(
    handle: InferenceHandle,
    task: tokio::task::JoinHandle<()>,
) -> InferenceHandle {
    handle.attach_task(task).unwrap();
    handle
}

#[tokio::test]
async fn typed_gateway_uses_agent_queue_storage_and_domain_replies() {
    let mut f = Fixture::new();
    f.create("typed", false).await;
    f.set("typed", json!([user("private input")])).await;
    let gateway = f.gateway();
    let target = f.owner;
    let input = drive(
        &mut f.app,
        gateway.call(external(), target, Default::default(), eval("typed")),
    )
    .await
    .unwrap();
    assert_eq!(input.len(), 1);
    let pipeline = Effect::new("inference", Default::default())
        .unwrap()
        .then(&Effect::new("toolcall", Default::default()).unwrap())
        .unwrap();
    let result = drive(
        &mut f.app,
        pipeline.run(input, |step, msg| {
            gateway.call(
                external(),
                target,
                Default::default(),
                MessageAction::Execute(step, msg),
            )
        }),
    )
    .await
    .unwrap();
    assert!(result.empty());
    assert_eq!(f.inference.lock().unwrap().len(), 1);
    let audits = f.audits();
    assert_eq!(
        audits
            .iter()
            .map(|a| a.payload["operation"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["block.create", "block.set", "eval", "inference", "toolcall"]
    );
    for audit in audits {
        assert_eq!(audit.source.as_deref(), Some("/clients/frontend"));
        assert_eq!(audit.content, audit.payload["operation"]);
        assert_eq!(audit.payload["succeeded"], true);
        for field in ["arguments", "instruction", "messages"] {
            assert!(audit.payload.get(field).is_none());
        }
        assert!(!audit.payload.to_string().contains("private input"));
    }
    let queue = f.agent().operations().clone();
    f.drain().await.unwrap();
    assert_eq!((queue.pending(), queue.active()), (0, 0));
    f.app
        .world_mut()
        .get_resource_mut::<async_runtime_plugin::AsyncRuntimeHandle>()
        .unwrap()
        .begin_drain();
    assert_eq!(f.call(eval("typed")).await.unwrap_err().kind, "Closed");
    queue.drain().await.unwrap();
}

#[tokio::test]
async fn edit_one_context_message_preserves_neighbours_and_rejects_stale_deletion() {
    for temporary in [false, true] {
        let mut f = Fixture::new();
        f.create("conversation", temporary).await;
        let block = || "conversation".to_owned();
        let read = || Host::BlockRead { block: block() };
        let input = json!([user("a"), user("b"), user("c")]);
        let saved = f
            .host(Host::HistoryAppend(serde_json::from_value(input).unwrap()))
            .await
            .unwrap();
        let HostOutput::Message(messages) = saved else {
            panic!()
        };
        let original = json!(messages);
        f.value(Host::Set {
            block: block(),
            messages,
        })
        .await;
        f.snapshot("conversation").await;
        let before = f.value(read()).await;
        assert_eq!(before["messages"], original);
        let edit = |doc: &Value, rows: Value| Host::BlockEdit {
            block: block(),
            index: 1,
            revision: doc["revision"].as_str().unwrap().into(),
            messages: serde_json::from_value(rows).unwrap(),
        };
        f.value(edit(&before, json!([user("edited")]))).await;
        let after = f.value(read()).await;
        assert_eq!(
            after["messages"],
            json!([original[0], user("edited"), original[2]])
        );
        assert_eq!(
            f.host(edit(&before, json!([]))).await.unwrap_err().kind,
            "BlockConflict"
        );
        assert_eq!(f.value(read()).await, after);
        f.value(edit(&after, json!([]))).await;
        assert_eq!(
            f.value(read()).await["messages"],
            json!([original[0], original[2]])
        );
        let snapshots = f.snapshots("conversation").await;
        f.restore(
            "conversation",
            snapshots["snapshots"][0]["snapshot_id"].as_u64().unwrap(),
        )
        .await;
        assert_eq!(f.value(read()).await["messages"], original);
    }
}

#[tokio::test]
async fn block_edits_reopen_move_and_take_preserve_order_and_failed_writes_are_atomic() {
    let mut f = Fixture::new();
    let block = String::from("session");
    f.create(&block, false).await;
    f.set(&block, json!([user("a"), user("c")])).await;
    f.create(&block, false).await;
    f.value(Host::Insert {
        block: block.clone(),
        index: 1,
        messages: serde_json::from_value(json!([user("b")])).unwrap(),
    })
    .await;
    let gateway = f.gateway();
    let copied = drive(
        &mut f.app,
        gateway.call(
            external(),
            f.owner,
            Default::default(),
            eval("session[-1] + session[:2]"),
        ),
    )
    .await
    .unwrap();
    f.value(Host::Append {
        block: block.clone(),
        messages: copied,
    })
    .await;
    assert_eq!(
        f.read("session").await,
        [
            user("a"),
            user("b"),
            user("c"),
            user("c"),
            user("a"),
            user("b")
        ]
    );
    f.value(Host::Remove {
        block: block.clone(),
        start: 3,
        end: 6,
    })
    .await;
    assert!(
        f.host(Host::Move {
            from: block.clone(),
            to: block.clone()
        })
        .await
        .is_err()
    );
    assert!(
        f.host(Host::Move {
            from: block.clone(),
            to: "missing".into()
        })
        .await
        .is_err()
    );
    let out_of_bounds = Host::Insert {
        block: block.clone(),
        index: 99,
        messages: serde_json::from_value(json!([user("unexpected")])).unwrap(),
    };
    assert!(f.host(out_of_bounds).await.is_err());
    assert_eq!(
        f.call(eval("session[3]")).await.unwrap_err().kind,
        "InvalidRange"
    );
    assert_eq!(f.read("session").await, [user("a"), user("b"), user("c")]);
    f.create("pending", true).await;
    f.set("pending", json!([user("first")])).await;
    f.value(Host::Move {
        from: block,
        to: "pending".into(),
    })
    .await;
    assert!(f.read("session").await.is_empty());
    let HostOutput::Message(first) = f
        .host(Host::Take {
            block: "pending".into(),
        })
        .await
        .unwrap()
    else {
        panic!("take")
    };
    assert_eq!(json!(first), json!([user("first")]));
    assert_eq!(f.read("pending").await, [user("a"), user("b"), user("c")]);
    f.value(Host::Clear {
        block: "pending".into(),
    })
    .await;
    assert!(f.read("pending").await.is_empty());
    assert!(f.history().iter().all(|r| r.kind == "mcl"));
}

#[tokio::test]
async fn temporary_blocks_and_snapshots_are_scoped_to_the_live_agent_instance() {
    let mut f = Fixture::new();
    f.create("session", false).await;
    f.set("session", json!([user("disk")])).await;
    f.snapshot("session").await;
    let permanent = f.snapshots("session").await;
    for id in ["first", "second", "first"] {
        let previous = f.agent().instance().to_owned();
        let _ready = f.vm(id);
        assert_ne!(f.agent().instance(), previous);
        assert_eq!(f.read("session").await, [user("disk")]);
        assert_eq!(f.snapshots("session").await, permanent);
        assert_eq!(
            f.host(Host::Create {
                block: "session".into(),
                temporary: true
            })
            .await
            .unwrap_err()
            .kind,
            "LifecycleMismatch"
        );
        assert_eq!(
            f.call(eval("scratch")).await.unwrap_err().kind,
            "StorageFailed"
        );
        assert!(
            f.host(Host::Snapshots {
                block: "scratch".into()
            })
            .await
            .is_err()
        );
        f.create("scratch", true).await;
        assert!(f.read("scratch").await.is_empty());
        assert_eq!(f.snapshots("scratch").await["snapshots"], json!([]));
        f.set("scratch", json!([user(id)])).await;
        assert!(
            f.host(Host::Restore {
                block: "scratch".into(),
                id: 1
            })
            .await
            .is_err()
        );
        assert_eq!(f.read("scratch").await, [user(id)]);
        f.snapshot("scratch").await;
        let temporary = f.snapshots("scratch").await;
        assert!(temporary["timeline"]["file_name"].is_null());
        assert!(temporary["snapshots"][0]["file_name"].is_null());
        assert_eq!(temporary["snapshots"][0]["snapshot_id"], 1);
        f.set("scratch", json!([])).await;
        f.restore("scratch", 1).await;
        assert_eq!(f.read("scratch").await, [user(id)]);
        assert_eq!(
            f.snapshots("scratch").await["snapshots"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}

async fn snapshot_write(f: &mut Fixture, block: &str, content: &str) {
    f.set(block, json!([user(content)])).await;
}
async fn snapshot_assert_message(f: &mut Fixture, block: &str, content: &str) {
    assert_eq!(f.read(block).await, [user(content)]);
}

#[tokio::test]
async fn block_restore_preserves_other_blocks_and_branch_ancestry() {
    let mut fixture = Fixture::new();
    fixture.create("session", false).await;
    fixture.create("summary", false).await;
    let initial = fixture.snapshots("session").await;
    assert_eq!(initial["snapshots"], json!([]));
    assert!(initial["timeline"]["upstream_id"].is_null());
    let timeline_file = initial["timeline"]["file_name"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(initial["timeline"].get("fields_json").is_none());

    for (index, label) in [(1, "original"), (2, "second")] {
        snapshot_write(&mut fixture, "session", &format!("{label} conversation")).await;
        snapshot_write(&mut fixture, "summary", &format!("{label} summary")).await;
        fixture.snapshot("session").await;
        let map = fixture.snapshots("session").await;
        assert_eq!(map["timeline"]["file_name"], timeline_file);
        assert_eq!(map["timeline"]["upstream_id"], index);
        assert_eq!(map["snapshots"].as_array().unwrap().len(), index as usize);
        assert_eq!(map["snapshots"][index as usize - 1]["snapshot_id"], index);
    }
    snapshot_write(&mut fixture, "session", "departing conversation").await;
    snapshot_write(&mut fixture, "summary", "departing summary").await;
    fixture.restore("session", 1).await;
    snapshot_assert_message(&mut fixture, "session", "original conversation").await;
    snapshot_assert_message(&mut fixture, "summary", "departing summary").await;
    let restored = fixture.snapshots("session").await;
    assert_eq!(restored["timeline"]["file_name"], timeline_file);
    assert_eq!(restored["timeline"]["upstream_id"], 1);
    let snapshots = restored["snapshots"].as_array().unwrap();
    assert_eq!(snapshots.len(), 3);
    assert!(snapshots[0]["upstream_id"].is_null());
    assert_eq!(snapshots[1]["upstream_id"], 1);
    assert_eq!(snapshots[2]["snapshot_id"], 3);
    assert_eq!(snapshots[2]["upstream_id"], 2);
    assert!(
        snapshots
            .iter()
            .all(|item| item.get("fields_json").is_none())
    );
    let files = snapshots
        .iter()
        .map(|item| item["file_name"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(files.len(), 3);
    assert!(!files.contains(timeline_file.as_str()));

    fixture.snapshot("session").await;
    let branched = fixture.snapshots("session").await;
    assert_eq!(branched["snapshots"][3]["snapshot_id"], 4);
    assert_eq!(branched["snapshots"][3]["upstream_id"], 1);
    assert_eq!(branched["timeline"]["upstream_id"], 4);
    assert_eq!(
        &branched["snapshots"].as_array().unwrap()[..3],
        snapshots.as_slice()
    );

    // Restoring the departure snapshot proves it saved the live sequence, not the target.
    fixture.restore("session", 3).await;
    snapshot_assert_message(&mut fixture, "session", "departing conversation").await;
    snapshot_assert_message(&mut fixture, "summary", "departing summary").await;
    assert_eq!(
        fixture.snapshots("session").await["timeline"]["file_name"],
        timeline_file
    );
}

#[tokio::test]
async fn block_snapshot_identifiers_and_restore_targets_are_block_local() {
    let mut fixture = Fixture::new();
    for block in ["session", "notes"] {
        fixture.create(block, false).await;
        snapshot_write(&mut fixture, block, block).await;
        fixture.snapshot(block).await;
    }
    fixture.snapshot("session").await;
    let session = fixture.snapshots("session").await;
    let notes = fixture.snapshots("notes").await;
    assert_eq!(session["timeline"]["upstream_id"], 2);
    assert_eq!(notes["timeline"]["upstream_id"], 1);
    assert_eq!(notes["snapshots"].as_array().unwrap().len(), 1);
    assert_eq!(notes["snapshots"][0]["snapshot_id"], 1);
    assert_ne!(
        session["snapshots"][0]["file_name"],
        notes["snapshots"][0]["file_name"]
    );

    for block in ["missing", "../session", "session.invalid"] {
        assert!(
            fixture
                .host(Host::Snapshot {
                    block: block.into()
                })
                .await
                .is_err()
        );
    }
    // ID 2 exists for session, but must not resolve while restoring notes.
    for id in [0, 2, u64::MAX] {
        assert!(
            fixture
                .host(Host::Restore {
                    block: "notes".into(),
                    id
                })
                .await
                .is_err()
        );
    }
    assert_eq!(fixture.snapshots("notes").await, notes);
    assert_eq!(fixture.snapshots("session").await, session);
    snapshot_assert_message(&mut fixture, "notes", "notes").await;
    snapshot_assert_message(&mut fixture, "session", "session").await;
}

#[tokio::test]
async fn history_sequence_survives_restore_and_edits_do_not_rewrite_history() {
    let mut f = Fixture::new();
    f.create("session", false).await;
    let HostOutput::Message(recorded) = f
        .host(Host::HistoryAppend(
            serde_json::from_value(json!([user("original"), user("two")])).unwrap(),
        ))
        .await
        .unwrap()
    else {
        panic!("recorded messages")
    };
    let first = json!(recorded);
    let seq = first[0]["sequence"].as_u64().unwrap();
    assert!(first[1]["sequence"].as_u64().unwrap() > seq);
    f.value(Host::Set {
        block: "session".into(),
        messages: recorded,
    })
    .await;
    f.snapshot("session").await;
    let mut edited = first.clone();
    edited[0]["content"] = json!("changed");
    f.set("session", edited.clone()).await;
    assert_eq!(json!(f.read("session").await), edited);
    f.restore("session", 1).await;
    let restored = f.read("session").await;
    assert_eq!(json!(restored), first);
    let history = f.history();
    let rows: Vec<_> = history.iter().filter(|r| r.kind == "message").collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].content, "original");
    assert_eq!(rows[0].payload["sequence"], seq);
    assert!(rows[0].source.is_none());
    assert_eq!(rows[1].content, "two");
    let HostOutput::Message(again) = f
        .host(Host::HistoryAppend(
            serde_json::from_value(json!(restored)).unwrap(),
        ))
        .await
        .unwrap()
    else {
        panic!("recorded messages")
    };
    assert_ne!(json!(again)[0]["sequence"], seq);
    assert_eq!(
        f.history().iter().filter(|r| r.kind == "message").count(),
        4
    );
}

#[tokio::test]
async fn inference_converts_supported_message_shapes_and_preserves_history() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    let turn = fixture.start().await;
    let input = json!([
        user("question"),
        {"type": "assistant", "tool_calls": [{"id": "call", "tool_name": "bash", "arguments": "{\"x\":1}"}]},
        {"type": "tool_call", "tool_call_id": "call", "tool_name": "bash", "content": "done", "failed": false},
        {"type": "assistant", "content": "completed fragment"}
    ]);
    let result = fixture
        .call(infer(input, Some(turn.clone())))
        .await
        .unwrap();
    let message = &result[0];
    assert_eq!(message["stop_reason"], "completed");
    assert_eq!(message["content"], "response");
    let records = fixture.inference.lock().unwrap().clone();
    assert_eq!(
        records[0].messages[3],
        InferenceMessage::Assistant {
            extension: None,
            reasoning: None,
            content: Some("completed fragment".into()),
            tool_calls: vec![]
        }
    );
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].messages.len(), 4);
    assert!(
        matches!(&records[0].messages[3], InferenceMessage::Assistant { content, .. } if content.as_deref() == Some("completed fragment"))
    );
    assert!(
        matches!(&records[0].messages[1], InferenceMessage::Assistant { tool_calls, .. } if tool_calls[0].name == "bash" && tool_calls[0].arguments == json!({"x": 1}))
    );
    assert!(
        matches!(&records[0].messages[2], InferenceMessage::Tool { call_id, .. } if call_id == "call")
    );
    drop(records);
    fixture.value(Host::FinishTurn(turn)).await;
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .state(),
        AgentState::Running
    );
}

#[tokio::test]
async fn real_http_unknown_tool_is_preserved_then_fails_current_tool_admission() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        let mut byte = [0];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).await.unwrap();
            header.push(byte[0]);
        }
        let length = String::from_utf8(header)
            .unwrap()
            .to_ascii_lowercase()
            .lines()
            .find_map(|line| {
                line.strip_prefix("content-length:")
                    .map(|value| value.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        let mut body = vec![0; length];
        stream.read_exact(&mut body).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["tools"][0]["function"]["name"], "bash");
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        let trace = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"unknown-call","function":{"name":"unadvertised_tool","arguments":"{\"value\":\"kept\"}"}}]},"finish_reason":"tool_calls"}]})
        );
        stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{trace}", trace.len()).as_bytes()).await.unwrap();
    });
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    fixture.auto_inference.store(false, Ordering::Release);
    let config = fixture.root.path().join("http-models.toml");
    fs::write(&config, format!("[[models]]\nid='test/model'\nmodel='upstream'\nprovider='openai'\napi_type='chat_completions'\nbase_url='{url}'\napi_key='fixture'\ncontext_window='128k'\n")).unwrap();
    fixture
        .app
        .add_plugin(inference_plugin::InferencePlugin::open(&config).unwrap());
    let _ready = fixture.vm("http-driver");
    let turn = fixture.start().await;
    let gateway = fixture.gateway();
    let reply = drive(
        &mut fixture.app,
        gateway.call(
            external(),
            fixture.owner,
            Default::default(),
            infer(json!([user("call the tool")]), Some(turn.clone())),
        ),
    )
    .await
    .unwrap();
    let message = &json!(reply)[0];
    assert_eq!(message["stop_reason"], "tool_calls");
    assert_eq!(message["type"], "assistant");
    assert_eq!(message["tool_calls"][0]["id"], "unknown-call");
    assert_eq!(message["tool_calls"][0]["tool_name"], "unadvertised_tool");
    assert_eq!(
        serde_json::from_str::<Value>(message["tool_calls"][0]["arguments"].as_str().unwrap())
            .unwrap(),
        json!({"value":"kept"})
    );
    let results = fixture
        .call(MessageAction::Execute(
            Arc::new(EffectStep::ToolCall { turn: Some(turn) }),
            reply,
        ))
        .await
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["tool_call_id"], "unknown-call");
    assert_eq!(results[0]["tool_name"], "unadvertised_tool");
    assert_eq!(results[0]["failed"], true);
    assert_eq!(results[0]["content"], "tool is not imported");
    assert!(fixture.tools.lock().unwrap().is_empty());
    server.await.unwrap();
}

#[tokio::test]
async fn tags_and_extensions_roundtrip_history_but_only_extensions_reach_projection() {
    let mut fixture = Fixture::new();
    fixture.auto_inference.store(false, Ordering::Release);
    let opaque = json!({"nested":{"data":[1,null]},"marker":"opaque"});
    let input = json!([
        {"type":"system","content":"system","tag":{"display":1},"extension":opaque},
        {"type":"user","content":"question","tag":{"display":2},"extension":opaque},
        {"type":"assistant","content":"answer","tool_calls":[{"id":"extension-call","tool_name":"visible","arguments":"{}"}],"tag":{"token":"summary","compact":{}},"extension":opaque},
        {"type":"tool_call","tool_call_id":"extension-call","tool_name":"visible","content":"result","failed":false,"tag":{"display":4},"extension":opaque}
    ]);
    let HostOutput::Message(stored) = fixture
        .host(Host::HistoryAppend(serde_json::from_value(input).unwrap()))
        .await
        .unwrap()
    else {
        panic!("history")
    };
    for m in json!(stored).as_array().unwrap() {
        assert_eq!(m["extension"], opaque);
        assert!(m["sequence"].is_u64());
        assert!(m["tag"].is_object());
    }
    let tag = json!({"token":"extension-group"});
    let gateway = fixture.gateway();
    let mut pending = std::pin::pin!(gateway.call(
        external(),
        fixture.owner,
        Default::default(),
        MessageAction::Execute(
            Arc::new(EffectStep::Inference {
                turn: None,
                tag: tag.as_object().cloned()
            }),
            stored
        )
    ));
    assert!(futures_util::poll!(&mut pending).is_pending());
    let recorded = fixture.inference.clone();
    tick_until(&mut fixture.app, || !recorded.lock().unwrap().is_empty()).await;
    let request = fixture.inference.lock().unwrap().last().unwrap().clone();
    assert_eq!(request.messages.len(), 4);
    let projected = serde_json::to_value(&request.messages).unwrap();
    for item in projected.as_array().unwrap() {
        assert_eq!(item["extension"], opaque);
        assert!(item.get("tag").is_none());
        assert!(item.get("sequence").is_none());
    }
    assert!(
        matches!(&request.messages[3],InferenceMessage::Tool{call_id,..}if call_id=="extension-call")
    );
    assert_eq!(request.tag, Some(tag.clone()));
    assert_eq!(projected[2]["content"], "answer");
    let output_extension = json!({"marker":"reply"});
    let mut reply = response();
    reply.extension = Some(output_extension.as_object().unwrap().clone());
    reply.session_extension = Some("session-only-state".into());
    request
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(reply))
        .unwrap();
    let result = drive(&mut fixture.app, &mut pending).await.unwrap();
    let message = &json!(result)[0];
    assert_eq!(message["extension"], output_extension);
    assert_eq!(message["tag"], tag);
    assert!(message.get("session_extension").is_none());

    let HostOutput::Message(saved) = fixture.host(Host::HistoryAppend(result)).await.unwrap()
    else {
        panic!("history")
    };
    assert_eq!(json!(saved)[0]["extension"], output_extension);
    let history = fixture.history();
    assert_eq!(
        history
            .iter()
            .filter(|r| r.kind == "message" && r.payload["extension"] == opaque)
            .count(),
        4
    );
}

#[test]
fn invalid_messages_fail_at_typed_input_boundary() {
    for bad in [
        json!({"type":"assistant","stop_reason":"cancelled"}),
        json!({"type":"unknown"}),
        json!({"type":"assistant","tool_calls":[{"tool_name":"bash","arguments":"{}"}]}),
        json!({"type":"assistant","tool_calls":[{"id":"missing","tool_name":"bash"}]}),
        json!({"type":"inject","messages":[]}),
        json!({"type":"tag","tag":{}}),
        json!({"type":"error","message":"failure"}),
    ]
    .into_iter()
    .chain(
        [Value::Null, json!(1), json!([]), json!("bad")]
            .map(|bad| json!({"type":"user","content":"bad","extension":bad})),
    ) {
        assert!(
            serde_json::from_value(json!([bad]))
                .map(Host::HistoryAppend)
                .is_err(),
            "{bad}"
        );
    }
}

fn assistant(ids: &[&str]) -> Value {
    let calls = ids
        .iter()
        .map(|id| json!({"id":id,"tool_name":"bash","arguments":"{}"}))
        .collect::<Vec<_>>();
    json!([{"type":"assistant","tool_calls":calls}])
}

#[tokio::test]
async fn start_turn_is_idempotent_and_free_calls_never_inherit_it() {
    let mut f = Fixture::new();
    f.add_tool("bash");
    for active in [false, true] {
        if active {
            let first = f.start().await;
            assert_eq!(f.start().await, first);
        }
        let reply = f.call(infer(json!([user("free")]), None)).await.unwrap();
        assert_eq!(reply[0]["stop_reason"], "completed");
        let result = f
            .call(tools(assistant(&["free-tool"]), None))
            .await
            .unwrap();
        assert_eq!(result[0]["failed"], false);
        assert_eq!(result[0]["tool_call_id"], "free-tool");
    }
    let audits = f
        .audits()
        .into_iter()
        .filter(|a| matches!(a.content.as_str(), "inference" | "toolcall"))
        .collect::<Vec<_>>();
    assert_eq!(audits.len(), 4);
    assert!(audits.iter().all(|a| a.turn.is_none()));
    assert_eq!(f.inference_submissions.lock().unwrap().len(), 2);
    assert_eq!(f.tool_submissions.lock().unwrap().len(), 2);
    assert!(f.tools.lock().unwrap().iter().all(|r| r.turn.is_none()));
    assert!(f.inference.lock().unwrap().iter().all(|r| r.turn.is_none()));
    let turn = f.agent().turn().clone();
    f.call(infer(json!([user("bound")]), turn.clone()))
        .await
        .unwrap();
    assert_eq!(f.inference.lock().unwrap().last().unwrap().turn, turn);
    assert_eq!(f.audits().last().unwrap().turn, turn);
}

#[tokio::test]
async fn tool_results_preserve_order_and_return_without_waiting_for_tool_vm_end() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    let expected_turn = fixture.start().await;
    let calls = json!([{"type": "assistant", "tool_calls": [
        {"id": "first", "tool_name": "bash", "arguments": "{\"n\":1}"},
        {"id": "hidden", "tool_name": "private", "arguments": "{}"},
        {"id": "last", "tool_name": "bash", "arguments": "{\"n\":2}"}
    ]}]);
    let results = fixture
        .call(tools(calls, Some(expected_turn.clone())))
        .await
        .unwrap();
    assert_eq!(
        results
            .iter()
            .map(|value| value["tool_call_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["first", "hidden", "last"]
    );
    assert_eq!(results[1]["content"], "tool is not imported");
    assert_eq!(results[1]["failed"], true);
    assert!(
        fixture
            .tools
            .lock()
            .unwrap()
            .iter()
            .all(|request| request.turn.as_ref() == Some(&expected_turn))
    );
    let tasks = fixture
        .app
        .world()
        .get_component::<ToolTasks>(fixture.owner)
        .unwrap();
    assert_eq!(tasks.list().len(), 2);
    assert!(
        tasks
            .list()
            .iter()
            .all(|(_, task)| !task.is_cleanup_complete())
    );
    fixture.value(Host::FinishTurn(expected_turn)).await;
    assert!(
        fixture
            .app
            .world()
            .get_component::<ToolTasks>(fixture.owner)
            .unwrap()
            .list()
            .iter()
            .all(|(_, task)| !task.cancel_token().is_cancelled())
    );
}

#[tokio::test]
async fn batch_collects_forced_abort_and_returned_background_replies_without_losing_bindings() {
    // This exercises MCL event transport and real task reply gates; tool execution is a fixture.
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    let turn = fixture.start().await;
    fixture
        .tool_modes
        .lock()
        .unwrap()
        .insert("pending".into(), ToolMode::Pending);
    let gateway = fixture.gateway();
    let mut pending_reply = std::pin::pin!(gateway.call(
        external(),
        fixture.owner,
        Default::default(),
        tools(
            json!([{"type":"assistant","tool_calls":[
                {"id":"pending","tool_name":"bash","arguments":"{}"},
                {"id":"background","tool_name":"bash","arguments":"{\"background\":true}"}
            ]}]),
            Some(turn.clone())
        )
    ));
    assert!(futures_util::poll!(&mut pending_reply).is_pending());
    let recorded = fixture.tools.clone();
    tick_until(&mut fixture.app, || recorded.lock().unwrap().len() == 2).await;
    assert!(futures_util::poll!(&mut pending_reply).is_pending());
    let requests = recorded.lock().unwrap().clone();
    let tasks = fixture
        .app
        .world()
        .get_component::<ToolTasks>(fixture.owner)
        .unwrap()
        .clone();
    let pending = tasks.get(&requests[0].id).unwrap();
    let background = tasks.get(&requests[1].id).unwrap();
    assert!(!pending.has_returned());
    assert!(background.has_returned());
    fixture
        .app
        .world_mut()
        .agent_abort_turn(fixture.owner, &turn)
        .unwrap();
    assert_eq!(tasks.abort_unreturned(&turn), 1);
    let reply = drive(&mut fixture.app, pending_reply).await.unwrap();
    let results = json!(reply);
    let results = results.as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["tool_call_id"], "pending");
    assert_eq!(results[0]["content"], "Tool call aborted.");
    assert_eq!(results[0]["failed"], true);
    assert_eq!(results[1]["tool_call_id"], "background");
    assert_eq!(results[1]["failed"], false);
    assert!(pending.cancel_token().is_cancelled());
    assert!(!background.cancel_token().is_cancelled());
    fixture.value(Host::FinishTurn(turn)).await;
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .state(),
        AgentState::Running
    );
    assert!(!pending.is_cleanup_complete());
    assert!(tasks.get(&requests[1].id).is_ok());
    fixture.drain().await.unwrap();
    assert_eq!(fixture.agent().operations().active(), 0);
}

#[tokio::test]
async fn malformed_identifiable_arguments_fail_locally_but_ambiguous_batches_never_dispatch() {
    let mut f = Fixture::new();
    f.add_tool("bash");
    let mut batch = assistant(&["first", "bad-json", "last"]);
    batch[0]["tool_calls"][1]["arguments"] = json!("{");
    assert_eq!(
        f.call(infer(batch.clone(), None)).await.unwrap_err().kind,
        "InvalidMessage"
    );
    assert!(f.inference_submissions.lock().unwrap().is_empty());
    let results = f.call(tools(batch, None)).await.unwrap();
    assert_eq!(results.len(), 3);
    for (i, id) in ["first", "bad-json", "last"].iter().enumerate() {
        assert_eq!(results[i]["tool_call_id"], *id);
        assert_eq!(results[i]["tool_name"], "bash");
        assert_eq!(results[i]["failed"], i == 1);
    }
    for input in [
        assistant(&["duplicate", "duplicate"]),
        assistant(&["valid", ""]),
        json!([]),
        json!([user("x")]),
        json!([{"type":"assistant"},{"type":"assistant"}]),
    ] {
        assert_eq!(
            f.call(tools(input, None)).await.unwrap_err().kind,
            "InvalidMessage"
        );
    }
    assert_eq!(f.tool_submissions.lock().unwrap().len(), 2);
    assert!(f.history().iter().all(|r| r.kind != "message"));
    assert_eq!(f.audits().last().unwrap().payload["succeeded"], false);
}

#[tokio::test]
async fn tool_failures_distinguish_failed_messages_from_dispatch_and_cleanup_errors() {
    use tool_core::ToolErrorKind::*;
    for kind in [
        InvalidRequest,
        AgentMissing,
        TaskMissing,
        DuplicateTask,
        AliasMissing,
        InvalidArguments,
        InvalidDefinition,
        ReadFailed,
        Closed,
        SubmitFailed,
        SandboxUnavailable,
        RunnerStartFailed,
        RunnerProtocolFailed,
        ExecutionFailed,
        OutputTooLarge,
        Timeout,
        Cancelled,
        TaskPanicked,
        CleanupFailed,
        AlreadyReturned,
        MissingReturn,
        InputClosed,
        InputFull,
        LogFailed,
    ] {
        let mut fixture = Fixture::new();
        let _ready = fixture.vm("same-vm");
        fixture.add_tool("bash_exec");
        let turn = fixture.start().await;
        *fixture.tool_error.lock().unwrap() = Some(tool_core::ToolError::new(
            kind,
            "shell failed after cleanup",
        ));
        let calls = json!([{"type":"assistant","tool_calls":[{"id":"sleep-call","tool_name":"bash_exec","arguments":"{\"cmd\":\"sleep 11\"}"}]}]);

        let reply = fixture.call(tools(calls, Some(turn.clone()))).await;
        match kind {
            AliasMissing | InvalidArguments | InvalidDefinition | ExecutionFailed
            | OutputTooLarge | Timeout | MissingReturn | AlreadyReturned => {
                let result = reply.unwrap();
                assert_eq!(result.len(), 1);
                assert_eq!(result[0]["tool_call_id"], "sleep-call");
                assert_eq!(result[0]["tool_name"], "bash_exec");
                assert_eq!(result[0]["failed"], true);
                assert!(
                    result[0]["content"]
                        .as_str()
                        .unwrap()
                        .contains("shell failed")
                );
            }
            _ => assert_eq!(reply.unwrap_err().kind, format!("{kind:?}")),
        }
        assert_eq!(fixture.agent().turn().as_ref(), Some(&turn));
        assert_eq!(fixture.agent().state(), AgentState::Running);
        assert_eq!(fixture.drain().await.is_err(), kind == CleanupFailed);
    }
}

#[tokio::test]
async fn tool_batch_waits_for_all_replies_and_prioritizes_cleanup_failures() {
    for (mode, expected) in [
        (ToolMode::WrongCall, "EffectFailed"),
        (ToolMode::WrongAlias, "EffectFailed"),
        (ToolMode::LoseReply, "CleanupFailed"),
        (ToolMode::CleanupFailure, "CleanupFailed"),
    ] {
        let mut f = Fixture::new();
        f.add_tool("bash");
        let turn = f.start().await;
        {
            let mut modes = f.tool_modes.lock().unwrap();
            modes.insert("other".into(), mode);
            modes.insert("pending".into(), ToolMode::Pending);
            if expected == "CleanupFailed" {
                // A preceding association error must not mask a later cleanup failure.
                modes.insert("first".into(), ToolMode::WrongCall);
            }
        }
        let gateway = f.gateway();
        let mut job = std::pin::pin!(gateway.call(
            external(),
            f.owner,
            Default::default(),
            tools(
                assistant(&["first", "other", "pending", "last"]),
                Some(turn.clone())
            )
        ));
        assert!(futures_util::poll!(&mut job).is_pending());
        let calls = f.tools.clone();
        tick_until(&mut f.app, || calls.lock().unwrap().len() == 4).await;
        assert!(futures_util::poll!(&mut job).is_pending());
        let tasks = f.app.world().get_component::<ToolTasks>(f.owner).unwrap();
        assert!(
            tasks
                .get(&calls.lock().unwrap()[3].id)
                .unwrap()
                .has_returned()
        );
        assert_eq!(tasks.abort_unreturned(&turn), 1);
        assert_eq!(drive(&mut f.app, job).await.unwrap_err().kind, expected);
        assert_eq!(f.agent().turn().as_ref(), Some(&turn));
        assert_eq!(f.drain().await.is_err(), expected == "CleanupFailed");
    }
}

#[tokio::test]
async fn reused_call_id_creates_distinct_background_tasks() {
    let mut f = Fixture::new();
    f.add_tool("bash");
    let gateway = f.gateway();
    for _ in 0..2 {
        drive(
            &mut f.app,
            gateway.call_with_id(
                "reused".into(),
                external(),
                f.owner,
                Default::default(),
                tools(assistant(&["same"]), None),
            ),
        )
        .await
        .unwrap();
        f.drain().await.unwrap();
    }
    let tasks = f
        .app
        .world()
        .get_component::<ToolTasks>(f.owner)
        .unwrap()
        .list();
    assert_eq!(tasks.len(), 2);
    assert_ne!(tasks[0].0, tasks[1].0);
    let task = &tasks[0].1;
    let source = MclSource::Entity {
        entity: f.owner,
        address: "/unit/test".into(),
        instance: Some(task.execution_id().into()),
    };
    let read = || gateway.call(source.clone(), f.owner, Default::default(), eval("[]"));
    assert!(drive(&mut f.app, read()).await.unwrap().empty());
    let audits = f.audits();
    assert_eq!(
        audits.last().unwrap().payload["source_instance"],
        task.execution_id()
    );
    task.cancel();
    assert_eq!(
        drive(&mut f.app, read()).await.unwrap_err().kind,
        "SourceInvalid"
    );
    assert_eq!(f.audits().len(), audits.len());
}

#[tokio::test]
async fn live_message_resources_need_no_alias_and_missing_files_fail_evaluation() {
    let mut f = Fixture::new();
    let dir = f.root.path().join("messages/scope/name/dev");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("message.toml"),
        "[[messages]]\ntype='system'\ncontent={file='content.md'}\n",
    )
    .unwrap();
    let file = dir.join("content.md");
    fs::write(&file, "original").unwrap();
    f.create("session", false).await;
    f.set("session", json!([user("stored")])).await;
    let action = "session + @message:scope/name:dev + session";
    let first = f.read(action).await;
    fs::write(&file, "updated").unwrap();
    assert_eq!(
        first,
        [
            user("stored"),
            json!({"type":"system","content":"original"}),
            user("stored")
        ]
    );
    assert_eq!(f.read(action).await[1]["content"], "updated");
    fs::remove_file(file).unwrap();
    assert_eq!(
        f.call(eval(action)).await.unwrap_err().kind,
        "InvalidMessage"
    );
    assert!(Expression::parse("@name").is_err());
    assert!(f.imports.lock().unwrap().is_empty());
    assert!(
        f.audits()
            .iter()
            .all(|r| !r.payload.to_string().contains("scope/name"))
    );
}

#[tokio::test]
async fn wrapper_selection_initializes_missing_components_and_still_requires_real_aliases() {
    let mut fixture = Fixture::new();
    let file = fixture.value(Host::ConfigRead).await;
    let selections = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let captured = selections.clone();
    fixture
        .app
        .world_mut()
        .insert_resource(sandbox_resource_core::SandboxObserverFactory::new(
            move |_| {
                let captured = captured.clone();
                (
                    Arc::new(|_| {}),
                    Arc::new(move |alias| captured.lock().unwrap().push(alias)),
                )
            },
        ));
    assert!(
        !fixture
            .app
            .world()
            .contains_component::<Sandboxes>(fixture.owner)
    );
    assert!(
        !fixture
            .app
            .world()
            .contains_component::<SelectedSandbox>(fixture.owner)
    );

    fixture.value(Host::SetWrapper(None)).await;
    assert_eq!(
        fixture
            .host(Host::SetWrapper(Some("missing".into())))
            .await
            .unwrap_err()
            .kind,
        "AliasMissing"
    );
    let dir = fixture.root.path().join("wrappers/scope/policy/dev");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("main.sh"), "#!/bin/sh\nexec \"$@\"\n").unwrap();
    let tool = fixture.root.path().join("tools/scope/bash/dev");
    fs::create_dir_all(&tool).unwrap();
    fs::write(tool.join("description.md"), "fixture tool").unwrap();
    fs::write(tool.join("input.schema.json"), "{}").unwrap();
    fs::write(tool.join("main.lua"), "function execute() end").unwrap();
    for address in ["wrapper:scope/policy:dev", "tool:scope/missing:dev"] {
        assert_eq!(
            fixture
                .host(Host::ImportTool {
                    address: address.into(),
                    alias: "bash".into()
                })
                .await
                .unwrap_err()
                .kind,
            "ImportDenied"
        );
    }
    fixture
        .value(Host::ImportTool {
            address: "tool:scope/bash:dev".into(),
            alias: "bash".into(),
        })
        .await;
    let wrapper = |alias: &str| Host::ImportWrapper {
        address: "wrapper:scope/policy:dev".into(),
        alias: alias.into(),
    };
    assert_eq!(
        fixture.host(wrapper("bash")).await.unwrap_err().kind,
        "AliasConflict"
    );
    fixture.value(wrapper("safe")).await;
    assert_eq!(
        *fixture.imports.lock().unwrap(),
        ["tool:bash", "wrapper:safe"]
    );
    fixture.value(Host::SetWrapper(Some("safe".into()))).await;
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<SelectedSandbox>(fixture.owner)
            .unwrap()
            .alias
            .as_deref(),
        Some("safe")
    );
    fixture.value(Host::SetWrapper(None)).await;
    assert_eq!(*selections.lock().unwrap(), [Some("safe".into()), None]);
    assert_eq!(fixture.value(Host::ConfigRead).await, file);
}

#[tokio::test]
async fn raw_settings_edits_detect_key_writes_and_do_not_activate_or_audit_secrets() {
    let mut f = Fixture::new();
    let before = f.value(Host::ConfigRead).await;
    let content = "# preserve this\n[execution]\nwrapper = 'not-imported'\n[web]\nkey = 'private-test-value'\n";
    let update = |file: &Value| Host::ConfigUpdate {
        content: content.into(),
        revision: file["revision"].as_str().unwrap().into(),
    };
    assert_eq!(f.value(update(&before)).await, true);
    let after = f.value(Host::ConfigRead).await;
    assert_eq!(after["content"], content);
    assert_ne!(before["revision"], after["revision"]);
    assert!(!f.app.world().contains_component::<SelectedSandbox>(f.owner));
    f.value(Host::ConfigDelete {
        path: "execution.wrapper".into(),
    })
    .await;
    assert_eq!(
        f.host(update(&after)).await.unwrap_err().kind,
        "ConfigConflict"
    );
    assert!(
        f.value(Host::ConfigGet).await["execution"]
            .get("wrapper")
            .is_none()
    );
    let audit = execute_storage(f.storage(), StorageOperation::ReadMclRecords).unwrap();
    assert!(!format!("{audit:?}").contains("private-test-value"));
}

#[tokio::test]
async fn config_preserves_typed_values_and_failed_writes_leave_previous_file() {
    let mut f = Fixture::new();
    let date = toml::Value::Datetime("1979-05-27T07:32:00Z".parse().unwrap());
    for (path, v) in [
        ("tools", json!(["bash", "read_file"])),
        ("limits.tokens", json!(2048)),
        ("limits.enabled", json!(true)),
        ("limits.ratio", json!(0.5)),
        ("literal_date", json!("1979-05-27")),
        ("typed_datetime", json!(date)),
    ] {
        f.value(config(path, v)).await;
    }
    let before = f.value(Host::ConfigGet).await;
    assert_eq!(before["tools"], json!(["bash", "read_file"]));
    assert_eq!(
        before["limits"],
        json!({"tokens":2048,"enabled":true,"ratio":0.5})
    );
    assert_eq!(before["typed_datetime"], json!(date));
    assert_eq!(before["literal_date"], "1979-05-27");
    let path = f.root.path().join("settings.toml");
    let bytes = fs::read(&path).unwrap();
    for action in [
        config("limits.tokens.child", json!(1)),
        config("invalid", Value::Null),
    ] {
        assert_eq!(f.host(action).await.unwrap_err().kind, "ConfigTypeMismatch");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(f.value(Host::ConfigGet).await, before);
    }
    for path in ["limits.tokens", "missing.key"] {
        f.value(Host::ConfigDelete { path: path.into() }).await;
    }
    let after = f.value(Host::ConfigGet).await;
    assert!(after["limits"].get("tokens").is_none());
    assert_eq!(after["limits"]["enabled"], true);
}

#[tokio::test]
async fn queued_config_reads_see_actual_prior_commits_and_ids_are_reserved_until_completion() {
    let mut f = Fixture::new();
    let g = f.gateway();
    let submit = |id: &str, action| {
        g.host_with_id(
            id.to_owned(),
            external(),
            f.owner,
            Default::default(),
            action,
        )
    };
    let (first, duplicate, read1, second, read2) = drive(&mut f.app, async {
        tokio::join!(biased;
            submit("one", config("ordered", json!(1))),
            submit("one", config("ordered", json!(42))),
            submit("read1", Host::ConfigGet),
            submit("two", config("ordered", json!(2))),
            submit("read2", Host::ConfigGet),
        )
    })
    .await;
    first.unwrap();
    second.unwrap();
    assert_eq!(duplicate.unwrap_err().kind, "InvalidRequest");
    assert_eq!(value(read1.unwrap())["ordered"], 1);
    assert_eq!(value(read2.unwrap())["ordered"], 2);
    f.drain().await.unwrap();
    assert!(!f.agent().operations().is_serial());
    drive(&mut f.app, submit("one", Host::ConfigGet))
        .await
        .unwrap();
    assert_eq!(
        f.audits()
            .iter()
            .filter(|r| r.payload["id"] == "one")
            .count(),
        2
    );
}

#[tokio::test]
async fn source_validation_precedes_writes_and_audits_use_real_driver_identity() {
    let mut f = Fixture::new();
    let _ready = f.vm("live-vm");
    let g = f.gateway();
    let driver = |address: &str, id: &str| MclSource::Entity {
        entity: f.owner,
        address: address.into(),
        instance: Some(id.into()),
    };
    for source in [
        driver("/unit/other", "live-vm"),
        driver("/unit/test", "expired"),
        MclSource::External {
            identity: " ".into(),
            cancel: Default::default(),
        },
    ] {
        let error = drive(
            &mut f.app,
            g.host(
                source,
                f.owner,
                Default::default(),
                config("unexpected", json!(true)),
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind, "SourceInvalid");
    }
    assert!(f.history().is_empty());
    let reply = drive(
        &mut f.app,
        g.host_with_id(
            "driver-read".into(),
            driver("/unit/test", "live-vm"),
            f.owner,
            Default::default(),
            Host::ConfigGet,
        ),
    )
    .await
    .unwrap();
    assert!(value(reply).get("unexpected").is_none());
    let audits = f.audits();
    assert_eq!(audits.len(), 1);
    let r = &audits[0];
    assert_eq!(r.source.as_deref(), Some("/unit/test"));
    assert_eq!(r.payload["id"], "driver-read");
    assert_eq!(r.payload["operation"], "config.get");
    assert_eq!(r.payload["source_instance"], "live-vm");
}

#[tokio::test]
async fn audit_failure_after_execution_reports_commit_unknown_and_fails_drain() {
    let mut f = Fixture::new();
    storage_core::close_storage(f.storage()).unwrap();
    let failure = f.host(Host::StartTurn).await.unwrap_err();
    assert_eq!(failure.kind, "CommitUnknown");
    assert!(failure.message.contains("audit"));
    assert!(f.agent().turn().is_some());
    assert_eq!(
        f.drain().await.unwrap_err().kind,
        agent_core::AgentErrorKind::CleanupFailed
    );
}

#[tokio::test]
async fn ready_wake_and_send_use_the_agent_wait_slot_without_a_vm() {
    let mut f = Fixture::new();
    f.restart_agent();
    f.value(Host::Ready).await;
    assert_eq!(f.agent().state(), AgentState::Running);
    assert!(!f.app.world().contains_component::<DriverLuaVm>(f.owner));
    f.value(Host::Wake).await;
    let slot = f.agent().wake_slot();
    drive(&mut f.app, agent_core::AgentWakeSlot::wait(slot))
        .await
        .unwrap();
    f.create("pending", true).await;
    for invalid in [
        json!([]),
        json!([{"type":"assistant"}]),
        json!([{"type":"user","content":"forged","sequence":1}]),
    ] {
        assert!(
            f.host(Host::Send(serde_json::from_value(invalid).unwrap()))
                .await
                .is_err()
        );
    }
    let mut wait = std::pin::pin!(agent_core::AgentWakeSlot::wait(f.agent().wake_slot()));
    assert!(futures_util::poll!(&mut wait).is_pending());
    f.value(Host::Send(
        serde_json::from_value(json!([user("hello")])).unwrap(),
    ))
    .await;
    drive(&mut f.app, wait).await.unwrap();
    assert_eq!(f.read("pending").await, [user("hello")]);
}

#[tokio::test]
async fn model_set_updates_runtime_and_publishes_without_changing_settings() {
    let mut fixture = Fixture::new();
    let published = Arc::new(Mutex::new(Vec::<Option<PublicModelInfo>>::new()));
    let observed = published.clone();
    fixture
        .app
        .world_mut()
        .remove_component::<AgentInferenceConfig>(fixture.owner);
    fixture
        .app
        .world_mut()
        .insert_resource(ModelObserverFactory::new(move |_| {
            let observed = observed.clone();
            Arc::new(move |info| observed.lock().unwrap().push(info))
        }));
    let route = ModelRoute {
        model: "upstream-model".into(),
        provider: "openai".into(),
        api_type: "responses".into(),
        base_url: "https://example.com/v1".into(),
        api_key: "fixture-key".into(),
        provider_config: None,
        context_window_tokens: 8192,
        thinking: None,
        reasoning_effort: None,
    };
    fixture
        .app
        .world_mut()
        .insert_resource(ModelRoutes::new(std::collections::BTreeMap::from([(
            "selected".into(),
            route,
        )])));
    let before = fixture.value(Host::ConfigGet).await;
    for temperature in [0.25, 0.75] {
        let model = json!({
            "model":"selected", "temperature":temperature, "top_p":0.9,
            "max_output_tokens":256, "stop":["END"]
        });
        assert_eq!(fixture.value(Host::SetModel(model)).await, true);
        let config = fixture
            .app
            .world()
            .get_component::<AgentInferenceConfig>(fixture.owner)
            .unwrap();
        assert_eq!(config.parameters.model, "selected");
        assert_eq!(config.parameters.temperature, Some(temperature));
        assert_eq!(config.parameters.top_p, Some(0.9));
        assert_eq!(config.parameters.max_output_tokens, Some(256));
        assert_eq!(config.parameters.stop, vec!["END"]);
        assert_eq!(fixture.value(Host::ConfigGet).await, before);
    }
    {
        let values = published.lock().unwrap();
        assert_eq!(values.len(), 2);
        for value in values.iter() {
            let info = value.as_ref().unwrap();
            assert_eq!(info.id, "selected");
            assert_eq!(info.model, "upstream-model");
            assert_eq!(info.context_window_tokens, 8192);
        }
    }
    assert_eq!(
        fixture
            .host(Host::SetModel(json!({"model":"missing"})))
            .await
            .unwrap_err()
            .kind,
        "StateRejected"
    );
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<AgentInferenceConfig>(fixture.owner)
            .unwrap()
            .parameters
            .model,
        "selected"
    );
    assert_eq!(published.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn concurrent_inference_reserves_id_but_does_not_block_config_or_other_agents() {
    let mut fixture = Fixture::new();
    fixture.auto_inference.store(false, Ordering::Release);
    let g = fixture.gateway();
    let mut job = std::pin::pin!(g.call_with_id(
        "active".into(),
        external(),
        fixture.owner,
        Default::default(),
        infer(json!([user("hello")]), None)
    ));
    assert!(futures_util::poll!(&mut job).is_pending());
    let recorded = fixture.inference.clone();
    tick_until(&mut fixture.app, || !recorded.lock().unwrap().is_empty()).await;
    let workspace = fixture
        .app
        .world()
        .get_component::<Agent>(fixture.owner)
        .unwrap()
        .workspace();
    let other = fixture.app.world_mut().spawn();
    fixture.app.world_mut().insert_component(
        other,
        Agent::new(
            workspace,
            workspace,
            "other-task".into(),
            fixture.root.path().to_owned(),
        ),
    );
    let shared_storage = fixture
        .app
        .world()
        .get_component::<AgentStorage>(fixture.owner)
        .unwrap()
        .clone();
    fixture
        .app
        .world_mut()
        .insert_component(other, shared_storage);

    let submit = |target| {
        g.host_with_id(
            "active".into(),
            external(),
            target,
            Default::default(),
            Host::ConfigGet,
        )
    };
    drive(&mut fixture.app, submit(other)).await.unwrap();
    assert_eq!(
        drive(&mut fixture.app, submit(fixture.owner))
            .await
            .unwrap_err()
            .kind,
        "InvalidRequest"
    );
    fixture.value(config("ordered", json!(true))).await;
    assert!(futures_util::poll!(&mut job).is_pending());
    let req = recorded.lock().unwrap()[0].clone();
    req.reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(response()))
        .unwrap();
    drive(&mut fixture.app, job).await.unwrap();
    fixture.drain().await.unwrap();
    assert_eq!(
        value(
            drive(&mut fixture.app, submit(fixture.owner))
                .await
                .unwrap()
        )["ordered"],
        true
    );
}

#[tokio::test]
async fn closing_queue_cancels_domain_but_waits_for_real_reply_before_drain() {
    let mut f = Fixture::new();
    f.auto_inference.store(false, Ordering::Release);
    let g = f.gateway();
    let mut job = std::pin::pin!(g.call(
        external(),
        f.owner,
        Default::default(),
        infer(json!([user("hello")]), None)
    ));
    assert!(futures_util::poll!(&mut job).is_pending());
    let recorded = f.inference.clone();
    tick_until(&mut f.app, || !recorded.lock().unwrap().is_empty()).await;
    let req = recorded.lock().unwrap()[0].clone();
    let queue = f.agent().operations().clone();
    queue.close();
    assert!(req.cancel.is_cancelled());
    assert_eq!(
        f.host(config("unexpected", json!(true)))
            .await
            .unwrap_err()
            .kind,
        "StateRejected"
    );
    let mut drain = std::pin::pin!(queue.drain());
    assert!(futures_util::poll!(&mut drain).is_pending());
    req.reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(InferenceResponse::empty_completed()))
        .unwrap();
    drive(&mut f.app, job).await.unwrap();
    drive(&mut f.app, drain).await.unwrap();
    let StorageValue::Config(config) =
        execute_storage(f.storage(), StorageOperation::ReadConfig).unwrap()
    else {
        panic!("config")
    };
    assert!(!config.contains_key("unexpected"));
}

fn attach_worker(
    f: &mut Fixture,
    request: &InferenceRequest,
) -> (InferenceHandle, oneshot::Sender<()>) {
    let (release, waiting) = oneshot::channel();
    let handle = attached_inference(
        InferenceHandle {
            request_id: request.id.clone(),
            turn: request.turn.clone(),
            cancel: Default::default(),
            stop_stream: Arc::new(|| {}),
            task: Arc::new(InferenceTaskState::default()),
            source_alive: Arc::new(AtomicBool::new(true)),
        },
        tokio::spawn(async move {
            waiting.await.unwrap();
        }),
    );
    f.app
        .world_mut()
        .get_component_mut::<ActiveInference>(f.owner)
        .unwrap()
        .current = Some(handle.clone());
    (handle, release)
}

#[tokio::test]
async fn inference_failure_does_not_finish_the_turn_and_finish_waits_for_cleanup() {
    use InferenceErrorKind::*;
    for kind in [
        RequestFailed,
        ResponseStatus,
        ProviderError,
        Timeout,
        CleanupFailed,
    ] {
        let mut f = Fixture::new();
        f.auto_inference.store(false, Ordering::Release);
        let turn = f.start().await;
        let g = f.gateway();
        let mut job = std::pin::pin!(g.call(
            external(),
            f.owner,
            Default::default(),
            infer(json!([user("question")]), Some(turn.clone()))
        ));
        assert!(futures_util::poll!(&mut job).is_pending());
        let recorded = f.inference.clone();
        tick_until(&mut f.app, || !recorded.lock().unwrap().is_empty()).await;
        let request = recorded.lock().unwrap()[0].clone();
        let (worker, release) = attach_worker(&mut f, &request);
        let mut failure = InferenceError::new(kind, "safe failure");
        failure.details = Some(json!({"retryable":kind==ProviderError}));
        request
            .reply
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(Err(failure.clone()))
            .unwrap();
        let error = drive(&mut f.app, job).await.unwrap_err();
        assert_eq!(error.kind, format!("{kind:?}"));
        assert_eq!(error.request_id.as_ref(), Some(&request.id));
        assert_eq!(error.message, "safe failure");
        assert_eq!(error.details, failure.details);
        assert_eq!(
            error.retryable,
            matches!(kind, RequestFailed | Timeout | ProviderError)
        );
        assert_eq!(f.agent().turn().as_ref(), Some(&turn));
        assert_eq!(f.drain().await.is_err(), kind == CleanupFailed);
        let mut finish = std::pin::pin!(g.host(
            external(),
            f.owner,
            Default::default(),
            Host::FinishTurn(turn.clone())
        ));
        assert!(futures_util::poll!(&mut finish).is_pending());
        let queue = f.agent().operations().clone();
        tick_until(&mut f.app, || queue.active() == 1).await;
        assert!(!queue.is_serial());
        f.value(Host::ConfigGet).await;
        assert!(futures_util::poll!(&mut finish).is_pending());
        assert!(!worker.is_finished());
        assert_eq!(f.agent().state(), AgentState::Running);
        worker.cancel();
        assert!(worker.cancel.is_cancelled());
        if kind == Timeout {
            f.app.world_mut().agent_abort_turn(f.owner, &turn).unwrap();
            f.app
                .world_mut()
                .agent_set_turn(f.owner, Some("replacement".into()))
                .unwrap();
        }
        release.send(()).unwrap();
        let result = drive(&mut f.app, finish).await;
        if kind == Timeout {
            assert_eq!(result.unwrap_err().kind, "StateRejected");
            assert_eq!(f.agent().turn().as_deref(), Some("replacement"));
        } else {
            result.unwrap();
            assert!(f.agent().turn().is_none());
        }
        assert!(worker.is_finished());
        assert_eq!(f.drain().await.is_err(), kind == CleanupFailed);
    }
}

#[tokio::test]
async fn finishing_a_turn_does_not_wait_for_or_remove_unbound_inference() {
    let mut fixture = Fixture::new();
    let turn = fixture.start().await;
    let (tx, rx) = oneshot::channel();
    let cancel = CancellationToken::new();
    let handle = attached_inference(
        InferenceHandle {
            request_id: "free-running".into(),
            turn: None,
            cancel: cancel.clone(),
            stop_stream: Arc::new(|| {}),
            task: Arc::new(InferenceTaskState::default()),
            source_alive: Arc::new(AtomicBool::new(true)),
        },
        tokio::spawn(async move {
            rx.await.unwrap();
        }),
    );
    fixture
        .app
        .world_mut()
        .get_component_mut::<ActiveInference>(fixture.owner)
        .unwrap()
        .current = Some(handle.clone());
    fixture.value(Host::FinishTurn(turn)).await;
    assert!(!cancel.is_cancelled());
    assert!(!handle.is_finished());
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<ActiveInference>(fixture.owner)
            .unwrap()
            .current
            .as_ref()
            .unwrap()
            .request_id,
        "free-running"
    );
    tx.send(()).unwrap();
    handle.wait_finished().await.unwrap();
}

fn workspace_database(root: &std::path::Path) -> workspace_core::WorkspaceDatabase {
    for name in ["normal", "temporary", "archived"] {
        fs::create_dir_all(root.join("agents").join(name)).unwrap();
    }
    workspace_core::WorkspaceDatabase::create(
        root.join("workspace.sqlite"),
        workspace_core::WorkspaceMetadata {
            address: "/unit".into(),
            alias: "test".into(),
            project_root: root.to_owned(),
        },
    )
    .unwrap()
}

#[tokio::test]
async fn bundled_driver_records_recoverable_errors_but_stops_on_unconfirmed_cleanup() {
    let source =
        include_str!("../../../../resources/agent-drivers/margatroid/assistant/dev/main.lua");
    for kind in [
        InferenceErrorKind::ResponseStatus,
        InferenceErrorKind::CleanupFailed,
        InferenceErrorKind::RequestFailed,
        InferenceErrorKind::Timeout,
    ] {
        let mut fixture = Fixture::new();
        fixture
            .app
            .world_mut()
            .remove_component::<AgentInferenceConfig>(fixture.owner);
        fixture
            .app
            .world_mut()
            .insert_resource(inference_core::ModelObserverFactory::new(|_| {
                Arc::new(|_| {})
            }));
        fixture.auto_inference.store(false, Ordering::Release);
        fixture.app.add_plugin(LuaRuntimePlugin::new());
        let exited = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let signal = exited.clone();
        fixture.app.add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(move |world: &mut core_plugin::World| {
                if world
                    .event_reader::<lua_runtime_core::DriverLuaVmExited>()
                    .into_iter()
                    .next()
                    .is_some()
                {
                    signal.store(true, Ordering::Release);
                }
            })
            .on::<lua_runtime_core::DriverLuaVmExited>(),
        );

        tool_plugin::install_lua_services(&mut fixture.app);
        let services = fixture
            .app
            .world()
            .get_resource::<LuaServices>()
            .unwrap()
            .clone();
        fixture.app.world_mut().insert_resource(LuaServices::new(
            move |identity, method, arguments| {
                let services = services.clone();
                Box::pin(async move {
                    match method.as_str() {
                        "agent_create" => Ok(json!({"address":"/unit/test"})),
                        "task_return_result" | "tools_register" => Ok(json!({})),
                        "task_receive" => {
                            std::future::pending::<Result<Value, LuaRuntimeError>>().await
                        }
                        _ => services.call(identity, method, arguments).await,
                    }
                })
            },
        ));
        fixture
            .app
            .world_mut()
            .insert_resource(inference_core::ModelRoutes::new(
                std::collections::BTreeMap::from([(
                    "test/model".into(),
                    ModelRoute {
                        model: "test".into(),
                        provider: "test".into(),
                        api_type: "chat_completions".into(),
                        base_url: "http://unused".into(),
                        api_key: String::new(),
                        provider_config: None,
                        context_window_tokens: 4096,
                        thinking: None,
                        reasoning_effort: None,
                    },
                )]),
            ));
        let workspace = fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .workspace();
        fixture.app.world_mut().insert_component(
            workspace,
            workspace_core::Workspace::new(
                fixture.root.path().to_owned(),
                workspace_database(fixture.root.path()),
            ),
        );
        // Run the bundled initialization list; fake only resource imports and inference.
        let initial: Value = toml::from_str(include_str!(
            "../../../../resources/agent-drivers/margatroid/assistant/dev/setting.toml"
        ))
        .unwrap();
        for (key, v) in initial.as_object().unwrap() {
            fixture.value(config(key, v.clone())).await;
        }
        let resources =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../resources");
        fixture
            .app
            .world_mut()
            .insert_resource(address::ResourceRoots::new(resources));
        fixture.restart_agent();
        let context = LuaValue::from_json(json!({"workspace": {"address":"/unit"}})).unwrap();
        let argument =
            LuaValue::from_json(json!({"node_name":"test", "alias":"Bundled fixture", "path":"."}))
                .unwrap();
        let environment = LuaEnvironment {
            globals: std::collections::BTreeMap::from([
                ("execution_context".into(), LuaBinding::Value(context)),
                ("argument".into(), LuaBinding::Value(argument)),
            ]),
            modules: Default::default(),
        };
        let (sender, mut started) = oneshot::channel();
        fixture.app.world().send_event(StartDriverLuaVm {
            owner: fixture.owner,
            workspace,
            program: LuaProgram {
                source: source.to_owned(),
                origin: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../resources/agent-drivers/margatroid")
                    .join("assistant")
                    .join("dev/main.lua"),
            },
            environment,
            reply: Arc::new(Mutex::new(Some(sender))),
        });
        let instance = drive(&mut fixture.app, &mut started)
            .await
            .unwrap()
            .unwrap();
        // Model selection belongs to the caller after the main Driver is ready.
        assert!(
            fixture
                .app
                .world()
                .get_component::<AgentInferenceConfig>(fixture.owner)
                .is_none()
        );
        assert_eq!(fixture.agent().state(), AgentState::Running);
        fixture
            .value(Host::SetModel(json!({"model":"test/model"})))
            .await;
        let waiting = fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .wake_slot();
        tick_until(&mut fixture.app, || waiting.lock().unwrap().is_waiting()).await;
        fixture
            .value(Host::Send(
                serde_json::from_value(json!([user("hello")])).unwrap(),
            ))
            .await;
        let recorded = fixture.inference.clone();
        tick_until(&mut fixture.app, || !recorded.lock().unwrap().is_empty()).await;
        let request = recorded.lock().unwrap()[0].clone();
        assert!(request.tag.as_ref().unwrap()["token"].is_string());
        let (active, release) = attach_worker(&mut fixture, &request);
        request
            .reply
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(Err(InferenceError::new(kind, "safe inference failure")))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        if kind == InferenceErrorKind::CleanupFailed {
            // Fatal failures must not trigger further history writes or a retry. The
            // runtime joins an exited Driver itself before removing the VM component.
            while fixture
                .app
                .world()
                .contains_component::<DriverLuaVm>(fixture.owner)
            {
                fixture.app.tick();
                assert!(Instant::now() < deadline, "Driver cleanup did not settle");
                tokio::task::yield_now().await;
            }
            assert!(exited.load(Ordering::Acquire));
            assert_eq!(recorded.lock().unwrap().len(), 1);
            let audits = fixture.audits();
            let last = audits.last().unwrap();
            assert_eq!(last.payload["operation"], "inference");
            assert_eq!(last.payload["id"], request.id);
            assert_eq!(last.payload["error"], "CleanupFailed");
            assert!(
                !fixture
                    .history()
                    .iter()
                    .any(|r| r.payload["type"] == "error")
            );
            let logs = storage_core::read_agent_logs(fixture.storage(), None, 100).unwrap();
            assert!(logs.iter().any(|log| log.record.stage == "execute"
                && log.record.message.contains("safe inference failure")));
            release.send(()).unwrap();
            active.wait_finished().await.unwrap();
            assert!(fixture.drain().await.is_err());
            continue;
        }
        loop {
            fixture.app.tick();
            if fixture
                .history()
                .iter()
                .any(|record| record.kind == "message" && record.payload["type"] == "error")
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "Driver did not record inference error"
            );
            tokio::task::yield_now().await;
        }
        assert!(!exited.load(Ordering::Acquire));
        assert_eq!(
            fixture
                .app
                .world()
                .get_component::<Agent>(fixture.owner)
                .unwrap()
                .state(),
            AgentState::Running
        );
        assert_eq!(fixture.agent().turn(), &request.turn);
        let history = fixture.history();
        let error = history
            .iter()
            .find(|r| r.kind == "message" && r.payload["type"] == "error")
            .unwrap();
        assert_eq!(error.payload["code"], format!("{kind:?}"));
        assert_eq!(error.payload["request_id"], request.id);
        assert_eq!(
            error.payload["tag"]["token"],
            request.tag.as_ref().unwrap()["token"]
        );
        assert_eq!(error.payload["message"], "safe inference failure");
        assert!(!active.cancel.is_cancelled());
        assert!(!active.is_finished());
        release.send(()).unwrap();
        active.wait_finished().await.unwrap();
        fixture.auto_inference.store(true, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(10);
        while fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .turn()
            .is_some()
        {
            fixture.app.tick();
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let retry = matches!(
            kind,
            InferenceErrorKind::RequestFailed | InferenceErrorKind::Timeout
        );
        assert_eq!(recorded.lock().unwrap().len(), if retry { 2 } else { 1 });
        let logs = storage_core::read_agent_logs(fixture.storage(), None, 100).unwrap();
        assert!(
            logs.iter()
                .any(|log| log.record.message == "safe inference failure"
                    && log.record.stage == "script")
        );
        assert!(!exited.load(Ordering::Acquire));
        let (sender, mut stopped) = oneshot::channel();
        fixture.app.world().send_event(StopDriverLuaVm {
            instance,
            reply: Arc::new(Mutex::new(Some(sender))),
        });
        drive(&mut fixture.app, &mut stopped)
            .await
            .unwrap()
            .unwrap();
    }
}

#[tokio::test]
async fn history_records_are_distinct_from_messages_and_invalid_records_do_not_append() {
    let mut f = Fixture::new();
    let turn = f.start().await;
    for entry in [
        json!({"type":"tag","tag":{"token":"group"}}),
        json!({"type":"error","code":"Timeout","message":"private failure","tag":{"token":"group"}}),
    ] {
        f.value(Host::Record(entry)).await;
    }
    for invalid in [
        user("not a diagnostic"),
        json!({"type":"tag","sequence":1,"tag":{}}),
        json!({"type":"error","message":false}),
    ] {
        assert_eq!(
            f.host(Host::Record(invalid)).await.unwrap_err().kind,
            "InvalidRecord"
        );
    }
    let records: Vec<_> = f
        .history()
        .into_iter()
        .filter(|r| r.kind == "message")
        .collect();
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].payload["type"], "tag");
    assert_eq!(records[1].payload["type"], "error");
    for r in records {
        assert_eq!(r.turn.as_ref(), Some(&turn));
        assert_eq!(r.payload["tag"]["token"], "group");
    }
    let audits: Vec<_> = f
        .audits()
        .into_iter()
        .filter(|r| r.payload["operation"] == "history.record")
        .collect();
    assert_eq!(audits.len(), 5);
    for (i, r) in audits.iter().enumerate() {
        assert_eq!(r.payload["succeeded"], i < 2);
        assert!(!r.payload.to_string().contains("private failure"));
    }
}

#[tokio::test]
async fn late_inference_failure_does_not_finish_a_replacement_turn() {
    let mut f = Fixture::new();
    f.auto_inference.store(false, Ordering::Release);
    let turn = f.start().await;
    let gateway = f.gateway();
    let mut job = std::pin::pin!(gateway.call(
        external(),
        f.owner,
        Default::default(),
        infer(json!([user("question")]), Some(turn.clone()))
    ));
    assert!(futures_util::poll!(&mut job).is_pending());
    let recorded = f.inference.clone();
    tick_until(&mut f.app, || !recorded.lock().unwrap().is_empty()).await;
    let request = recorded.lock().unwrap()[0].clone();
    f.app.world_mut().agent_abort_turn(f.owner, &turn).unwrap();
    let next = f.start().await;
    assert_ne!(turn, next);
    request
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Err(InferenceError::new(
            InferenceErrorKind::Timeout,
            "late failure",
        )))
        .unwrap();
    assert_eq!(drive(&mut f.app, job).await.unwrap_err().kind, "Timeout");
    assert_eq!(f.agent().turn().as_ref(), Some(&next));
    assert_eq!(f.audits().last().unwrap().turn.as_ref(), Some(&turn));
}
