mod common;
#[path = "common/plan.rs"]
mod plan;
use wrapper_resource_core::{ImportWrapper, SelectedWrapper, Wrappers};
#[path = "common/runner.rs"]
mod runner_path;

use address::WorldAddressExt;
use agent_core::{Agent, AgentState, WorldAgentExt};
use execution_core::{
    ExecutionGateway, ExecutionSource, Expression, HostAction as Host, HostOutput, Invocation,
    MessageAction, MessageFailure,
};
use inference_core::*;
use lua_runtime_core::*;
use sekaio::{App, Entity, World};
use sekaio_runtime_core::WorldEventExt;
use serde_json::{Value, json};
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use storage_core::{AgentStorage, StorageOperation, StorageValue, execute_storage, open_storage};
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
    app: plan::Host,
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
        Self::with_plan(|_, _| {})
    }
    fn with_plan(configure: impl FnOnce(&mut plan::Plan, &std::path::Path)) -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut app = plan::Plan::new();
        app.execution();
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
        app.update.add_system(
            sekaio::system(move |world: &mut World| {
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
        app.update.add_system(
            sekaio::system(move |world: &mut World| {
                // A real ToolPlugin must own the original reply, including Registered
                // calls made by the bundled Driver, not just its Path launch.
                if world.contains_resource::<tool_plugin::ToolPlugin>() {
                    return;
                }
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
                        panic!("path calls require the real ToolPlugin");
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
        app.update.add_system(
            sekaio::system(move |world: &mut World| {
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
                        .insert(request.alias, request.material.into_inner())
                        .unwrap();
                    if let Some(sender) = request.reply.lock().unwrap().take() {
                        let _ = sender.send(Ok(()));
                    }
                }
                for request in world
                    .event_reader::<ImportWrapper>()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    recorded
                        .lock()
                        .unwrap()
                        .push(format!("wrapper:{}", request.alias));
                    if !world.contains_component::<Wrappers>(request.owner) {
                        world.insert_component(request.owner, Wrappers::new(Arc::new(|_| {})));
                        if world
                            .get_component::<wrapper_resource_core::SelectedWrapper>(request.owner)
                            .is_none()
                        {
                            world.insert_component(
                                request.owner,
                                wrapper_resource_core::SelectedWrapper::new(None, Arc::new(|_| {})),
                            );
                        }
                    }
                    world
                        .get_component_mut::<Wrappers>(request.owner)
                        .unwrap()
                        .insert(request.alias, request.material.into_inner());
                    if let Some(sender) = request.reply.lock().unwrap().take() {
                        let _ = sender.send(Ok(()));
                    }
                }
            })
            .on::<ImportTool>()
            .on::<ImportWrapper>(),
        );
        configure(&mut app, root.path());
        Self {
            app: app.finish(),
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

    fn gateway(&self) -> ExecutionGateway {
        self.app
            .world()
            .get_resource::<ExecutionGateway>()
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
        let messages = result.materialize().unwrap();
        Ok(messages.items().iter().map(|m| json!(m)).collect())
    }

    async fn read(&mut self, text: &str) -> Vec<Value> {
        self.call(eval(text)).await.unwrap()
    }

    async fn create(&mut self, block: &str) {
        self.value(Host::Create {
            blocks: vec![block.into()],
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

    async fn snapshots(&mut self) -> Value {
        self.value(Host::Snapshots).await
    }

    async fn snapshot(&mut self, name: Option<&str>) {
        self.value(Host::Snapshot {
            name: name.map(str::to_owned),
        })
        .await;
    }

    async fn restore(&mut self, id: u64) {
        self.value(Host::Restore { id }).await;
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

    fn bind_creator(&mut self) -> tool_core::ToolTaskInput {
        let tasks = ToolTasks::new();
        let (sender, _reply) = oneshot::channel();
        let (task, input) = ToolTaskHandle::new(
            &ToolExecutionLimits::default(),
            "create".into(),
            "assistant".into(),
            sender,
            tasks.update_context(),
            None,
            test_finish(),
        )
        .unwrap();
        let old = self.agent();
        let parent = old.parent();
        let agent = Agent::new(
            old.workspace(),
            parent,
            old.task_id().to_owned(),
            old.project_root().to_owned(),
        )
        .with_creator_execution_id(task.execution_id().to_owned());
        tasks.register(agent.task_id().to_owned(), task).unwrap();
        self.app.world_mut().insert_component(parent, tasks);
        self.app.world_mut().insert_component(self.owner, agent);
        input
    }
}

fn external() -> ExecutionSource {
    ExecutionSource::External {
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
        Arc::new(Invocation::Inference { turn, tag: None }),
        serde_json::from_value(input).unwrap(),
    )
}
fn tools(input: Value, turn: Option<String>) -> MessageAction {
    MessageAction::Execute(
        Arc::new(Invocation::ToolCall { turn }),
        serde_json::from_value(input).unwrap(),
    )
}
fn config(path: &str, value: Value) -> Host {
    Host::ConfigSet {
        path: path.into(),
        value,
    }
}
fn page_contents(mut rows: Vec<Value>) -> Vec<Value> {
    for row in &mut rows {
        let ms = row
            .as_object_mut()
            .unwrap()
            .remove("created_at_ms")
            .unwrap();
        assert!(ms.as_u64().unwrap() > 0);
    }
    rows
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

// A controlled workload for comparing repeated inference projection across releases.
// No provider credentials or network: the fixture owns and drains every reply.
#[tokio::test]
async fn fragmented_history_projects_bounded_ranges_without_changing_the_page() {
    let mut f = Fixture::with_plan(|app, root| {
        let config = root.join("projection.toml");
        fs::write(&config, "models=[]\n").unwrap();
        app.world_mut()
            .insert_resource(client_core::Clients::default());
        app.inference(&config);
    });

    let ranges = (0..512).map(|i| [i, 1]).collect::<Vec<_>>();
    // SHA-256 of the answer content and 512 reasoning bytes, respectively.
    let guard = json!({"calls":[],"content":"0db52f4076c082518412afd3dd3576e2cb0c63703fd7fed5e23ade60efef31d9","reasoning":"64164443bb63e338ef1cfdb12a57117cd1212270cc935a798f6e8a665cdf4659"});
    let extension = json!({"version":1,"provider":"openai","api":"responses","model":"m","scope":"scope","prefix":"prefix","guard":guard,
        "items":[{"type":"reasoning","reasoning_segments":ranges,"summary_parts":{"0":{"type":"summary_text","segments":ranges}}}]});
    let original = json!({"type":"assistant","content":"answer","reasoning":"x".repeat(512),"tool_calls":[],"extension":extension});
    let page = serde_json::from_value(json!([original])).unwrap();
    let (count, rounds) = if std::env::var_os("MARGATROID_MEMORY_STRESS").is_some() {
        (360, 20)
    } else {
        (33, 2)
    };
    storage_core::with_pages(f.storage(), |p| {
        p.create_block("fragmented")?;
        for _ in 0..count {
            p.append("fragmented", &p.save(&page)?)?;
        }
        Ok(())
    })
    .unwrap();
    let gateway = f.gateway();
    let target = f.owner;
    let input = drive(
        &mut f.app,
        gateway.call(external(), target, Default::default(), eval("fragmented")),
    )
    .await
    .unwrap();
    assert!(!input.is_materialized());
    for _ in 0..rounds {
        let step = Arc::new(Invocation::Inference {
            turn: None,
            tag: None,
        });
        f.call(MessageAction::Execute(step, input.clone()))
            .await
            .unwrap();
        f.drain().await.unwrap();
        let observed = f.inference.lock().unwrap().pop().unwrap();
        assert_eq!(observed.messages.len(), count);
        for msg in &observed.messages {
            let InferenceMessage::Assistant {
                extension: Some(ext),
                ..
            } = msg
            else {
                panic!("missing assistant metadata")
            };
            let item = &ext["items"][0];
            assert_eq!(item["reasoning_segments"], json!([[0, 512]]));
            assert_eq!(item["summary_parts"]["0"]["segments"], json!([[0, 512]]));
        }
        f.inference_submissions.lock().unwrap().clear();
    }
    assert_eq!(page_contents(f.read("fragmented[len-1]").await), [original]);
}

#[tokio::test]
async fn invocation_freezes_expression_before_clear_but_does_not_hold_the_lane_for_the_reply() {
    let mut f = Fixture::new();
    f.auto_inference.store(false, Ordering::Release);
    f.create("context").await;
    f.set("context", json!([user("original")])).await;
    let g = f.gateway();
    let mut invoke = std::pin::pin!(g.host(
        external(),
        f.owner,
        Default::default(),
        Host::Invoke {
            step: Invocation::Inference {
                turn: None,
                tag: None
            },
            input: execution_core::MessageInput::Expression(Expression::parse("context").unwrap()),
        }
    ));
    assert!(futures_util::poll!(&mut invoke).is_pending());
    f.host(Host::Clear {
        block: "context".into(),
    })
    .await
    .unwrap();
    assert!(f.read("context").await.is_empty());
    assert!(futures_util::poll!(&mut invoke).is_pending());
    let req = f.inference.lock().unwrap()[0].clone();
    assert_eq!(json!(req.messages)[0]["content"], "original");
    req.reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(response()))
        .unwrap();
    let HostOutput::Message(output) = drive(&mut f.app, invoke).await.unwrap() else {
        panic!()
    };
    assert_eq!(output.len(), 1);
    f.drain().await.unwrap();
}

#[tokio::test]
async fn typed_gateway_uses_agent_queue_storage_and_domain_replies() {
    let mut f = Fixture::new();
    f.create("typed").await;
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
    let mut result = input;
    for name in ["inference", "toolcall"] {
        let HostOutput::Message(output) = f.host(Host::Invoke {
            step: Invocation::parse(name, Default::default()).unwrap(),
            input: execution_core::MessageInput::Messages(result),
        }).await.unwrap() else { panic!("expected messages") };
        result = output;
    }
    assert!(result.empty());
    assert_eq!(f.inference.lock().unwrap().len(), 1);
    let queue = f.agent().operations().clone();
    f.drain().await.unwrap();
    assert_eq!((queue.pending(), queue.active()), (0, 0));
    f.app.begin_drain();
    assert_eq!(f.call(eval("typed")).await.unwrap_err().kind, "Closed");
    queue.drain().await.unwrap();
}

#[tokio::test]
async fn edit_one_context_message_preserves_neighbours_and_rejects_stale_deletion() {
    for snapshot_name in [None, Some("before_edit")] {
        let mut f = Fixture::new();
        f.create("conversation").await;
        let block = || "conversation".to_owned();
        let read = || Host::BlockRead { block: block() };
        let original = json!([user("a"), user("b"), user("c")]);
        f.set("conversation", original.clone()).await;
        f.snapshot(snapshot_name).await;
        let before = f.value(read()).await;
        assert_eq!(
            page_contents(before["messages"].as_array().unwrap().clone()),
            original.as_array().unwrap().clone()
        );
        let original = &before["messages"];
        let edit = |doc: &Value, rows: Value| Host::BlockEdit {
            block: block(),
            index: 1,
            revision: doc["revision"].as_str().unwrap().into(),
            messages: serde_json::from_value(rows).unwrap(),
        };
        f.value(edit(&before, json!([user("edited")]))).await;
        let after = f.value(read()).await;
        let mut edited = user("edited");
        edited["created_at_ms"] = json!(after["messages"][1]["created_at_ms"].as_u64().unwrap());
        assert_eq!(after["messages"], json!([original[0], edited, original[2]]));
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
        let snapshots = f.snapshots().await;
        let snapshot = &snapshots["snapshots"][0];
        assert_eq!(snapshot["name"], snapshot_name.unwrap_or("snapshot_1"));
        f.restore(snapshot["snapshot_id"].as_u64().unwrap()).await;
        assert_eq!(f.value(read()).await["messages"], *original);
    }
}

#[tokio::test]
async fn block_edits_reopen_move_and_take_preserve_order_and_failed_writes_are_atomic() {
    let mut f = Fixture::new();
    let block = String::from("session");
    f.create(&block).await;
    f.set(&block, json!([user("a"), user("c")])).await;
    f.create(&block).await;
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
            eval("session[len-1] + session[0:2]"),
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
        page_contents(f.read("session").await),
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
    assert_eq!(
        page_contents(f.read("session").await),
        [user("a"), user("b"), user("c")]
    );
    f.create("pending").await;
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
    assert_eq!(
        page_contents(
            json!(first.materialize().unwrap())
                .as_array()
                .unwrap()
                .clone()
        ),
        [user("first")]
    );
    assert_eq!(
        page_contents(f.read("pending").await),
        [user("a"), user("b"), user("c")]
    );
    f.value(Host::Clear {
        block: "pending".into(),
    })
    .await;
    assert!(f.read("pending").await.is_empty());
}

#[tokio::test]
async fn blocks_and_snapshots_survive_agent_replacement() {
    let mut f = Fixture::new();
    f.create("session").await;
    f.set("session", json!([user("disk")])).await;
    f.snapshot(None).await;
    let permanent = f.snapshots().await;
    for id in ["first", "second", "first"] {
        let previous = f.agent().instance().to_owned();
        let _ready = f.vm(id);
        assert_ne!(f.agent().instance(), previous);
        assert_eq!(page_contents(f.read("session").await), [user("disk")]);
        assert_eq!(f.snapshots().await, permanent);
    }
    f.set("session", json!([])).await;
    f.restore(1).await;
    assert_eq!(page_contents(f.read("session").await), [user("disk")]);
}

async fn snapshot_write(f: &mut Fixture, block: &str, content: &str) {
    f.set(block, json!([user(content)])).await;
}
async fn snapshot_assert_message(f: &mut Fixture, block: &str, content: &str) {
    assert_eq!(page_contents(f.read(block).await), [user(content)]);
}

#[tokio::test]
async fn restore_rewinds_all_blocks_and_preserves_branch_ancestry() {
    let mut fixture = Fixture::new();
    fixture.create("session").await;
    fixture.create("summary").await;
    let initial = fixture.snapshots().await;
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
        fixture.snapshot(Some(label)).await;
        let map = fixture.snapshots().await;
        assert_eq!(map["timeline"]["file_name"], timeline_file);
        assert_eq!(map["timeline"]["upstream_id"], index);
        assert_eq!(map["snapshots"].as_array().unwrap().len(), index as usize);
        assert_eq!(map["snapshots"][index as usize - 1]["snapshot_id"], index);
    }
    snapshot_write(&mut fixture, "session", "departing conversation").await;
    snapshot_write(&mut fixture, "summary", "departing summary").await;
    fixture.restore(1).await;
    snapshot_assert_message(&mut fixture, "session", "original conversation").await;
    snapshot_assert_message(&mut fixture, "summary", "original summary").await;
    let restored = fixture.snapshots().await;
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

    fixture.snapshot(None).await;
    let branched = fixture.snapshots().await;
    assert_eq!(branched["snapshots"][3]["snapshot_id"], 4);
    assert_eq!(branched["snapshots"][3]["upstream_id"], 1);
    assert_eq!(branched["timeline"]["upstream_id"], 4);
    assert_eq!(
        &branched["snapshots"].as_array().unwrap()[..3],
        snapshots.as_slice()
    );

    // Restoring the departure snapshot proves it saved the live sequence, not the target.
    fixture.restore(3).await;
    snapshot_assert_message(&mut fixture, "session", "departing conversation").await;
    snapshot_assert_message(&mut fixture, "summary", "departing summary").await;
    assert_eq!(
        fixture.snapshots().await["timeline"]["file_name"],
        timeline_file
    );
}

#[tokio::test]
async fn snapshots_capture_block_membership_and_invalid_restore_is_atomic() {
    let mut fixture = Fixture::new();
    for block in ["session", "notes"] {
        fixture.create(block).await;
        snapshot_write(&mut fixture, block, block).await;
        fixture.snapshot(Some(block)).await;
    }
    let before = fixture.snapshots().await;
    assert_eq!(before["snapshots"].as_array().unwrap().len(), 2);
    for name in ["session", "@", "../session", ""] {
        let action = Host::Snapshot {
            name: Some(name.into()),
        };
        assert!(fixture.host(action).await.is_err());
        assert_eq!(fixture.snapshots().await, before);
    }
    for id in [0, 3, u64::MAX] {
        assert!(fixture.host(Host::Restore { id }).await.is_err());
        assert_eq!(fixture.snapshots().await, before);
    }
    snapshot_assert_message(&mut fixture, "notes", "notes").await;
    fixture.restore(1).await;
    assert!(fixture.call(eval("notes")).await.is_err());
    snapshot_assert_message(&mut fixture, "session", "session").await;
    fixture.restore(2).await;
    snapshot_assert_message(&mut fixture, "notes", "notes").await;
}

#[tokio::test]
async fn restore_recovers_original_page_refs_and_edits_do_not_rewrite_pages() {
    let mut f = Fixture::new();
    f.create("session").await;
    let first = json!([user("original"), user("two")]);
    f.set("session", first.clone()).await;
    let storage = f.storage().clone();
    let refs = || storage_core::with_pages(&storage, |pages| pages.read("session")).unwrap();
    let original = refs();
    assert_ne!(original.items()[0], original.items()[1]);
    f.snapshot(None).await;
    let mut edited = first.clone();
    edited[0]["content"] = json!("changed");
    f.set("session", edited.clone()).await;
    assert_eq!(json!(page_contents(f.read("session").await)), edited);
    assert_ne!(refs(), original);
    let old = storage_core::with_pages(&storage, |pages| pages.materialize(&original)).unwrap();
    assert_eq!(
        json!(page_contents(json!(old).as_array().unwrap().clone())),
        first
    );
    f.restore(1).await;
    assert_eq!(refs(), original);
    assert_eq!(json!(page_contents(f.read("session").await)), first);
}

#[tokio::test]
async fn inference_converts_supported_message_shapes_and_preserves_tool_bindings() {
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
    let mut fixture = Fixture::with_plan(|app, root| {
        let config = root.join("http-models.toml");
        fs::write(&config, format!("[[models]]\nid='test/model'\nmodel='upstream'\nprovider='openai'\napi_type='chat_completions'\nbase_url='{url}'\napi_key='fixture'\ncontext_window='128k'\n")).unwrap();
        app.world_mut()
            .insert_resource(client_core::Clients::default());
        app.inference(&config);
    });
    fixture.add_tool("bash");
    fixture.auto_inference.store(false, Ordering::Release);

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
    let message = &json!(reply.materialize().unwrap())[0];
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
            Arc::new(Invocation::ToolCall { turn: Some(turn) }),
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
async fn tags_and_extensions_roundtrip_pages_but_only_extensions_reach_projection() {
    let mut fixture = Fixture::new();
    fixture.auto_inference.store(false, Ordering::Release);
    let opaque = json!({"nested":{"data":[1,null]},"marker":"opaque"});
    let input = json!([
        {"type":"system","content":"system","tag":{"display":1},"extension":opaque},
        {"type":"user","content":"question","tag":{"display":2},"extension":opaque},
        {"type":"assistant","content":"answer","tool_calls":[{"id":"extension-call","tool_name":"visible","arguments":"{}"}],"tag":{"token":"summary","compact":{}},"extension":opaque},
        {"type":"tool_call","tool_call_id":"extension-call","tool_name":"visible","content":"result","failed":false,"tag":{"display":4},"extension":opaque}
    ]);
    fixture.create("recent").await;
    fixture.set("recent", input).await;
    let gateway = fixture.gateway();
    let stored = drive(
        &mut fixture.app,
        gateway.call(
            external(),
            fixture.owner,
            Default::default(),
            eval("recent"),
        ),
    )
    .await
    .unwrap();
    for m in json!(stored.materialize().unwrap()).as_array().unwrap() {
        assert_eq!(m["extension"], opaque);
        assert!(m.get("sequence").is_none());
        assert!(m["tag"].is_object());
    }
    let tag = json!({"token":"extension-group"});
    let mut pending = std::pin::pin!(gateway.call(
        external(),
        fixture.owner,
        Default::default(),
        MessageAction::Execute(
            Arc::new(Invocation::Inference {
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
    let message = &json!(result.materialize().unwrap())[0];
    assert_eq!(message["extension"], output_extension);
    assert_eq!(message["tag"], tag);
    assert!(message.get("session_extension").is_none());

    fixture
        .value(Host::Append {
            block: "recent".into(),
            messages: result,
        })
        .await;
    let saved = fixture.read("recent").await;
    assert_eq!(saved.len(), 5);
    assert!(saved[..4].iter().all(|m| m["extension"] == opaque));
    assert_eq!(&saved[4], message);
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
                .map(Host::Send)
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
    assert_eq!(f.inference_submissions.lock().unwrap().len(), 2);
    assert_eq!(f.tool_submissions.lock().unwrap().len(), 2);
    assert!(f.tools.lock().unwrap().iter().all(|r| r.turn.is_none()));
    assert!(f.inference.lock().unwrap().iter().all(|r| r.turn.is_none()));
    let turn = f.agent().turn().clone();
    f.call(infer(json!([user("bound")]), turn.clone()))
        .await
        .unwrap();
    assert_eq!(f.inference.lock().unwrap().last().unwrap().turn, turn);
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
    // This exercises Execution event transport and real task reply gates; tool execution is a fixture.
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
    assert!(!reply.is_materialized());
    let results = json!(reply.materialize().unwrap());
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
    assert_eq!(storage_core::token_usage(f.storage()).inference_count, 0);
}

#[tokio::test]
async fn target_origin_not_tool_alias_or_error_text_controls_recovery() {
    let mut f = Fixture::new();
    f.add_tool("unrelated_alias");
    let calls = json!([{"type":"assistant","tool_calls":[{"id":"x","tool_name":"unrelated_alias","arguments":"{}"}]}]);
    let missing =
        tool_core::ToolError::new(tool_core::ToolErrorKind::TaskMissing, "tool task not found");
    *f.tool_error.lock().unwrap() = Some(missing.clone());
    assert_eq!(
        f.call(tools(calls.clone(), None)).await.unwrap_err().kind,
        "TaskMissing"
    );
    *f.tool_error.lock().unwrap() = Some(missing.clone().at_task_target());
    let rows = f.call(tools(calls, None)).await.unwrap();
    assert_eq!(rows[0]["failed"], true);
    assert_eq!(rows[0]["content"], missing.to_string());
    assert_eq!(rows[0]["tool_call_id"], "x");
    assert_eq!(rows[0]["tool_name"], "unrelated_alias");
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
        WrapperUnavailable,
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
            if kind == TaskMissing {
                "tool task not found"
            } else {
                "shell failed after cleanup"
            },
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
    let source = ExecutionSource::Entity {
        entity: f.owner,
        address: "/unit/test".into(),
        instance: Some(task.execution_id().into()),
    };
    let read = || gateway.call(source.clone(), f.owner, Default::default(), eval("[]"));
    assert!(drive(&mut f.app, read()).await.unwrap().empty());
    task.cancel();
    assert_eq!(
        drive(&mut f.app, read()).await.unwrap_err().kind,
        "SourceInvalid"
    );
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
    f.create("session").await;
    f.set("session", json!([user("stored")])).await;
    let action = "session + @message:scope/name:dev + session";
    let mut first = f.read(action).await;
    assert_eq!(first[0], first[2]);
    for i in [0, 2] {
        assert!(
            first[i]
                .as_object_mut()
                .unwrap()
                .remove("created_at_ms")
                .unwrap()
                .is_u64()
        );
    }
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
}

#[tokio::test]
async fn invalid_material_never_reaches_the_world_import_listeners() {
    let mut f = Fixture::new();
    let tool = f.root.path().join("tools/scope/bad/dev");
    fs::create_dir_all(&tool).unwrap();
    fs::write(tool.join("main.lua"), "return 1").unwrap();
    fs::write(tool.join("description.md"), "broken").unwrap();
    fs::write(tool.join("input.schema.json"), "[").unwrap();
    let wrapper = f.root.path().join("wrappers/scope/large/dev");
    fs::create_dir_all(&wrapper).unwrap();
    fs::write(
        wrapper.join(if cfg!(windows) { "main.cmd" } else { "main.sh" }),
        "echo hello",
    )
    .unwrap();
    f.app
        .world_mut()
        .insert_resource(wrapper_resource_core::WrapperImportConfig {
            limits: wrapper_resource_core::WrapperReadLimits { script_bytes: 1 },
        });
    for (action, reason) in [
        (
            Host::ImportTool {
                address: "tool:scope/bad:dev".into(),
                alias: "bad".into(),
            },
            "InvalidDefinition",
        ),
        (
            Host::ImportWrapper {
                address: "wrapper:scope/large:dev".into(),
                alias: "large".into(),
            },
            "TooLarge",
        ),
    ] {
        let error = f.host(action).await.unwrap_err();
        assert_eq!(error.kind, "ImportDenied");
        assert!(error.message.contains(reason), "{error:?}");
    }
    assert!(f.imports.lock().unwrap().is_empty());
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
        .insert_resource(wrapper_resource_core::WrapperObserverFactory::new(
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
            .contains_component::<Wrappers>(fixture.owner)
    );
    assert!(
        !fixture
            .app
            .world()
            .contains_component::<SelectedWrapper>(fixture.owner)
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
    #[cfg(windows)]
    fs::write(dir.join("main.cmd"), "@echo off\r\n%*\r\n").unwrap();
    #[cfg(not(windows))]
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
            .get_component::<SelectedWrapper>(fixture.owner)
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
async fn merged_config_edits_detect_key_writes_and_do_not_activate_model() {
    let mut f = Fixture::new();
    let before = f.value(Host::ConfigRead).await;
    let invalid = Host::ConfigUpdate {
        content: "invalid = [".into(),
        revision: before["revision"].as_str().unwrap().into(),
    };
    assert_eq!(f.host(invalid).await.unwrap_err().kind, "ConfigInvalid");
    assert_eq!(f.value(Host::ConfigRead).await, before);
    let content = "# optional comment\n[execution]\nwrapper = 'not-imported'\n[web]\nkey = 'private-test-value'\n";
    let update = |file: &Value| Host::ConfigUpdate {
        content: content.into(),
        revision: file["revision"].as_str().unwrap().into(),
    };
    assert_eq!(f.value(update(&before)).await, true);
    let after = f.value(Host::ConfigRead).await;
    assert_eq!(
        toml::from_str::<toml::Table>(after["content"].as_str().unwrap()).unwrap(),
        toml::from_str::<toml::Table>(content).unwrap()
    );
    assert!(f.value(Host::ConfigGet).await.get("compaction").is_none());
    assert_ne!(before["revision"], after["revision"]);
    assert!(!f.app.world().contains_component::<SelectedWrapper>(f.owner));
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
}

#[tokio::test]
async fn config_preserves_typed_values_and_failed_writes_leave_previous_revision() {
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
    assert!(!path.exists());
    let document = f.value(Host::ConfigRead).await;
    for action in [
        config("limits.tokens.child", json!(1)),
        config("invalid", Value::Null),
    ] {
        assert_eq!(f.host(action).await.unwrap_err().kind, "ConfigTypeMismatch");
        assert!(!path.exists());
        assert_eq!(f.value(Host::ConfigRead).await, document);
        assert_eq!(f.value(Host::ConfigGet).await, before);
    }
    for path in ["limits.tokens", "missing.key"] {
        f.value(Host::ConfigDelete { path: path.into() }).await;
    }
    let after = f.value(Host::ConfigGet).await;
    assert!(after["limits"].get("tokens").is_none());
    assert_eq!(after["limits"]["enabled"], true);
    let key = "compaction.threshold";
    f.value(config(key, json!(0.6))).await;
    assert_eq!(f.value(Host::ConfigGet).await["compaction"]["threshold"], 0.6);
    f.value(Host::ConfigDelete { path: key.into() }).await;
    assert!(
        f.value(Host::ConfigGet).await["compaction"]
            .get("threshold")
            .is_none()
    );
    assert_eq!(f.value(Host::ConfigReset { path: key.into() }).await, true);
    assert_eq!(f.value(Host::ConfigGet).await, after);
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
}

#[tokio::test]
async fn source_validation_precedes_writes_and_checks_real_driver_identity() {
    let mut f = Fixture::new();
    let _ready = f.vm("live-vm");
    let g = f.gateway();
    let driver = |address: &str, id: &str| ExecutionSource::Entity {
        entity: f.owner,
        address: address.into(),
        instance: Some(id.into()),
    };
    for source in [
        driver("/unit/other", "live-vm"),
        driver("/unit/test", "expired"),
        ExecutionSource::External {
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
}

#[tokio::test]
async fn read_only_commands_do_not_write_and_real_effect_storage_failures_still_fail_drain() {
    let mut f = Fixture::new();
    f.create("recent").await;
    f.set("recent", json!([user("hello")])).await;
    let db = rusqlite::Connection::open(f.storage().data_dir().join("agent.sqlite")).unwrap();
    let version = || {
        db.query_row("PRAGMA data_version", [], |row| row.get::<_, u64>(0))
            .unwrap()
    };
    let before = version();
    // Hold the only write slot. Reads and in-memory state changes must still finish.
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let turn = f.start().await;
    assert_eq!(f.read("recent").await[0]["content"], "hello");
    f.value(Host::ConfigGet).await;
    f.value(Host::FinishTurn(turn)).await;
    db.execute_batch("ROLLBACK").unwrap();
    assert_eq!(version(), before);
    assert!(
        storage_core::read_agent_logs(f.storage(), None, 10)
            .unwrap()
            .is_empty()
    );
    db.execute_batch("CREATE TRIGGER fail_page BEFORE INSERT ON pages BEGIN SELECT RAISE(ABORT,'page storage failure'); END;").unwrap();
    let failure = f
        .call(infer(json!([user("hello")]), None))
        .await
        .unwrap_err();
    assert_eq!(failure.kind, "CommitUnknown");
    assert!(failure.message.contains("page storage failure"));
    assert_eq!(f.inference.lock().unwrap().len(), 1);
    assert_eq!(
        f.drain().await.unwrap_err().kind,
        agent_core::AgentErrorKind::CleanupFailed
    );
}

#[tokio::test]
async fn ready_and_send_use_the_bound_creator_mailbox_without_a_vm() {
    let mut f = Fixture::new();
    let compact = || Host::DriverSend(json!({"type":"compact"}));
    assert!(f.host(compact()).await.is_err());
    let mut input = f.bind_creator();
    f.value(Host::Ready).await;
    assert_eq!(f.agent().state(), AgentState::Running);
    assert!(!f.app.world().contains_component::<DriverLuaVm>(f.owner));
    for invalid in [
        json!([]),
        json!([{"type":"assistant"}]),
        json!([user("partial"), {"type":"assistant"}]),
    ] {
        assert!(
            f.host(Host::Send(serde_json::from_value(invalid).unwrap()))
                .await
                .is_err()
        );
    }
    assert!(input.try_recv().is_err());
    f.value(Host::Send(
        serde_json::from_value(json!([user("hello"), user("again")])).unwrap(),
    ))
    .await;
    f.value(compact()).await;
    assert_eq!(input.try_recv().unwrap(), user("hello"));
    assert_eq!(input.try_recv().unwrap(), user("again"));
    assert_eq!(input.try_recv().unwrap(), json!({"type":"compact"}));
    assert!(input.try_recv().is_err());
    drop(input);
    assert!(f.host(compact()).await.is_err());
}

#[tokio::test]
async fn only_the_creator_can_publish_sync_payload_and_notifications() {
    let mut f = Fixture::new();
    let _input = f.bind_creator();
    let updates = Arc::new(Mutex::new(Vec::new()));
    let observed = updates.clone();
    f.app
        .world_mut()
        .insert_resource(agent_core::AgentUpdateContext::new(
            |_, _, _| vec![],
            move |_, value| observed.lock().unwrap().push(value),
        ));
    f.value(Host::Ready).await;
    let payload = json!({"phase":"private state"});
    let event = json!({"type":"error","message":"private failure"});
    let gateway = f.gateway();
    let source = ExecutionSource::Entity {
        entity: f.agent().parent(),
        address: "/unit".into(),
        instance: Some(f.agent().creator_execution_id().unwrap().into()),
    };
    let owner = f.owner;
    let publish = |action| gateway.host(source.clone(), owner, Default::default(), action);
    for action in [
        Host::SetSyncPayload(Some(payload.clone())),
        Host::Notify(event.clone()),
    ] {
        assert_eq!(
            f.host(action.clone()).await.unwrap_err().kind,
            "SourceInvalid"
        );
        drive(&mut f.app, publish(action)).await.unwrap();
    }
    assert_eq!(f.agent().sync_payload(), Some(payload.clone()));
    drive(&mut f.app, publish(Host::SetSyncPayload(None)))
        .await
        .unwrap();
    assert!(f.agent().sync_payload().is_none());
    use agent_core::AgentPublicUpdate::{Notification, SyncPayload};
    assert!(matches!(
        updates.lock().unwrap().as_slice(),
        [SyncPayload(Some(value)), Notification(notice), SyncPayload(None)]
            if value == &payload && notice == &event
    ));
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

type Notifications = Arc<Mutex<Vec<(Entity, Value)>>>;
async fn real_driver() -> (Fixture, ToolTaskHandle, Notifications) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap();
    let runner = runner_path::runner();
    let notifications = Arc::new(Mutex::new(Vec::new()));
    let events = notifications.clone();
    let sync = agent_core::AgentUpdateContext::new(
        |_, _, _| vec![],
        move |owner, update| {
            if let agent_core::AgentPublicUpdate::Notification(value) = update {
                events.lock().unwrap().push((owner, value));
            }
        },
    );
    let mut fixture = Fixture::with_plan(|app, _| {
        app.pre.add_system(tool_plugin::tool_host_system);
        app.update.add_system(tool_plugin::tool_execute_system);
        app.agents();
        let world = app.world_mut();
        let runtime = tool_plugin::ToolRuntime::new(world.event_sender());
        world.insert_resource(runtime.lua_services());
        world.insert_resource(runtime);
        world.insert_resource(tool_plugin::ExecutionBindings::default());
        world.insert_resource(tool_plugin::ToolPlugin::new().with_runner_path(&runner));
        world.insert_resource(sync);
    });
    fixture
        .app
        .world_mut()
        .insert_resource(inference_core::ModelObserverFactory::new(|_| {
            Arc::new(|_| {})
        }));
    fixture.auto_inference.store(false, Ordering::Release);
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
    fixture
        .app
        .world_mut()
        .insert_component(workspace, ToolTasks::new());
    let resources = root.join("resources");
    fixture
        .app
        .world_mut()
        .insert_resource(address::ResourceRoots::new(resources));
    let task = launch_driver(&mut fixture, "bundled").await;
    (fixture, task, notifications)
}

async fn launch_driver(fixture: &mut Fixture, name: &str) -> ToolTaskHandle {
    let workspace = fixture.agent().workspace();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap()
        .join("resources/agent-drivers/margatroid/assistant/dev/main.lua");
    let (sender, started) = oneshot::channel();
    fixture.app.world().send_event(ToolExecuteRequest::Path {
        initiator: workspace,
        path,
        arguments: json!({"node_name":name, "alias":"Bundled fixture", "path":"."}),
        reply: Arc::new(Mutex::new(Some(sender))),
    });
    let response = drive(&mut fixture.app, started).await.unwrap().unwrap();
    assert!(!response.failed, "{response:?}");
    fixture.owner = fixture
        .app
        .world()
        .entity_by_address(&format!("/unit/{name}"))
        .unwrap();
    let task = fixture
        .app
        .world()
        .get_component::<ToolTasks>(workspace)
        .unwrap()
        .get(fixture.agent().task_id())
        .unwrap();
    assert_eq!(
        fixture.agent().creator_execution_id(),
        Some(task.execution_id())
    );
    assert_eq!(
        fixture.agent().sync_payload(),
        Some(json!({"phase":"idle"}))
    );
    for name in ["recent", "compact", "history", "compact_saved"] {
        assert!(fixture.read(name).await.is_empty());
    }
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
    fixture.value(Host::SetWrapper(None)).await;
    task
}

async fn real_call(f: &mut Fixture, alias: &str, arguments: Value) -> Value {
    let rows=f.call(tools(json!([{"type":"assistant","tool_calls":[{"id":"test","tool_name":alias,"arguments":arguments.to_string()}]}]),None)).await.unwrap();
    assert_eq!(rows[0]["failed"], false, "{rows:?}");
    serde_json::from_str(rows[0]["content"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn real_driver_introduction_replays_once_and_answers_workspace_queries() {
    let (mut f, driver, _) = real_driver().await;
    let owner = f.owner;
    let peer = launch_driver(&mut f, "peer").await;
    let publisher = f.owner;
    let tasks = f
        .app
        .world()
        .get_component::<ToolTasks>(publisher)
        .unwrap()
        .clone();
    let services = || {
        tasks
            .list_returned()
            .into_iter()
            .filter(|task| task.tool_name == "agent_introduce")
            .collect::<Vec<_>>()
    };
    let address = json!({"address":"/unit/peer"});
    let empty = real_call(&mut f, "agent_list", address.clone()).await;
    assert_eq!(empty["self"], true);
    assert_eq!(empty.get("description"), Some(&Value::Null));
    assert_eq!(empty.get("guide"), Some(&Value::Null));
    assert_eq!(
        real_call(&mut f, "agent_list", json!({"address":"/unit/missing"})).await,
        Value::Null
    );

    let unrelated = json!({"tool":"list_dir","arguments":"{}"});
    f.value(config("initialization.custom", json!([unrelated])))
        .await;
    let updated = json!({"description":"Reviewer","guide":"# Review"});
    for args in [json!({"description":"Old","guide":"Old"}), updated.clone()] {
        assert_eq!(real_call(&mut f, "agent_introduce", args).await, true);
        assert_eq!(services().len(), 1);
    }
    let settings = f.value(Host::ConfigGet).await;
    let custom = settings["initialization"]["custom"].as_array().unwrap();
    assert_eq!(custom.len(), 2);
    assert_eq!(custom[0], unrelated);
    let saved = &custom[1];
    assert_eq!(saved["tool"], "agent_introduce");
    let args: Value = serde_json::from_str(saved["arguments"].as_str().unwrap()).unwrap();
    assert_eq!(args, updated);

    let service = services().pop().unwrap();
    let snapshot = tasks.snapshot().into_iter()
        .find(|t| t.task_id == service.task_id)
        .unwrap();
    assert_eq!(snapshot.output, [json!({"type":"agent_introduce","description":"Reviewer","guide":"# Review"})]);
    drive(&mut f.app, tasks.finish(&service.task_id))
        .await
        .unwrap();
    f.owner = owner;
    let list = real_call(&mut f, "agent_list", json!({})).await;
    let entries = list["agents"].as_array().unwrap();
    let peer_entry = entries
        .iter()
        .find(|e| e["address"] == "/unit/peer")
        .unwrap();
    assert_eq!(peer_entry.get("description"), Some(&Value::Null));
    assert!(peer_entry.get("guide").is_none());

    // Replay the saved invocation without relying on a live service or its cache.
    f.owner = publisher;
    assert_eq!(
        real_call(&mut f, saved["tool"].as_str().unwrap(), args).await,
        true
    );
    assert_eq!(f.value(Host::ConfigGet).await, settings);
    assert_eq!(services().len(), 1);
    f.owner = owner;
    // Replacing the local introduction must leave the peer's service untouched.
    assert_eq!(
        real_call(&mut f, "agent_introduce", json!({"description":"Local","guide":"Mine"})).await,
        true
    );
    assert_eq!(services().len(), 1);
    let detail = real_call(&mut f, "agent_list", address).await;
    assert_eq!(detail["self"], false);
    assert_eq!(detail["description"], updated["description"]);
    assert_eq!(detail["guide"], updated["guide"]);
    drive(&mut f.app, peer.finish()).await.unwrap();
    drive(&mut f.app, driver.finish()).await.unwrap();
}

#[tokio::test]
async fn real_driver_alarm_wakes_its_creator_once_after_the_turn_and_can_be_cancelled() {
    let (mut f, driver, _) = real_driver().await;
    let recorded = f.inference.clone();
    let tasks = f
        .app
        .world()
        .get_component::<ToolTasks>(f.owner)
        .unwrap()
        .clone();
    let cancel = real_call(
        &mut f,
        "alarm",
        json!({"seconds":600,"message":"cancel me"}),
    )
    .await;
    let pending = tasks.get(cancel["task_id"].as_str().unwrap()).unwrap();
    let alarm = pending.snapshot(cancel["task_id"].as_str().unwrap()).unwrap();
    assert_eq!(alarm.output.len(), 1);
    assert_eq!(alarm.output[0]["type"], "alarm");
    assert_eq!(alarm.output[0]["message"], "cancel me");
    assert_eq!(alarm.output[0]["seconds"], 600);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!((now + 590..=now + 600).contains(&alarm.output[0]["wake_at"].as_u64().unwrap()));
    assert_eq!(
        real_call(&mut f, "task_finish", json!({"task_id":cancel["task_id"]})).await,
        json!({"closed":true})
    );
    assert!(pending.is_cleanup_complete());

    let start = Instant::now();
    request_tool_round(
        &mut f,
        vec![tool_request(
            "timer",
            "alarm",
            json!({"seconds":1,"message":"check run 42"}),
        )],
    )
    .await;
    tick_until(&mut f.app, || recorded.lock().unwrap().len() == 2).await;
    let rows = f.read("recent").await;
    let result = rows.last().unwrap();
    assert_eq!(result["failed"], false, "{result}");
    let ack: Value = serde_json::from_str(result["content"].as_str().unwrap()).unwrap();
    let id = ack["task_id"].as_str().unwrap();
    let alarm = tasks.get(id).unwrap();
    let first = recorded.lock().unwrap()[1].clone();
    first
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(response()))
        .unwrap();
    tick_until(&mut f.app, || recorded.lock().unwrap().len() >= 3).await;
    assert!(start.elapsed() >= Duration::from_secs(1));
    let wake = recorded.lock().unwrap()[2].clone();
    assert_eq!(wake.agent, f.owner);
    assert_ne!(wake.turn, first.turn);
    let rows = f.read("recent").await;
    let last = rows.last().unwrap();
    assert_eq!(last["tag"], json!({"alarm":{"task_id":id,"seconds":1}}));
    assert!(last["content"].as_str().unwrap().ends_with("check run 42"));
    // The alarm finishes without waiting for a reply from the new turn.
    tick_until(&mut f.app, || alarm.is_cleanup_complete()).await;
    wake.reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(response()))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while f.agent().turn().is_some() {
        f.app.tick();
        tokio::task::yield_now().await;
        assert!(Instant::now() < deadline);
    }
    assert_eq!(recorded.lock().unwrap().len(), 3);
    drive(&mut f.app, driver.finish()).await.unwrap();
}

#[tokio::test]
async fn real_driver_delegation_round_trip_and_target_exit() {
    let (mut f, a_driver, _) = real_driver().await;
    let a = f.owner;
    let b_driver = launch_driver(&mut f, "peer").await;
    let b = f.owner;
    assert_eq!(
        real_call(
            &mut f,
            "agent_introduce",
            json!({"description":"Reviewer","guide":"# Review"})
        )
        .await,
        true
    );
    f.owner = a;
    let list = real_call(&mut f, "agent_list", json!({})).await;
    let entries = list["agents"].as_array().unwrap();
    let peer = entries
        .iter()
        .find(|e| e["address"] == "/unit/peer")
        .unwrap();
    assert_eq!(peer["description"], "Reviewer");
    assert_eq!(peer["self"], false);
    assert!(peer.get("guide").is_none());
    assert_eq!(
        real_call(&mut f, "agent_list", json!({"address":"/unit/peer"})).await["guide"],
        "# Review"
    );
    let recorded = f.inference.clone();
    let tasks = f.app.world().get_component::<ToolTasks>(a).unwrap().clone();
    for (offset, kind) in [(0, "completed"), (2, "failed")] {
        let ack = real_call(
            &mut f,
            "agent_delegate",
            json!({"address":"/unit/peer","instructions":"review this"}),
        )
        .await;
        let id = ack["task_id"].as_str().unwrap();
        let delegation = tasks.get(id).unwrap();
        delegation
            .send(json!({"type":"completed","content":"forged"}))
            .unwrap();
        tick_until(&mut f.app, || recorded.lock().unwrap().len() > offset).await;
        let request = recorded.lock().unwrap()[offset].clone();
        assert_eq!(request.agent, b);
        f.owner = b;
        let rows = f.read("recent").await;
        assert_eq!(
            rows.last().unwrap()["tag"]["delegation"],
            json!({"source":"/unit/bundled","kind":"request"})
        );
        f.owner = a;
        if offset == 0 {
            request
                .reply
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(Ok(response()))
                .unwrap();
        } else {
            // The controlled inference adapter must release its reply on cancellation.
            let sender = request.reply.lock().unwrap().take().unwrap();
            let release = tokio::spawn(async move {
                request.cancel.cancelled().await;
                let _ = sender.send(Ok(InferenceResponse::empty_completed()));
            });
            drive(&mut f.app, b_driver.finish()).await.unwrap();
            release.await.unwrap();
        }
        tick_until(&mut f.app, || recorded.lock().unwrap().len() > offset + 1).await;
        let forwarded = recorded.lock().unwrap()[offset + 1].clone();
        assert_eq!(forwarded.agent, a);
        let rows = f.read("recent").await;
        let last = rows.last().unwrap();
        assert_eq!(
            last["tag"]["delegation"],
            json!({"source":"/unit/peer","kind":kind,"task_id":id})
        );
        let content = last["content"].as_str().unwrap();
        assert!(!content.contains("forged"));
        assert!(content.contains(if offset == 0 { "response" } else { "closed" }));
        forwarded
            .reply
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(Ok(response()))
            .unwrap();
        tick_until(&mut f.app, || delegation.is_cleanup_complete()).await;
        let deadline = Instant::now() + Duration::from_secs(5);
        while f.agent().turn().is_some() {
            f.app.tick();
            tokio::task::yield_now().await;
            assert!(Instant::now() < deadline);
        }
        assert_eq!(recorded.lock().unwrap().len(), offset + 2);
    }
    drive(&mut f.app, a_driver.finish()).await.unwrap();
}

fn assert_driver_input(rows: &[Value], text: &str) {
    assert_eq!(rows.len(), 1);
    let time = rows[0]["created_at_ms"].as_u64().unwrap();
    assert!(time > 0);
    assert_eq!(
        rows[0],
        json!({"type":"user","content":text,"data":[],"created_at_ms":time})
    );
}

async fn request_tool_round(f: &mut Fixture, calls: Vec<InferenceToolCall>) {
    f.value(Host::Send(
        serde_json::from_value(json!([user("run tools")])).unwrap(),
    ))
    .await;
    let recorded = f.inference.clone();
    tick_until(&mut f.app, || !recorded.lock().unwrap().is_empty()).await;
    let request = recorded.lock().unwrap()[0].clone();
    request
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(InferenceResponse {
            content: None,
            reasoning: None,
            tool_calls: calls,
            stop_reason: InferenceStopReason::ToolCalls,
            ..response()
        }))
        .unwrap();
}
fn tool_request(id: &str, name: &str, arguments: Value) -> InferenceToolCall {
    InferenceToolCall {
        id: id.into(),
        name: name.into(),
        arguments,
    }
}

#[tokio::test]
async fn real_driver_continues_after_interruptions_without_persisting_thinking_or_replaying_tools()
{
    let (mut f, driver, notifications) = real_driver().await;
    let requests = f.inference.clone();
    let db = rusqlite::Connection::open(f.storage().data_dir().join("state.sqlite")).unwrap();
    let pages = || {
        db.query_row(
            "SELECT count(*) FROM pages WHERE role='assistant'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    let resume = || Host::DriverSend(json!({"type":"continue"}));
    f.value(resume()).await; // No persisted tail: ignored.
    f.value(Host::Send(
        serde_json::from_value(json!([user("one question")])).unwrap(),
    ))
    .await;
    for (index, text) in [None, None, Some("partial answer")].into_iter().enumerate() {
        tick_until(&mut f.app, || requests.lock().unwrap().len() > index).await;
        let req = requests.lock().unwrap()[index].clone();
        assert_eq!(req.messages.len(), 2);
        let turn = req.turn.as_ref().unwrap();
        if index != 1 {
            f.app.world_mut().agent_abort_turn(f.owner, turn).unwrap();
            req.cancel.cancel();
        }
        req.reply
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(Ok(InferenceResponse {
                reasoning: Some("unfinished thinking".into()),
                content: text.map(str::to_owned),
                ..response()
            }))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while f.agent().sync_payload() != Some(json!({"phase":if index==1 {"failed"}else{"idle"}}))
            || f.agent().turn().is_some()
        {
            f.app.tick();
            tokio::task::yield_now().await;
            assert!(Instant::now() < deadline);
        }
        let recent = f.read("recent").await;
        assert_eq!(recent.len(), 1 + usize::from(text.is_some()));
        assert_eq!(pages(), i64::from(text.is_some()));
        if let Some(text) = text {
            assert_eq!(recent[1]["content"], text);
            assert!(recent[1].get("stop_reason").is_none());
        }
        f.value(resume()).await;
    }
    assert_eq!(notifications.lock().unwrap().len(), 1);
    assert_eq!(notifications.lock().unwrap()[0].1["code"], "InvalidMessage");
    tick_until(&mut f.app, || requests.lock().unwrap().len() == 4).await;
    let resumed = requests.lock().unwrap()[3].clone();
    assert_eq!(resumed.messages.len(), 3);
    assert!(
        matches!(resumed.messages.last(), Some(InferenceMessage::Assistant{content:Some(text),..}) if text=="partial answer")
    );
    resumed
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(InferenceResponse {
            content: None,
            tool_calls: vec![tool_request("one", "task_list", json!({}))],
            stop_reason: InferenceStopReason::ToolCalls,
            ..response()
        }))
        .unwrap();
    tick_until(&mut f.app, || requests.lock().unwrap().len() == 5).await;
    let next = requests.lock().unwrap()[4].clone();
    assert_eq!(next.turn, resumed.turn);
    assert!(
        matches!(next.messages.last(),Some(InferenceMessage::Tool{call_id,failed:false,..}) if call_id=="one")
    );
    f.value(resume()).await; // Queued during inference: recheck after completed.
    f.value(Host::Send(
        serde_json::from_value(json!([user("next question")])).unwrap(),
    ))
    .await;
    next.reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(response()))
        .unwrap();
    tick_until(&mut f.app, || requests.lock().unwrap().len() == 6).await;
    let last = requests.lock().unwrap()[5].clone();
    assert!(
        matches!(last.messages.last(),Some(InferenceMessage::User{content,..}) if content=="next question")
    );
    assert_eq!(last.messages.len(), 7);
    assert_eq!(pages(), 3);
    last.reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(response()))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while f.agent().turn().is_some() {
        f.app.tick();
        tokio::task::yield_now().await;
        assert!(Instant::now() < deadline);
    }
    drive(&mut f.app, driver.finish()).await.unwrap();
}

#[tokio::test]
async fn real_driver_recovers_missing_and_cleaned_targets_in_a_mixed_batch() {
    let (mut f, driver, _) = real_driver().await;
    let tasks = f
        .app
        .world()
        .get_component::<ToolTasks>(f.owner)
        .unwrap()
        .clone();
    let (tx, rx) = oneshot::channel();
    f.app.world().send_event(ToolExecuteRequest::Registered {
        id: "cleaned".into(),
        agent: f.owner,
        turn: None,
        alias: "task_list".into(),
        call_id: "before".into(),
        arguments: json!({}),
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    assert!(!drive(&mut f.app, rx).await.unwrap().unwrap().failed);
    tick_until(&mut f.app, || tasks.get("cleaned").is_err()).await;
    let calls = vec![
        tool_request("r", "task_read", json!({"task_id":"missing"})),
        tool_request("ok", "task_list", json!({})),
        tool_request("s", "task_send", json!({"task_id":"missing","value":true})),
        tool_request("f", "task_finish", json!({"task_id":"missing"})),
        tool_request("late", "task_read", json!({"task_id":"cleaned"})),
    ];
    request_tool_round(&mut f, calls.clone()).await;
    let requests = f.inference.clone();
    tick_until(&mut f.app, || requests.lock().unwrap().len() == 2).await;
    let second = requests.lock().unwrap()[1].clone();
    let rows = f.read("recent").await;
    assert_eq!(rows.len(), 2 + calls.len());
    assert_eq!(rows[1]["tool_calls"].as_array().unwrap().len(), calls.len());
    for (i, call) in calls.iter().enumerate() {
        let row = &rows[2 + i];
        assert_eq!(row["type"], "tool_call");
        assert_eq!(row["tool_call_id"], call.id);
        assert_eq!(row["tool_name"], call.name);
        assert_eq!(row["failed"], i != 1);
        if i == 1 {
            assert!(
                serde_json::from_str::<Value>(row["content"].as_str().unwrap()).unwrap()["tasks"]
                    .is_array()
            );
        } else {
            assert_eq!(row["content"], "TaskMissing: tool task not found");
        }
        let InferenceMessage::Tool {
            call_id,
            content,
            failed,
            ..
        } = &second.messages[second.messages.len() - calls.len() + i]
        else {
            panic!("not a tool result")
        };
        assert_eq!(call_id, &call.id);
        assert_eq!(content, row["content"].as_str().unwrap());
        assert_eq!(*failed, i != 1);
    }
    assert!(f.tool_submissions.lock().unwrap().is_empty());
    second
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(response()))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while f.agent().turn().is_some() || f.agent().sync_payload() != Some(json!({"phase":"idle"})) {
        f.app.tick();
        tokio::task::yield_now().await;
        assert!(Instant::now() < deadline);
    }
    assert_eq!(
        f.read("recent").await.last().unwrap()["content"],
        "response"
    );
    assert!(!driver.cancel_token().is_cancelled());
    drive(&mut f.app, driver.finish()).await.unwrap();
}

#[tokio::test]
async fn real_driver_does_not_publish_partial_groups_on_missing_task_collection() {
    let (mut f, driver, _) = real_driver().await;
    let dir = f.storage().data_dir().to_path_buf();
    // The address exists, but the host has no task collection there. This is
    // not a failed lookup of a task ID in a valid collection.
    let broken = f.app.world_mut().spawn();
    let addr = f
        .app
        .world_mut()
        .register_address(broken, "/unit/broken")
        .unwrap();
    f.app.world_mut().insert_component(broken, addr);
    request_tool_round(
        &mut f,
        vec![
            tool_request(
                "ok",
                "write_file",
                json!({"path":"real-effect.txt","content":"already ran"}),
            ),
            tool_request(
                "missing",
                "task_send",
                json!({"task_id":{"agent":"/unit/broken","task_id":"x"},"value":true}),
            ),
        ],
    )
    .await;
    tick_until(&mut f.app, || driver.is_cleanup_complete()).await;
    assert_eq!(f.inference.lock().unwrap().len(), 1);
    assert_eq!(
        fs::read_to_string(f.root.path().join("real-effect.txt")).unwrap(),
        "already ran"
    );
    let db = open_storage(&dir.join("state.sqlite"), &dir.join("setting.toml"), "").unwrap();
    let rows = storage_core::read_block_versioned(&db, "recent").unwrap().0;
    assert_driver_input(&rows, "run tools");
    assert!(
        storage_core::read_agent_logs(&db, None, 100)
            .unwrap()
            .iter()
            .any(|r| r.record.message.contains("target task collection missing"))
    );
    storage_core::close_storage(&db).unwrap();
}

#[tokio::test]
async fn real_driver_group_append_rolls_back_if_a_result_pointer_cannot_be_inserted() {
    let (mut f, driver, _) = real_driver().await;
    let dir = f.storage().data_dir().to_owned();
    // Fail on the first result pointer, after user and assistant inserts.
    // Only the fixture's disposable index is touched, never a live user store.
    let index = rusqlite::Connection::open(dir.join("snapshots/@.sqlite")).unwrap();
    let inode: i64 = index
        .query_row("SELECT inode FROM blocks WHERE name='recent'", [], |r| {
            r.get(0)
        })
        .unwrap();
    index.execute_batch(&format!("CREATE TRIGGER fail_result BEFORE INSERT ON block_{inode} WHEN (SELECT count(*) FROM block_{inode})=2 BEGIN SELECT RAISE(ABORT,'injected result insertion failure'); END;")).unwrap();
    request_tool_round(
        &mut f,
        vec![
            tool_request("one", "task_list", json!({})),
            tool_request("two", "task_read", json!({"task_id":"absent"})),
        ],
    )
    .await;
    tick_until(&mut f.app, || driver.is_cleanup_complete()).await;
    assert_eq!(f.inference.lock().unwrap().len(), 1);
    index.execute_batch("DROP TRIGGER fail_result").unwrap();
    drop(index);
    let db = open_storage(&dir.join("state.sqlite"), &dir.join("setting.toml"), "").unwrap();
    assert_driver_input(
        &storage_core::read_block_versioned(&db, "recent").unwrap().0,
        "run tools",
    );
    assert!(
        !storage_core::read_agent_logs(&db, None, 100)
            .unwrap()
            .is_empty()
    );
    storage_core::close_storage(&db).unwrap();
}

#[tokio::test]
async fn bundled_driver_notifies_recoverable_errors_but_stops_on_unconfirmed_cleanup() {
    for kind in [
        InferenceErrorKind::ResponseStatus,
        InferenceErrorKind::CleanupFailed,
        InferenceErrorKind::RequestFailed,
        InferenceErrorKind::Timeout,
    ] {
        let (mut fixture, task, notifications) = real_driver().await;
        fixture
            .value(Host::Send(
                serde_json::from_value(json!([user("hello")])).unwrap(),
            ))
            .await;
        let recorded = fixture.inference.clone();
        tick_until(&mut fixture.app, || !recorded.lock().unwrap().is_empty()).await;
        let request = recorded.lock().unwrap()[0].clone();
        assert!(request.tag.is_none());
        assert_eq!(
            fixture.agent().sync_payload(),
            Some(json!({"phase":"inference"}))
        );
        assert_driver_input(&fixture.read("recent").await, "hello");
        let (active, release) = attach_worker(&mut fixture, &request);
        request
            .reply
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(Err(InferenceError::new(kind, "safe inference failure")))
            .unwrap();
        if kind == InferenceErrorKind::CleanupFailed {
            // Closing the creator must still wait for the actual inference worker.
            tick_until(&mut fixture.app, || active.cancel.is_cancelled()).await;
            assert!(!active.is_finished());
            assert_eq!(recorded.lock().unwrap().len(), 1);
            assert!(notifications.lock().unwrap().is_empty());
            let logs = storage_core::read_agent_logs(fixture.storage(), None, 100).unwrap();
            assert!(
                logs.iter()
                    .any(|log| log.record.message.contains("safe inference failure"))
            );
            release.send(()).unwrap();
            active.wait_finished().await.unwrap();
            assert!(fixture.drain().await.is_err());
            let failure = drive(&mut fixture.app, task.finish()).await.unwrap_err();
            assert_eq!(failure.kind, tool_core::ToolErrorKind::CleanupFailed);
            continue;
        }
        tick_until(&mut fixture.app, || {
            !notifications.lock().unwrap().is_empty()
        })
        .await;
        assert!(!task.cancel_token().is_cancelled());
        assert_eq!(fixture.agent().state(), AgentState::Running);
        assert_eq!(fixture.agent().turn(), &request.turn);
        let (owner, error) = notifications.lock().unwrap()[0].clone();
        assert_eq!(owner, fixture.owner);
        assert_eq!(error["type"], "error");
        assert_eq!(error["code"], format!("{kind:?}"));
        assert_eq!(error["request_id"], request.id);
        assert_eq!(error["message"], "safe inference failure");
        assert!(!active.cancel.is_cancelled());
        assert!(!active.is_finished());
        release.send(()).unwrap();
        active.wait_finished().await.unwrap();
        fixture.auto_inference.store(true, Ordering::Release);
        let retry = matches!(
            kind,
            InferenceErrorKind::RequestFailed | InferenceErrorKind::Timeout
        );
        let phase = if retry { "idle" } else { "failed" };
        let deadline = Instant::now() + Duration::from_secs(10);
        while fixture.agent().turn().is_some()
            || fixture.agent().sync_payload() != Some(json!({"phase":phase}))
        {
            fixture.app.tick();
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(recorded.lock().unwrap().len(), if retry { 2 } else { 1 });
        assert_eq!(notifications.lock().unwrap().len(), 1);
        assert!(fixture.read("history").await.is_empty());
        assert_eq!(
            fixture.read("recent").await.len(),
            if retry { 2 } else { 1 }
        );
        let logs = storage_core::read_agent_logs(fixture.storage(), None, 100).unwrap();
        assert!(
            logs.iter()
                .any(|log| log.record.message == "safe inference failure"
                    && log.record.stage == "execute"
                    && log.record.level == storage_core::AgentLogLevel::Warn)
        );
        assert!(!task.cancel_token().is_cancelled());
        drive(&mut fixture.app, task.finish()).await.unwrap();
        assert!(task.is_cleanup_complete());
    }
}

#[tokio::test]
async fn cumulative_usage_is_committed_once_per_inference_and_survives_restore() {
    let mut f = Fixture::new();
    f.auto_inference.store(false, Ordering::Release);
    f.create("recent").await;
    f.snapshot(None).await;
    let mut usage = storage_core::subscribe_usage(f.storage());
    let gateway = f.gateway();
    let requests = f.inference.clone();
    for index in 0..2 {
        let mut job = std::pin::pin!(gateway.call(
            external(),
            f.owner,
            Default::default(),
            infer(json!([user("private input")]), None)
        ));
        assert!(futures_util::poll!(&mut job).is_pending());
        tick_until(&mut f.app, || requests.lock().unwrap().len() > index).await;
        let request = requests.lock().unwrap()[index].clone();
        let mut reply = response();
        reply.usage = Some(InferenceUsage {
            input_tokens: 10,
            output_tokens: 3,
            cache_hit_tokens: (index == 0).then_some(4),
        });
        request
            .reply
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(Ok(reply))
            .unwrap();
        let result = drive(&mut f.app, job).await.unwrap();
        assert!(!result.is_materialized());
        assert!(usage.has_changed().unwrap());
        assert_eq!(usage.borrow_and_update().inference_count, index as u64 + 1);
        for _ in 0..2 {
            f.value(Host::Append {
                block: "recent".into(),
                messages: result.clone(),
            })
            .await;
        }
        assert!(!usage.has_changed().unwrap());
    }
    let total = *usage.borrow();
    assert_eq!((total.input_tokens, total.output_tokens), (20, 6));
    assert_eq!(
        (total.cache_hit_tokens, total.cache_reported_input_tokens),
        (4, 10)
    );
    assert_eq!(f.read("recent").await.len(), 4);
    let refs = storage_core::with_pages(f.storage(), |pages| pages.read("recent")).unwrap();
    assert_eq!(refs.items()[0], refs.items()[1]);
    assert_eq!(refs.items()[2], refs.items()[3]);
    assert_ne!(refs.items()[0], refs.items()[2]);
    f.restore(1).await;
    assert!(f.read("recent").await.is_empty());
    assert_eq!(storage_core::token_usage(f.storage()), total);
    assert!(!usage.has_changed().unwrap());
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
}
