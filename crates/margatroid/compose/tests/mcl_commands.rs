mod common;

use address::WorldAddressExt;
use agent_core::{Agent, AgentState, WorldAgentExt};
use app_runtime_plugin::{RuntimePlugin, WorldEventExt};
use async_runtime_plugin::AsyncRuntimePlugin;
use core_plugin::{App, Entity, World};
use inference_core::*;
use lua_runtime_core::*;
use lua_runtime_plugin::LuaRuntimePlugin;
use mcl_core::*;
use mcl_plugin::{MclImportConfig, MclPlugin};
use prompt_resource_core::{ImportPrompt, Prompts};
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

trait ErrorValueExt {
    fn error_kind(self) -> MclErrorKind;
}

impl ErrorValueExt for Result<MclValue, MclError> {
    fn error_kind(self) -> MclErrorKind {
        let MclValue::Error(message) = self.expect("MCL failures must return values") else {
            panic!("expected an Error value")
        };
        assert_eq!(message["type"], "error");
        assert!(message["request_id"].is_string());
        let kind = message["message"]
            .as_str()
            .unwrap()
            .split_once(':')
            .unwrap()
            .0;
        serde_json::from_value(json!(kind)).unwrap()
    }
}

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

trait FixtureAgentState {
    fn fixture_state(
        &mut self,
        entity: Entity,
        state: AgentState,
        turn: Option<String>,
    ) -> Result<(), agent_core::AgentError>;
}
impl FixtureAgentState for World {
    fn fixture_state(
        &mut self,
        entity: Entity,
        state: AgentState,
        turn: Option<String>,
    ) -> Result<(), agent_core::AgentError> {
        if state == AgentState::Starting {
            let old = self.get_component::<Agent>(entity).unwrap();
            let new = Agent::new(
                old.workspace(),
                old.parent(),
                old.task_id().to_owned(),
                old.project_root().to_owned(),
            );
            self.insert_component(entity, new);
            return Ok(());
        }
        if state == AgentState::Closing {
            return self.agent_begin_close(entity);
        }
        self.agent_ready(entity)?;
        self.agent_set_turn(entity, turn)
    }
}
fn test_finish() -> tool_core::TaskFinish {
    Arc::new(|handle| {
        Box::pin(async move {
            handle.cancel();
            handle.finish_children().await
        })
    })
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

struct Fixture {
    app: App,
    owner: Entity,
    client: Entity,
    root: tempfile::TempDir,
    next: usize,
    inference: Arc<Mutex<Vec<InferenceRequest>>>,
    auto_inference: Arc<AtomicBool>,
    inference_submissions: Arc<Mutex<Vec<InferenceRequest>>>,
    tool_submissions: Arc<Mutex<Vec<RecordedToolRequest>>>,
    tools: Arc<Mutex<Vec<RecordedToolRequest>>>,
    tool_error: Arc<Mutex<Option<tool_core::ToolError>>>,
    tool_modes: Arc<Mutex<std::collections::BTreeMap<String, u8>>>,
    imports: Arc<Mutex<Vec<String>>>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let roots = MclImportConfig {
            prompt_root: root.path().join("prompts"),
            tool_root: root.path().join("tools"),
            sandbox_root: root.path().join("sandboxes"),
        };
        for path in [&roots.prompt_root, &roots.tool_root, &roots.sandbox_root] {
            fs::create_dir_all(path).unwrap();
        }
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default())
            .add_plugin(AsyncRuntimePlugin)
            .add_plugin(StoragePlugin::new())
            .add_plugin(MclPlugin::new().with_import_config(roots));
        let workspace = app.world_mut().spawn();
        let address = app.world_mut().register_address(workspace, "/unit").unwrap();
        app.world_mut().insert_component(workspace, address);
        let owner = app.world_mut().spawn();
        let client = app.world_mut().spawn();
        let address = app.world_mut().register_address(owner, "/unit/test").unwrap();
        app.world_mut().insert_component(owner, address);
        let address = app
            .world_mut()
            .register_address(client, "/clients/frontend")
            .unwrap();
        app.world_mut().insert_component(client, address);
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
        app.world_mut().insert_component(owner, test_tasks());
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
        let tool_modes = Arc::new(Mutex::new(std::collections::BTreeMap::<String, u8>::new()));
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
                    if let Some(mode) = configured_modes
                        .lock()
                        .unwrap()
                        .get(&request.call_id)
                        .copied()
                    {
                        let sender = request.reply.lock().unwrap().take().unwrap();
                        match mode {
                            1 | 2 => {
                                let _ = sender.send(Ok(ToolExecuteResponse {
                                    call_id: if mode == 1 {
                                        "wrong-call".into()
                                    } else {
                                        request.call_id.clone()
                                    },
                                    alias: if mode == 2 {
                                        "wrong-alias".into()
                                    } else {
                                        request.alias.clone()
                                    },
                                    content: "untrusted response".into(),
                                    images: vec![],
                                    failed: false,
                                }));
                            }
                            3 => drop(sender),
                            4 => {
                                let _ = sender.send(Err(tool_core::ToolError::new(
                                    tool_core::ToolErrorKind::CleanupFailed,
                                    "cleanup not proven",
                                )));
                            }
                            5 => {
                                let (handle, _input) = ToolTaskHandle::new(
                                    &ToolExecutionLimits::default(),
                                    request.call_id.clone(),
                                    request.alias.clone(),
                                    sender,
                                    world
                                        .get_component::<ToolTasks>(request.agent)
                                        .unwrap()
                                        .update_context(),
                                    request.turn.clone(),
                                    test_finish(),
                                )
                                .unwrap();
                                world
                                    .get_component::<ToolTasks>(request.agent)
                                    .unwrap()
                                    .register(request.id.clone(), handle)
                                    .unwrap();
                            }
                            _ => unreachable!(),
                        }
                        continue;
                    }
                    if let Some(error) = configured_error.lock().unwrap().clone() {
                        if let Some(sender) = request.reply.lock().unwrap().take() {
                            let _ = sender.send(Err(error));
                        }
                        continue;
                    }
                    let sender = request.reply.lock().unwrap().take().unwrap();
                    let (handle, _input) = ToolTaskHandle::new(
                        &ToolExecutionLimits::default(),
                        request.call_id.clone(),
                        request.alias.clone(),
                        sender,
                        world
                            .get_component::<ToolTasks>(request.agent)
                            .unwrap()
                            .update_context(),
                        request.turn.clone(),
                        test_finish(),
                    )
                    .unwrap();
                    handle
                        .return_result(Ok(ToolExecuteResponse {
                            call_id: request.call_id,
                            alias: request.alias,
                            content: request.arguments.to_string(),
                            images: vec![],
                            failed: false,
                        }))
                        .unwrap();
                    world
                        .get_component::<ToolTasks>(request.agent)
                        .unwrap()
                        .register(request.id.clone(), handle)
                        .unwrap();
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
                    .event_reader::<ImportPrompt>()
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    recorded
                        .lock()
                        .unwrap()
                        .push(format!("prompt:{}", request.alias));
                    if !world.contains_component::<Prompts>(request.owner) {
                        world.insert_component(request.owner, Prompts::new());
                    }
                    world
                        .get_component_mut::<Prompts>(request.owner)
                        .unwrap()
                        .insert(request.alias, request.path);
                    if let Some(sender) = request.reply.lock().unwrap().take() {
                        let _ = sender.send(Ok(()));
                    }
                }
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
                        .push(format!("sandbox:{}", request.alias));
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
            .on::<ImportPrompt>()
            .on::<ImportTool>()
            .on::<ImportSandbox>(),
        );
        Self {
            app,
            owner,
            client,
            root,
            next: 0,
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

    fn enqueue(
        &mut self,
        text: &str,
        arguments: Vec<Value>,
    ) -> oneshot::Receiver<Result<MclValue, MclError>> {
        self.next += 1;
        self.enqueue_as(
            format!("command-{}", self.next),
            self.client,
            None,
            self.owner,
            text,
            arguments,
        )
    }

    fn enqueue_as(
        &self,
        id: String,
        source: Entity,
        source_instance: Option<String>,
        target: Entity,
        text: &str,
        arguments: Vec<Value>,
    ) -> oneshot::Receiver<Result<MclValue, MclError>> {
        let arguments = if text.starts_with("EFFECT tool_call ?") {
            arguments
                .into_iter()
                .map(|value| {
                    // Fixtures construct assistant results; the caller explicitly unwraps calls before dispatch.
                    if let Some(messages) = value.as_array()
                        && let [message] = messages.as_slice()
                        && message["type"] == "assistant"
                    {
                        return message
                            .get("tool_calls")
                            .cloned()
                            .unwrap_or_else(|| json!([]));
                    }
                    value
                })
                .collect()
        } else {
            arguments
        };
        let (sender, receiver) = oneshot::channel();
        self.app.world().send_event(MclCommand {
            id,
            source: mcl_core::MclSource::Entity {
                entity: source,
                address: self
                    .app
                    .world()
                    .get_component::<address::Address>(source)
                    .unwrap()
                    .as_str()
                    .to_owned(),
                instance: source_instance,
            },
            target,
            instruction: MclInstruction {
                text: text.into(),
                arguments,
            },
            cancel: CancellationToken::new(),
            reply: Arc::new(Mutex::new(Some(sender))),
        });
        receiver
    }

    async fn command(&mut self, text: &str, arguments: Vec<Value>) -> Result<MclValue, MclError> {
        let mut receiver = self.enqueue(text, arguments);
        drive(&mut self.app, &mut receiver).await
    }

    fn vm(&mut self, id: &str) -> oneshot::Receiver<Result<(), LuaRuntimeError>> {
        let old = self.app.world().get_component::<Agent>(self.owner).unwrap();
        let component = Agent::new(
            old.workspace(),
            old.parent(),
            old.task_id().to_owned(),
            old.project_root().to_owned(),
        );
        self.app.world_mut().insert_component(self.owner, component);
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
        match execute_storage(
            self.app
                .world()
                .get_component::<AgentStorage>(self.owner)
                .unwrap(),
            StorageOperation::ReadHistory,
        )
        .unwrap()
        {
            StorageValue::History(records) => records,
            _ => panic!("history"),
        }
    }
}

async fn drive<T>(app: &mut App, receiver: &mut oneshot::Receiver<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.tick();
        match receiver.try_recv() {
            Ok(value) => return value,
            Err(oneshot::error::TryRecvError::Closed) => panic!("request reply was lost"),
            Err(oneshot::error::TryRecvError::Empty) => (),
        }
        assert!(Instant::now() < deadline, "request did not settle");
        tokio::task::yield_now().await;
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

fn messages(value: MclValue) -> Vec<Value> {
    match value {
        MclValue::Array(MessageArray::Message(messages)) => messages,
        _ => panic!("message array"),
    }
}

fn user(text: &str) -> Value {
    json!({"type": "user", "content": text})
}

#[tokio::test]
async fn typed_gateway_uses_agent_queue_storage_and_domain_replies() {
    let mut fixture = Fixture::new();
    fixture
        .app
        .world_mut()
        .insert_resource(address::ResourceRoots::new(fixture.root.path()));
    fixture.command("CREATE BLOCK typed", vec![]).await.unwrap();
    fixture
        .command("INJECT ? TO typed", vec![json!([user("private input")])])
        .await
        .unwrap();
    let gateway = fixture
        .app
        .world()
        .get_resource::<MessageGateway>()
        .unwrap()
        .clone();
    let owner = fixture.owner;
    let call = |action| {
        let gateway = gateway.clone();
        tokio::spawn(async move {
            gateway
                .call(
                    MclSource::External {
                        identity: "fixture".into(),
                        cancel: Default::default(),
                    },
                    owner,
                    Default::default(),
                    action,
                )
                .await
        })
    };
    let read = call(MessageAction::Evaluate(Expression::parse("typed").unwrap()));
    tick_until(&mut fixture.app, || read.is_finished()).await;
    let message = read.await.unwrap().unwrap();
    assert_eq!(message.len(), 1);
    let infer = call(MessageAction::Execute(
        Arc::new(EffectStep::Inference {
            turn: None,
            tag: None,
        }),
        message,
    ));
    tick_until(&mut fixture.app, || infer.is_finished()).await;
    let response = infer.await.unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&response).unwrap()[0]["content"],
        "response"
    );
    let tools = call(MessageAction::Execute(
        Arc::new(EffectStep::ToolCall { turn: None }),
        response,
    ));
    tick_until(&mut fixture.app, || tools.is_finished()).await;
    assert!(tools.await.unwrap().unwrap().empty());
    let history = fixture.history();
    let audits: Vec<_> = history
        .iter()
        .filter(|r| r.payload.get("operation").is_some())
        .collect();
    assert_eq!(
        audits
            .iter()
            .map(|r| r.content.as_str())
            .collect::<Vec<_>>(),
        ["eval", "inference", "toolcall"]
    );
    assert!(
        audits
            .iter()
            .all(|r| !r.payload.to_string().contains("private input"))
    );
    let queue = fixture
        .app
        .world()
        .get_component::<Agent>(owner)
        .unwrap()
        .operations();
    assert_eq!((queue.pending(), queue.active()), (0, 0));
    let queue = queue.clone();
    fixture
        .app
        .world_mut()
        .get_resource_mut::<async_runtime_plugin::AsyncRuntimeHandle>()
        .unwrap()
        .begin_drain();
    let rejected = call(MessageAction::Evaluate(Expression::parse("typed").unwrap()));
    tick_until(&mut fixture.app, || rejected.is_finished()).await;
    assert_eq!(rejected.await.unwrap().unwrap_err().kind, "Closed");
    queue.drain().await.unwrap();
}

#[tokio::test]
async fn message_blocks_reopen_without_clearing_and_self_inject_is_transactional() {
    let mut fixture = Fixture::new();
    fixture
        .command("CREATE BLOCK conversation", vec![])
        .await
        .unwrap();
    fixture
        .command(
            "INJECT ? TO conversation",
            vec![json!([user("first"), user("second")])],
        )
        .await
        .unwrap();
    fixture
        .command("CREATE BLOCK conversation", vec![])
        .await
        .unwrap();
    assert_eq!(
        messages(
            fixture
                .command("GET conversation[-1]", vec![])
                .await
                .unwrap()
        ),
        [user("second")]
    );
    fixture
        .command(
            "INJECT conversation[0] TO conversation[-1]",
            vec![],
        )
        .await
        .unwrap();
    assert_eq!(
        messages(
            fixture
                .command("GET conversation", vec![])
                .await
                .unwrap()
        ),
        [user("first"), user("second"), user("first")]
    );
    assert_eq!(
        fixture
            .command(
                "INJECT conversation[0] TO conversation[99]",
                vec![]
            )
            .await
            .error_kind(),
        MclErrorKind::InvalidRange
    );
    assert_eq!(
        messages(
            fixture
                .command("GET conversation", vec![])
                .await
                .unwrap()
        )
        .len(),
        3
    );
    fixture
        .command("INJECT [] TO conversation[0,2]", vec![])
        .await
        .unwrap();
    assert_eq!(
        messages(
            fixture
                .command("GET conversation", vec![])
                .await
                .unwrap()
        ),
        [user("first")]
    );
    assert!(fixture.history().iter().all(|record| record.kind == "mcl"));
}

#[tokio::test]
async fn temporary_blocks_are_vm_scoped_and_permanent_blocks_are_fallbacks() {
    let mut fixture = Fixture::new();
    let _ready = fixture.vm("first");
    fixture
        .command("CREATE TEMP BLOCK pending", vec![])
        .await
        .unwrap();
    fixture
        .command("CREATE BLOCK conversation", vec![])
        .await
        .unwrap();
    fixture
        .command(
            "INJECT ? TO pending",
            vec![json!([user("temporary")])],
        )
        .await
        .unwrap();
    fixture
        .command(
            "INJECT ? TO conversation",
            vec![json!([user("persistent")])],
        )
        .await
        .unwrap();
    let _ready = fixture.vm("second");
    assert_eq!(
        fixture
            .command("GET pending", vec![])
            .await
            .error_kind(),
        MclErrorKind::StorageFailed
    );
    fixture
        .command("CREATE TEMP BLOCK pending", vec![])
        .await
        .unwrap();
    assert!(messages(fixture.command("GET pending", vec![]).await.unwrap()).is_empty());
    assert_eq!(
        messages(
            fixture
                .command("GET conversation", vec![])
                .await
                .unwrap()
        ),
        [user("persistent")]
    );
}

#[tokio::test]
async fn config_preserves_typed_values_and_failed_writes_leave_previous_file() {
    let mut fixture = Fixture::new();
    for (path, value) in [
        ("visible_tools", json!(["bash", "read_file"])),
        ("limits.tokens", json!(2048)),
        ("limits.enabled", json!(true)),
        ("limits.ratio", json!(0.5)),
    ] {
        fixture
            .command("CONFIG SET ? ?", vec![json!(path), value])
            .await
            .unwrap();
    }
    fixture
        .command(
            "CONFIG SET ? ?",
            vec![json!("literal_date"), json!("1979-05-27")],
        )
        .await
        .unwrap();
    let datetime = toml::Value::Datetime("1979-05-27T07:32:00Z".parse().unwrap());
    fixture
        .command(
            "CONFIG SET ? ?",
            vec![
                json!("typed_datetime"),
                serde_json::to_value(&datetime).unwrap(),
            ],
        )
        .await
        .unwrap();
    let MclValue::Config(config) = fixture.command("CONFIG GET", vec![]).await.unwrap() else {
        panic!("config");
    };
    assert_eq!(config["typed_datetime"], datetime);
    assert_eq!(config["limits"]["tokens"].as_integer(), Some(2048));
    assert_eq!(config["literal_date"].as_str(), Some("1979-05-27"));
    assert_eq!(
        fixture
            .command(
                "CONFIG SET ? ?",
                vec![json!("limits.tokens.child"), json!(1)]
            )
            .await
            .error_kind(),
        MclErrorKind::ConfigTypeMismatch
    );
    assert_eq!(
        fixture
            .command("CONFIG SET ? ?", vec![json!("null"), Value::Null])
            .await
            .error_kind(),
        MclErrorKind::ConfigTypeMismatch
    );
    fixture
        .command("CONFIG DELETE ?", vec![json!("limits.tokens")])
        .await
        .unwrap();
    fixture
        .command("CONFIG DELETE ?", vec![json!("missing.key")])
        .await
        .unwrap();
    let MclValue::Config(config) = fixture.command("CONFIG GET", vec![]).await.unwrap() else {
        panic!("config");
    };
    assert!(config["limits"].as_table().unwrap().get("tokens").is_none());
    assert_eq!(config["limits"]["enabled"].as_bool(), Some(true));
}

#[tokio::test]
async fn imports_validate_dependencies_kind_and_cross_category_aliases_and_reread_prompts() {
    let mut fixture = Fixture::new();
    let prompt = fixture.root.path().join("prompts/margatroid/soul/dev");
    fs::create_dir_all(&prompt).unwrap();
    fs::write(prompt.join("prompt.toml"), "role = 'system'\n").unwrap();
    fs::write(prompt.join("content.md"), "original prompt").unwrap();
    let tool = fixture.root.path().join("tools/margatroid/bash/dev");
    fs::create_dir_all(&tool).unwrap();
    fs::write(tool.join("description.md"), "test tool").unwrap();
    fs::write(tool.join("input.schema.json"), "{}").unwrap();
    fs::write(tool.join("main.lua"), "function configure(arguments, context) return {timeout_ms=30000} end\nfunction execute() margatroid.task:return_result('test') end").unwrap();
    let sandbox = fixture.root.path().join("sandboxes/margatroid/policy/dev");
    fs::create_dir_all(&sandbox).unwrap();
    fs::write(sandbox.join("main.sh"), "#!/bin/sh\nexec \"$@\"\n").unwrap();
    fixture
        .command("IMPORT MESSAGE prompt:margatroid/soul:dev AS soul", vec![])
        .await
        .unwrap();
    assert_eq!(
        fixture
            .command("IMPORT TOOL tool:margatroid/bash:dev AS soul", vec![])
            .await
            .error_kind(),
        MclErrorKind::AliasConflict
    );
    assert_eq!(
        fixture
            .command("IMPORT TOOL prompt:margatroid/soul:dev AS other", vec![])
            .await
            .error_kind(),
        MclErrorKind::ImportDenied
    );
    assert_eq!(
        fixture
            .command(
                "IMPORT TOOL tool:margatroid/undeclared:dev AS other",
                vec![]
            )
            .await
            .error_kind(),
        MclErrorKind::ImportDenied
    );
    fixture
        .command("IMPORT TOOL tool:margatroid/bash:dev AS bash", vec![])
        .await
        .unwrap();
    fixture
        .command(
            "IMPORT SANDBOX sandbox:margatroid/policy:dev AS safe",
            vec![],
        )
        .await
        .unwrap();
    fixture
        .command("EFFECT sandbox_use ?", vec![json!(["safe"])])
        .await
        .unwrap();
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
    fixture
        .command("EFFECT sandbox_use ?", vec![json!([])])
        .await
        .unwrap();
    assert!(
        fixture
            .app
            .world()
            .get_component::<SelectedSandbox>(fixture.owner)
            .unwrap()
            .alias
            .is_none()
    );
    fixture
        .command("CREATE BLOCK conversation", vec![])
        .await
        .unwrap();
    fixture
        .command(
            "INJECT ? TO conversation",
            vec![json!([user("stored")])],
        )
        .await
        .unwrap();
    assert_eq!(
        messages(
            fixture
                .command(
                    "GET conversation, @soul, conversation",
                    vec![]
                )
                .await
                .unwrap()
        ),
        [
            user("stored"),
            json!({"type": "system", "content": "original prompt"}),
            user("stored")
        ]
    );
    fs::write(prompt.join("content.md"), "updated prompt").unwrap();
    assert_eq!(
        messages(fixture.command("GET @soul", vec![]).await.unwrap())[0]["content"],
        "updated prompt"
    );
    assert_eq!(fixture.imports.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn mcl_rejects_unsupported_stop_reason_before_inference_projection() {
    let mut fixture = Fixture::new();
    let input = json!([{"type":"assistant","content":"bad","stop_reason":"cancelled"}]);
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    assert!(matches!(
        fixture.command("EFFECT inference ?", vec![input]).await,
        Err(_) | Ok(MclValue::Error(_))
    ));
}

#[tokio::test]
async fn inference_converts_supported_message_shapes_and_preserves_history() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    let input = json!([user("question"), {"type": "assistant", "content": null, "tool_calls": [{"id": "call", "tool_name": "bash", "arguments": "{\"x\":1}"}]}, {"type": "tool_call", "tool_call_id": "call", "tool_name": "bash", "content": "done", "failed": false}, {"type": "assistant", "content": "completed fragment"}]);
    let result = fixture
        .command("EFFECT inference ?", vec![input])
        .await
        .unwrap();
    let MclValue::Inference {
        message,
        stop_reason,
    } = result
    else {
        panic!("inference");
    };
    assert_eq!(stop_reason, "completed");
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
    fixture.command("EFFECT finish_turn", vec![]).await.unwrap();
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
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    let MclValue::Inference {
        message,
        stop_reason,
    } = fixture
        .command("EFFECT inference ?", vec![json!([user("call the tool")])])
        .await
        .unwrap()
    else {
        panic!("inference must accept a structurally valid unknown tool")
    };
    assert_eq!(stop_reason, "tool_calls");
    assert_eq!(message["type"], "assistant");
    assert_eq!(message["tool_calls"][0]["id"], "unknown-call");
    assert_eq!(message["tool_calls"][0]["tool_name"], "unadvertised_tool");
    assert_eq!(
        serde_json::from_str::<Value>(message["tool_calls"][0]["arguments"].as_str().unwrap())
            .unwrap(),
        json!({"value":"kept"})
    );
    let results = messages(
        fixture
            .command("EFFECT tool_call ?", vec![json!([message])])
            .await
            .unwrap(),
    );
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["tool_call_id"], "unknown-call");
    assert_eq!(results[0]["tool_name"], "unadvertised_tool");
    assert_eq!(results[0]["failed"], true);
    assert_eq!(results[0]["content"], "tool is not imported");
    assert!(fixture.tools.lock().unwrap().is_empty());
    server.await.unwrap();
}

#[tokio::test]
async fn no_turn_is_dispatched_as_free_call_without_implicit_binding() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    let result = fixture
        .command("EFFECT inference ?", vec![json!([user("question")])])
        .await
        .unwrap();
    assert!(
        matches!(result, MclValue::Inference { stop_reason, .. } if stop_reason == "completed")
    );
    assert_eq!(fixture.inference_submissions.lock().unwrap().len(), 1);
    let calls = json!([{"type": "assistant", "content": null, "tool_calls": [{"id": "call", "tool_name": "bash", "arguments": "{}"}]}]);
    let result = messages(
        fixture
            .command("EFFECT tool_call ?", vec![calls])
            .await
            .unwrap(),
    );
    assert_eq!(result[0]["failed"], false);
    assert_eq!(result[0]["tool_call_id"], "call");
    assert_eq!(fixture.inference.lock().unwrap().len(), 1);
    assert!(fixture.inference.lock().unwrap()[0].turn.is_none());
    assert_eq!(fixture.tools.lock().unwrap().len(), 1);
    assert!(fixture.tools.lock().unwrap()[0].turn.is_none());
    assert_eq!(fixture.tool_submissions.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn tool_results_preserve_order_and_return_without_waiting_for_tool_vm_end() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    let expected_turn = fixture
        .app
        .world()
        .get_component::<Agent>(fixture.owner)
        .unwrap()
        .turn()
        .clone()
        .unwrap();
    let calls = json!([{"type": "assistant", "content": null, "tool_calls": [{"id": "first", "tool_name": "bash", "arguments": "{\"n\":1}"}, {"id": "hidden", "tool_name": "private", "arguments": "{}"}, {"id": "last", "tool_name": "bash", "arguments": "{\"n\":2}"}]}]);
    let results = messages(
        fixture
            .command("EFFECT tool_call ? ?", vec![calls, json!(expected_turn)])
            .await
            .unwrap(),
    );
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
    fixture.command("EFFECT finish_turn", vec![]).await.unwrap();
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
    let MclValue::Turn(turn) = fixture.command("EFFECT start_turn", vec![]).await.unwrap() else {
        panic!("turn result");
    };
    fixture
        .tool_modes
        .lock()
        .unwrap()
        .insert("pending".into(), 5);
    let mut receiver = fixture.enqueue(
        "EFFECT tool_call ? ?",
        vec![
            json!([{"type":"assistant","tool_calls":[
                {"id":"pending","tool_name":"bash","arguments":"{}"},
                {"id":"background","tool_name":"bash","arguments":"{\"background\":true}"}
            ]}]),
            json!(turn),
        ],
    );
    let recorded = fixture.tools.clone();
    tick_until(&mut fixture.app, || recorded.lock().unwrap().len() == 2).await;
    assert!(receiver.try_recv().is_err());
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
    let turn = fixture
        .app
        .world()
        .get_component::<Agent>(fixture.owner)
        .unwrap()
        .turn()
        .clone()
        .unwrap();
    fixture
        .app
        .world_mut()
        .agent_abort_turn(fixture.owner, &turn)
        .unwrap();
    assert_eq!(tasks.abort_unreturned(&turn), 1);
    let results = messages(drive(&mut fixture.app, &mut receiver).await.unwrap());
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["tool_call_id"], "pending");
    assert_eq!(results[0]["content"], "Tool call aborted.");
    assert_eq!(results[0]["failed"], true);
    assert_eq!(results[1]["tool_call_id"], "background");
    assert_eq!(results[1]["failed"], false);
    assert!(pending.cancel_token().is_cancelled());
    assert!(!background.cancel_token().is_cancelled());
    fixture.command("EFFECT finish_turn", vec![]).await.unwrap();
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
    assert!(
        fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap().operations().active() == 0
    );
}

#[tokio::test]
async fn inference_does_not_block_same_agent_config_or_other_agents() {
    let mut fixture = Fixture::new();
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    fixture.auto_inference.store(false, Ordering::Release);
    let mut first = fixture.enqueue("EFFECT inference ?", vec![json!([user("question")])]);
    let mut queued = fixture.enqueue("CONFIG SET ? ?", vec![json!("ordered"), json!(true)]);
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
    let mut other_reply = fixture.enqueue_as(
        "other-read".into(),
        fixture.client,
        None,
        other,
        "CONFIG GET",
        vec![],
    );
    assert!(matches!(
        drive(&mut fixture.app, &mut other_reply).await.unwrap(),
        MclValue::Config(_)
    ));
    drive(&mut fixture.app, &mut queued).await.unwrap();
    assert!(first.try_recv().is_err());
    let request = fixture.inference.lock().unwrap()[0].clone();
    request
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(response()))
        .unwrap();
    drive(&mut fixture.app, &mut first).await.unwrap();
}

#[tokio::test]
async fn closing_queue_cancels_domain_and_waits_for_reply_before_drain() {
    let mut fixture = Fixture::new();
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    fixture.auto_inference.store(false, Ordering::Release);
    let mut first = fixture.enqueue("EFFECT inference ?", vec![json!([user("question")])]);
    let recorded = fixture.inference.clone();
    tick_until(&mut fixture.app, || !recorded.lock().unwrap().is_empty()).await;
    let queue = fixture.app.world().get_component::<Agent>(fixture.owner).unwrap().operations().clone();
    queue.close();
    let mut queued = fixture.enqueue("CONFIG SET ? ?", vec![json!("must_not_exist"), json!(true)]);

    let request = fixture.inference.lock().unwrap()[0].clone();
    assert!(request.cancel.is_cancelled());
    let mut waiting = Box::pin(queue.drain());
    assert!(
        tokio::time::timeout(Duration::from_millis(5), &mut waiting)
            .await
            .is_err()
    );
    request
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(InferenceResponse::empty_completed()))
        .unwrap();
    drive(&mut fixture.app, &mut first).await.unwrap();
    assert_eq!(
        drive(&mut fixture.app, &mut queued).await.error_kind(),
        MclErrorKind::Closed
    );
    waiting.await.unwrap();
    let storage = fixture
        .app
        .world()
        .get_component::<AgentStorage>(fixture.owner)
        .unwrap();
    let StorageValue::Config(config) =
        execute_storage(storage, StorageOperation::ReadConfig).unwrap()
    else {
        panic!("config");
    };
    assert!(!config.contains_key("must_not_exist"));
    assert_eq!(
        fixture.command("CONFIG GET", vec![]).await.error_kind(),
        MclErrorKind::Closed
    );
}

#[tokio::test]
async fn ready_targets_agent_and_wake_consumes_the_agent_wait_slot_without_a_vm() {
    let mut fixture = Fixture::new();
    fixture
        .app
        .world_mut()
        .fixture_state(fixture.owner, AgentState::Starting, None)
        .unwrap();
    fixture.command("EFFECT ready", vec![]).await.unwrap();
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .state(),
        AgentState::Running
    );
    assert!(
        fixture
            .app
            .world()
            .get_component::<DriverLuaVm>(fixture.owner)
            .is_none()
    );
    fixture.command("EFFECT wake", vec![]).await.unwrap();
    let slot = fixture
        .app
        .world()
        .get_component::<Agent>(fixture.owner)
        .unwrap()
        .wake_slot();
    agent_core::AgentWakeSlot::wait(slot).await.unwrap();
}
#[tokio::test]
async fn finish_turn_waits_for_real_inference_cleanup_and_keeps_abort_control() {
    let mut fixture = Fixture::new();
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    let turn = fixture
        .app
        .world()
        .get_component::<Agent>(fixture.owner)
        .unwrap()
        .turn()
        .clone()
        .unwrap();
    let (release, waiting) = oneshot::channel();
    let cancel = CancellationToken::new();
    fixture
        .app
        .world_mut()
        .get_component_mut::<ActiveInference>(fixture.owner)
        .unwrap()
        .current = Some(attached_inference(
        InferenceHandle {
            request_id: "active".into(),
            turn: Some(turn.clone()),
            cancel: cancel.clone(),
            stop_stream: Arc::new(|| {}),
            task: Arc::new(InferenceTaskState::default()),
            source_alive: Arc::new(AtomicBool::new(true)),
        },
        tokio::spawn(async move {
            waiting.await.unwrap();
        }),
    ));
    let mut reply = fixture.enqueue("EFFECT finish_turn", vec![]);
    for _ in 0..10 {
        fixture.app.tick();
        tokio::task::yield_now().await;
    }
    assert!(
        reply.try_recv().is_err(),
        "finish_turn returned before real cleanup"
    );
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .state(),
        AgentState::Running
    );
    fixture
        .app
        .world()
        .get_component::<ActiveInference>(fixture.owner)
        .unwrap()
        .current
        .as_ref()
        .unwrap()
        .cancel();
    assert!(cancel.is_cancelled());
    fixture
        .app
        .world_mut()
        .agent_abort_turn(fixture.owner, &turn)
        .unwrap();
    release.send(()).unwrap();
    tokio::task::yield_now().await;
    assert_eq!(
        drive(&mut fixture.app, &mut reply).await.unwrap(),
        MclValue::Unit
    );
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .state(),
        AgentState::Running
    );
    assert!(
        fixture
            .app
            .world()
            .get_component::<ActiveInference>(fixture.owner)
            .unwrap()
            .current
            .is_none()
    );
}

#[tokio::test]
async fn history_append_records_messages_once_and_keeps_command_audits_separate() {
    let mut fixture = Fixture::new();
    fixture
        .command(
            "EFFECT history_append ?",
            vec![json!([user("one"), user("two")])],
        )
        .await
        .unwrap();
    let records = fixture.history();
    assert_eq!(
        records
            .iter()
            .filter(|record| record.kind == "message")
            .count(),
        2
    );
    assert_eq!(
        records.iter().filter(|record| record.kind == "mcl").count(),
        1
    );
    let payloads = records
        .iter()
        .filter(|record| record.kind == "message")
        .map(|record| record.payload.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        payloads
            .iter()
            .map(|v| v["content"].clone())
            .collect::<Vec<_>>(),
        [json!("one"), json!("two")]
    );
    assert!(payloads.iter().all(|v| v["sequence"].as_u64().is_some()));
    assert_eq!(
        fixture
            .command(
                "EFFECT history_append ?",
                vec![json!([{"type": "unknown"}])]
            )
            .await
            .error_kind(),
        MclErrorKind::InvalidMessage
    );
    assert_eq!(
        fixture
            .history()
            .iter()
            .filter(|record| record.kind == "message")
            .count(),
        2
    );
}

#[tokio::test]
async fn rejects_duplicate_inflight_ids_and_allows_same_id_after_completion() {
    let mut fixture = Fixture::new();
    let mut first = fixture.enqueue_as(
        "same".into(),
        fixture.client,
        None,
        fixture.owner,
        "CONFIG GET",
        vec![],
    );
    let mut duplicate = fixture.enqueue_as(
        "same".into(),
        fixture.client,
        None,
        fixture.owner,
        "CONFIG GET",
        vec![],
    );
    assert_eq!(
        drive(&mut fixture.app, &mut duplicate).await.error_kind(),
        MclErrorKind::ParseFailed
    );
    drive(&mut fixture.app, &mut first).await.unwrap();
    let mut next = fixture.enqueue_as(
        "same".into(),
        fixture.client,
        None,
        fixture.owner,
        "CONFIG SET ? ?",
        vec![json!("repeat"), json!(true)],
    );
    drive(&mut fixture.app, &mut next).await.unwrap();
}

#[tokio::test]
async fn reusing_a_completed_request_id_creates_distinct_background_task_addresses() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    for _ in 0..2 {
        let calls = json!([{"type":"assistant","tool_calls":[{"id":"call","tool_name":"bash","arguments":"{}"}]}]);
        let mut receiver = fixture.enqueue_as(
            "reused".into(),
            fixture.client,
            None,
            fixture.owner,
            "EFFECT tool_call ?",
            vec![calls],
        );
        drive(&mut fixture.app, &mut receiver).await.unwrap();
    }
    let tasks = fixture
        .app
        .world()
        .get_component::<ToolTasks>(fixture.owner)
        .unwrap()
        .list();
    assert_eq!(tasks.len(), 2);
    assert_ne!(tasks[0].0, tasks[1].0);
}

#[tokio::test]
async fn inference_error_is_a_value_and_finish_turn_waits_for_cleanup() {
    for kind in [
        InferenceErrorKind::RequestFailed,
        InferenceErrorKind::ResponseStatus,
        InferenceErrorKind::Timeout,
        InferenceErrorKind::CleanupFailed,
    ] {
        let mut fixture = Fixture::new();
        fixture.auto_inference.store(false, Ordering::Release);
        let MclValue::Turn(turn) = fixture.command("EFFECT start_turn", vec![]).await.unwrap()
        else {
            panic!("turn result");
        };
        let mut reply = fixture.enqueue(
            "EFFECT inference ? ?",
            vec![json!([user("hello")]), json!(turn)],
        );
        let requests = fixture.inference.clone();
        tick_until(&mut fixture.app, || !requests.lock().unwrap().is_empty()).await;
        let request = requests.lock().unwrap()[0].clone();
        let (release, waiting) = oneshot::channel();
        let cancel = CancellationToken::new();
        fixture
            .app
            .world_mut()
            .get_component_mut::<ActiveInference>(fixture.owner)
            .unwrap()
            .current = Some(attached_inference(
            InferenceHandle {
                request_id: request.id.clone(),
                turn: request.turn.clone(),
                cancel: cancel.clone(),
                stop_stream: Arc::new(|| {}),
                task: Arc::new(InferenceTaskState::default()),
                source_alive: Arc::new(AtomicBool::new(true)),
            },
            tokio::spawn(async move {
                waiting.await.unwrap();
            }),
        ));
        request
            .reply
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(Err(InferenceError::new(kind, "safe failure")))
            .unwrap();
        let MclValue::Inference {
            message,
            stop_reason,
        } = drive(&mut fixture.app, &mut reply).await.unwrap()
        else {
            panic!("inference value")
        };
        assert_eq!(stop_reason, "error");
        assert_eq!(
            message,
            json!({"type": "error", "code":format!("{kind:?}"), "message": format!("{kind:?}: safe failure"), "request_id": request.id})
        );
        assert_eq!(
            fixture
                .app
                .world()
                .get_component::<Agent>(fixture.owner)
                .unwrap()
                .state(),
            AgentState::Running
        );
        let mut finish = fixture.enqueue("EFFECT finish_turn", vec![]);
        for _ in 0..10 {
            fixture.app.tick();
            tokio::task::yield_now().await;
        }
        assert!(
            finish.try_recv().is_err(),
            "finish_turn completed before cleanup"
        );
        assert_eq!(
            fixture
                .app
                .world()
                .get_component::<Agent>(fixture.owner)
                .unwrap()
                .state(),
            AgentState::Running
        );
        let active = fixture
            .app
            .world()
            .get_component::<ActiveInference>(fixture.owner)
            .unwrap()
            .current
            .as_ref()
            .unwrap();
        assert!(!active.is_finished());
        active.cancel();
        assert!(cancel.is_cancelled());
        release.send(()).unwrap();
        tokio::task::yield_now().await;
        assert_eq!(
            drive(&mut fixture.app, &mut finish).await.unwrap(),
            MclValue::Unit
        );
        let agent = fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap();
        assert_eq!(agent.state(), AgentState::Running);
        assert!(agent.turn().is_none());
        assert!(
            fixture
                .app
                .world()
                .get_component::<ActiveInference>(fixture.owner)
                .unwrap()
                .current
                .is_none()
        );
    }
}

#[tokio::test]
async fn inference_error_does_not_finish_a_replacement_turn() {
    let mut fixture = Fixture::new();
    fixture.auto_inference.store(false, Ordering::Release);
    let MclValue::Turn(turn) = fixture.command("EFFECT start_turn", vec![]).await.unwrap() else {
        panic!("turn result");
    };
    let mut reply = fixture.enqueue(
        "EFFECT inference ? ?",
        vec![json!([user("hello")]), json!(turn)],
    );
    let requests = fixture.inference.clone();
    tick_until(&mut fixture.app, || !requests.lock().unwrap().is_empty()).await;
    let request = requests.lock().unwrap()[0].clone();
    fixture
        .app
        .world_mut()
        .agent_abort_turn(fixture.owner, request.turn.as_deref().unwrap())
        .unwrap();
    fixture
        .app
        .world_mut()
        .fixture_state(
            fixture.owner,
            AgentState::Running,
            Some("replacement".into()),
        )
        .unwrap();
    request
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Err(InferenceError::new(
            InferenceErrorKind::Timeout,
            "safe failure",
        )))
        .unwrap();
    let MclValue::Inference { message, .. } = drive(&mut fixture.app, &mut reply).await.unwrap()
    else {
        panic!("inference value")
    };
    assert_eq!(
        message,
        json!({"type":"error", "code":"Timeout", "message":"Timeout: safe failure", "request_id":request.id})
    );
    let agent = fixture
        .app
        .world()
        .get_component::<Agent>(fixture.owner)
        .unwrap();
    assert_eq!(agent.state(), AgentState::Running);
    assert_eq!(agent.turn().as_deref(), Some("replacement"));
}

#[tokio::test]
async fn model_set_returns_unit_updates_runtime_and_publishes_without_changing_settings() {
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
    let before = fixture.command("CONFIG GET", vec![]).await.unwrap();
    for temperature in [0.25, 0.75] {
        assert_eq!(
            fixture
                .command(
                    "EFFECT model_set ?",
                    vec![json!({
                        "model":"selected", "temperature":temperature, "top_p":0.9,
                        "max_output_tokens":256, "stop":["END"]
                    })]
                )
                .await
                .unwrap(),
            MclValue::Unit
        );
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
        assert_eq!(fixture.command("CONFIG GET", vec![]).await.unwrap(), before);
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
            .command("EFFECT model_set ?", vec![json!({"model":"missing"})])
            .await
            .error_kind(),
        MclErrorKind::EffectFailed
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
async fn bundled_drivers_record_inference_error_messages_and_keep_running_while_cleanup_finishes() {
    for (role, source) in [(
        "assistant",
        include_str!("../../../../resources/agent-drivers/margatroid/assistant/dev/main.lua"),
    )] {
        for kind in [
            InferenceErrorKind::RequestFailed,
            InferenceErrorKind::ResponseStatus,
            InferenceErrorKind::Timeout,
            InferenceErrorKind::CleanupFailed,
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
            fixture
                .command("CONFIG SET ? ?", vec![json!("inference"), json!({})])
                .await
                .unwrap();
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
            fixture
                .command(
                    "CONFIG SET ? ?",
                    vec![json!("initialization"), initial["initialization"].clone()],
                )
                .await
                .unwrap();
            for instruction in initial["initialization"]["default"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|entry| entry["command"].as_str())
                .filter(|line| line.starts_with("IMPORT "))
            {
                let address = instruction.split_whitespace().nth(2).unwrap();
                let (kind, rest) = address.split_once(':').unwrap();
                let (name, version) = rest.rsplit_once(':').unwrap();
                let root = match kind {
                    "prompt" => "prompts",
                    "tool" => "tools",
                    "sandbox" => "sandboxes",
                    _ => unreachable!(),
                };
                let directory = fixture.root.path().join(root).join(name).join(version);
                fs::create_dir_all(&directory).unwrap();
                match kind {
                    "prompt" => {
                        fs::write(directory.join("prompt.toml"), "role='system'\n").unwrap();
                        fs::write(directory.join("content.md"), "test instructions").unwrap();
                    }
                    "tool" => {
                        fs::write(directory.join("description.md"), "test tool").unwrap();
                        fs::write(directory.join("input.schema.json"), "{}").unwrap();
                        fs::write(directory.join("main.lua"), "function configure(arguments, context) return {timeout_ms=30000} end\nfunction execute() margatroid.task:return_result('test') end").unwrap();
                    }
                    "sandbox" => {
                        fs::write(directory.join("main.sh"), "#!/bin/sh\nexec \"$@\"\n").unwrap()
                    }
                    _ => unreachable!(),
                }
            }
            for key in ["sandbox"] {
                fixture
                    .command("CONFIG SET ? ?", vec![json!(key), json!([])])
                    .await
                    .unwrap();
            }
            fixture
                .app
                .world_mut()
                .fixture_state(fixture.owner, AgentState::Starting, None)
                .unwrap();
            let environment = LuaEnvironment {
                globals: std::collections::BTreeMap::from([("execution_context".into(),LuaBinding::Value(LuaValue::from_json(json!({
                    "workspace":{"address":"/unit"},"arguments":{"node_name":"test","alias":"Bundled fixture","path":"."}
                })).unwrap()))]),modules:Default::default(),
            };
            let (sender, mut started) = oneshot::channel();
            fixture.app.world().send_event(StartDriverLuaVm {
                owner: fixture.owner,
                workspace,
                program: LuaProgram {
                    source: source.to_owned(),
                    origin: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                        .join("../../../resources/agent-drivers/margatroid")
                        .join(role)
                        .join("dev/main.lua"),
                },
                environment,
                reply: Arc::new(Mutex::new(Some(sender))),
            });
            let instance = drive(&mut fixture.app, &mut started).await.unwrap();
            // Model selection belongs to the caller after the main Driver is ready.
            assert!(
                fixture
                    .app
                    .world()
                    .get_component::<AgentInferenceConfig>(fixture.owner)
                    .is_none()
            );
            assert!(matches!(
                fixture
                    .command("EFFECT model_set ?", vec![json!({"model":"test/model"})])
                    .await
                    .unwrap(),
                MclValue::Unit
            ));
            fixture
                .app
                .world_mut()
                .fixture_state(fixture.owner, AgentState::Running, None)
                .unwrap();
            let waiting = fixture
                .app
                .world()
                .get_component::<Agent>(fixture.owner)
                .unwrap()
                .wake_slot();
            tick_until(&mut fixture.app, || waiting.lock().unwrap().is_waiting()).await;
            let index = 0;
            fixture
                .command(
                    "INJECT ? TO pending[-1]",
                    vec![json!([user(&format!("message-{index}"))])],
                )
                .await
                .unwrap();
            fixture.command("EFFECT wake", vec![]).await.unwrap();
            let recorded = fixture.inference.clone();
            tick_until(&mut fixture.app, || recorded.lock().unwrap().len() > index).await;
            let request = recorded.lock().unwrap()[index].clone();
            assert!(request.tag.as_ref().unwrap()["token"].is_string());
            // The reply can precede task exit: finish_turn must retain this handle
            // and Working state until the inference supervisor really exits.
            let (release, waiting) = oneshot::channel();
            let cancel = CancellationToken::new();
            fixture
                .app
                .world_mut()
                .get_component_mut::<ActiveInference>(fixture.owner)
                .unwrap()
                .current = Some(attached_inference(
                InferenceHandle {
                    request_id: request.id.clone(),
                    turn: request.turn.clone(),
                    cancel: cancel.clone(),
                    stop_stream: Arc::new(|| {}),
                    task: Arc::new(InferenceTaskState::default()),
                    source_alive: Arc::new(AtomicBool::new(true)),
                },
                tokio::spawn(async move {
                    waiting.await.unwrap();
                }),
            ));
            request
                .reply
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(Err(InferenceError::new(kind, "safe inference failure")))
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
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
            let logs = storage_core::read_agent_logs(
                fixture
                    .app
                    .world()
                    .get_component::<AgentStorage>(fixture.owner)
                    .unwrap(),
                None,
                100,
            )
            .unwrap();
            assert!(logs.is_empty());
            let active = fixture
                .app
                .world()
                .get_component::<ActiveInference>(fixture.owner)
                .unwrap()
                .current
                .as_ref()
                .unwrap()
                .clone();
            assert!(!active.is_finished());
            assert!(!cancel.is_cancelled());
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
                tokio::task::yield_now().await;
            }
            assert!(!exited.load(Ordering::Acquire));
            let (sender, mut stopped) = oneshot::channel();
            fixture.app.world().send_event(StopDriverLuaVm {
                instance,
                reply: Arc::new(Mutex::new(Some(sender))),
            });
            drive(&mut fixture.app, &mut stopped).await.unwrap();
        }
    }
}

#[tokio::test]
async fn callers_must_supply_their_own_address_before_any_mcl_side_effect() {
    let mut fixture = Fixture::new();
    for (index, source_address) in ["", "/unit/test", "entity:2:0"].into_iter().enumerate() {
        let (sender, mut receiver) = oneshot::channel();
        fixture.app.world().send_event(MclCommand {
            id: format!("bad-source-{index}"),
            source: mcl_core::MclSource::Entity {
                entity: fixture.client,
                address: source_address.into(),
                instance: None,
            },
            target: fixture.owner,
            instruction: MclInstruction {
                text: "CONFIG SET ? ?".into(),
                arguments: vec![json!("unexpected"), json!(true)],
            },
            cancel: CancellationToken::new(),
            reply: Arc::new(Mutex::new(Some(sender))),
        });
        assert_eq!(
            drive(&mut fixture.app, &mut receiver).await.error_kind(),
            MclErrorKind::SourceInvalid
        );
    }
    assert!(fixture.history().is_empty());
    let MclValue::Config(config) = fixture.command("CONFIG GET", vec![]).await.unwrap() else {
        panic!("config")
    };
    assert!(!config.contains_key("unexpected"));
}

#[tokio::test]
async fn one_executor_records_mcl_caller_addresses_and_message_types_with_content_and_payload() {
    let mut fixture = Fixture::new();
    for (source, address, text) in [
        (fixture.client, "/clients/frontend", "from client"),
        (fixture.owner, "/unit/test", "from driver"),
    ] {
        let payload = json!({"type":"user", "content":text});
        let mut reply = fixture.enqueue_as(
            format!("append-{text}"),
            source,
            None,
            fixture.owner,
            "EFFECT history_append ?",
            vec![json!([payload.clone()])],
        );
        drive(&mut fixture.app, &mut reply).await.unwrap();
        let history = fixture.history();
        let record = history
            .iter()
            .find(|row| row.kind == "message" && row.content == text)
            .unwrap();
        assert!(record.source.is_none());
        let mut expected = payload.clone();
        expected["sequence"] = record.payload["sequence"].clone();
        assert!(expected["sequence"].as_u64().is_some());
        assert_eq!(record.payload, expected);
        let audit = history
            .iter()
            .find(|row| row.kind == "mcl" && row.payload["id"] == format!("append-{text}"))
            .unwrap();
        assert_eq!(audit.source.as_deref(), Some(address));
        assert_eq!(audit.content, "EFFECT history_append ?");
        assert_eq!(audit.payload["text"], audit.content);
    }
}

#[tokio::test]
async fn all_tool_errors_return_failed_results_and_leave_turn_completion_to_driver() {
    for kind in [
        tool_core::ToolErrorKind::InvalidRequest,
        tool_core::ToolErrorKind::AgentMissing,
        tool_core::ToolErrorKind::TaskMissing,
        tool_core::ToolErrorKind::DuplicateTask,
        tool_core::ToolErrorKind::AliasMissing,
        tool_core::ToolErrorKind::InvalidArguments,
        tool_core::ToolErrorKind::InvalidDefinition,
        tool_core::ToolErrorKind::ReadFailed,
        tool_core::ToolErrorKind::Closed,
        tool_core::ToolErrorKind::SubmitFailed,
        tool_core::ToolErrorKind::SandboxUnavailable,
        tool_core::ToolErrorKind::RunnerStartFailed,
        tool_core::ToolErrorKind::RunnerProtocolFailed,
        tool_core::ToolErrorKind::ExecutionFailed,
        tool_core::ToolErrorKind::OutputTooLarge,
        tool_core::ToolErrorKind::Timeout,
        tool_core::ToolErrorKind::Cancelled,
        tool_core::ToolErrorKind::TaskPanicked,
        tool_core::ToolErrorKind::CleanupFailed,
        tool_core::ToolErrorKind::AlreadyReturned,
        tool_core::ToolErrorKind::MissingReturn,
        tool_core::ToolErrorKind::InputClosed,
        tool_core::ToolErrorKind::InputFull,
    ] {
        let mut fixture = Fixture::new();
        let _ready = fixture.vm("same-vm");
        fixture.add_tool("bash_exec");
        fixture.command("EFFECT start_turn", vec![]).await.unwrap();
        *fixture.tool_error.lock().unwrap() = Some(tool_core::ToolError::new(
            kind,
            "shell failed after cleanup",
        ));
        let calls = json!([{"type":"assistant","tool_calls":[{"id":"sleep-call","tool_name":"bash_exec","arguments":"{\"cmd\":\"sleep 11\"}"}]}]);
        let MclValue::Array(MessageArray::Message(results)) = fixture
            .command("EFFECT tool_call ?", vec![calls])
            .await
            .unwrap()
        else {
            panic!("tool result")
        };
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["failed"], true);
        assert_eq!(results[0]["tool_call_id"], "sleep-call");
        assert!(
            results[0]["content"]
                .as_str()
                .unwrap()
                .contains("shell failed after cleanup")
        );
        fixture
            .command("EFFECT history_append ?", vec![json!(results)])
            .await
            .unwrap();
        fixture.command("EFFECT finish_turn", vec![]).await.unwrap();
        assert_eq!(
            fixture
                .app
                .world()
                .get_component::<Agent>(fixture.owner)
                .unwrap()
                .state(),
            AgentState::Running
        );
        fixture.command("EFFECT start_turn", vec![]).await.unwrap();
        assert!(matches!(
            fixture.command("CONFIG GET", vec![]).await.unwrap(),
            MclValue::Config(_)
        ));
        assert_eq!(
            fixture
                .app
                .world()
                .get_component::<DriverLuaVm>(fixture.owner)
                .unwrap()
                .instance
                .start_id,
            "same-vm"
        );
        assert!(
            !fixture
                .app
                .world()
                .get_component::<DriverLuaVm>(fixture.owner)
                .unwrap()
                .cancel
                .is_cancelled()
        );
    }
}

#[tokio::test]
async fn tool_cleanup_failures_return_failed_messages_and_preserve_the_turn() {
    for kind in [
        tool_core::ToolErrorKind::CleanupFailed,
        tool_core::ToolErrorKind::TaskPanicked,
    ] {
        let mut fixture = Fixture::new();
        let _ready = fixture.vm("same-vm");
        fixture.add_tool("bash_exec");
        fixture.command("EFFECT start_turn", vec![]).await.unwrap();
        *fixture.tool_error.lock().unwrap() =
            Some(tool_core::ToolError::new(kind, "cleanup not proven"));
        let calls = json!([{"type":"assistant","tool_calls":[{"id":"call","tool_name":"bash_exec","arguments":"{}"}]}]);
        let results = messages(
            fixture
                .command("EFFECT tool_call ?", vec![calls])
                .await
                .unwrap(),
        );
        assert_eq!(results[0]["type"], "tool_call");
        assert_eq!(results[0]["tool_call_id"], "call");
        assert_eq!(results[0]["tool_name"], "bash_exec");
        assert_eq!(results[0]["failed"], true);
        assert!(
            results[0]["content"]
                .as_str()
                .unwrap()
                .contains("cleanup not proven")
        );
        assert_eq!(
            fixture
                .app
                .world()
                .get_component::<Agent>(fixture.owner)
                .unwrap()
                .state(),
            AgentState::Running
        );
        assert!(
            fixture
                .history()
                .iter()
                .all(|record| record.kind != "message")
        );
        fixture.command("EFFECT finish_turn", vec![]).await.unwrap();
        fixture.command("EFFECT start_turn", vec![]).await.unwrap();
        assert!(matches!(
            fixture.command("CONFIG GET", vec![]).await.unwrap(),
            MclValue::Config(_)
        ));
    }
}

#[tokio::test]
async fn mixed_tool_batch_keeps_all_calls_after_backend_and_association_failures() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    *fixture.tool_modes.lock().unwrap() = std::collections::BTreeMap::from([
        ("wrong-id".into(), 1),
        ("wrong-alias".into(), 2),
        ("closed".into(), 3),
        ("cleanup".into(), 4),
    ]);
    let ids = [
        "first",
        "wrong-id",
        "wrong-alias",
        "closed",
        "cleanup",
        "last",
    ];
    let calls = ids
        .iter()
        .map(|id| json!({"id":id,"tool_name":"bash","arguments":"{}"}))
        .collect::<Vec<_>>();
    let results = messages(
        fixture
            .command(
                "EFFECT tool_call ?",
                vec![json!([{"type":"assistant","tool_calls":calls}])],
            )
            .await
            .unwrap(),
    );
    assert_eq!(results.len(), ids.len());
    for (index, (message, id)) in results.iter().zip(ids).enumerate() {
        assert_eq!(message["type"], "tool_call");
        assert_eq!(message["tool_call_id"], id);
        assert_eq!(message["tool_name"], "bash");
        assert_eq!(message["failed"], index != 0 && index != 5);
    }
    assert!(
        results[1]["content"]
            .as_str()
            .unwrap()
            .contains("association")
    );
    assert!(
        results[2]["content"]
            .as_str()
            .unwrap()
            .contains("association")
    );
    assert!(
        results[3]["content"]
            .as_str()
            .unwrap()
            .contains("reply was lost")
    );
    assert!(
        results[4]["content"]
            .as_str()
            .unwrap()
            .contains("cleanup not proven")
    );
    assert_eq!(fixture.tools.lock().unwrap().len(), ids.len());
    assert!(
        fixture
            .history()
            .iter()
            .all(|record| record.kind != "message")
    );
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .state(),
        AgentState::Running
    );
    fixture.command("EFFECT finish_turn", vec![]).await.unwrap();
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    assert!(matches!(
        fixture.command("CONFIG GET", vec![]).await.unwrap(),
        MclValue::Config(_)
    ));
}

#[tokio::test]
async fn parse_and_effect_preconditions_return_errors_without_fabricated_tool_ids() {
    let mut fixture = Fixture::new();
    for (text, arguments, kind) in [
        ("NOT AN INSTRUCTION", vec![], MclErrorKind::ParseFailed),
        (
            "EFFECT tool_call ?",
            vec![
                json!([{"type":"assistant","tool_calls":[{"tool_name":"bash","arguments":"{}"}]}]),
            ],
            MclErrorKind::InvalidMessage,
        ),
        (
            "EFFECT tool_call (@missing)",
            vec![],
            MclErrorKind::AliasMissing,
        ),
        (
            "EFFECT tool_call ?",
            vec![json!("not a message array")],
            MclErrorKind::InvalidMessage,
        ),
    ] {
        assert_eq!(fixture.command(text, arguments).await.error_kind(), kind);
    }
    assert!(fixture.tools.lock().unwrap().is_empty());
    assert!(
        fixture
            .history()
            .iter()
            .all(|record| record.kind != "message")
    );
    let history = fixture.history();
    assert!(
        history
            .iter()
            .filter(|record| record.kind == "mcl")
            .all(|record| record.payload["succeeded"] == false)
    );
    assert!(matches!(
        fixture.command("CONFIG GET", vec![]).await.unwrap(),
        MclValue::Config(_)
    ));
}

#[tokio::test]
async fn audit_persistence_failure_returns_error_and_discloses_executed_side_effects() {
    let mut fixture = Fixture::new();
    let storage = fixture
        .app
        .world_mut()
        .remove_component::<AgentStorage>(fixture.owner)
        .unwrap();
    let MclValue::Error(message) = fixture.command("EFFECT start_turn", vec![]).await.unwrap()
    else {
        panic!("audit failure must return Error")
    };
    assert_eq!(message["type"], "error");
    let detail = message["message"].as_str().unwrap();
    assert!(detail.contains("audit persistence failed after execution"));
    assert!(detail.contains("side effects may already have occurred"));
    assert!(detail.contains("execution outcome: succeeded"));
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap()
            .state(),
        AgentState::Running
    );
    fixture
        .app
        .world_mut()
        .insert_component(fixture.owner, storage);
    assert_eq!(
        fixture.command("EFFECT finish_turn", vec![]).await.unwrap(),
        MclValue::Unit
    );
    assert!(
        fixture
            .history()
            .iter()
            .all(|record| record.kind != "message")
    );
}

#[tokio::test]
async fn malformed_identifiable_tool_arguments_fail_locally_and_other_calls_run() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    let input = json!([{"type":"assistant","tool_calls":[
        {"id":"first","tool_name":"bash","arguments":"{}"},
        {"id":"bad-json","tool_name":"bash","arguments":"{"},
        {"id":"missing-args","tool_name":"bash"},
        {"id":"last","tool_name":"bash","arguments":"{}"}
    ]}]);
    let results = messages(
        fixture
            .command("EFFECT tool_call ?", vec![input])
            .await
            .unwrap(),
    );
    assert_eq!(results.len(), 4);
    for (index, id) in ["first", "bad-json", "missing-args", "last"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(results[index]["tool_call_id"], id);
        assert_eq!(results[index]["tool_name"], "bash");
        assert_eq!(results[index]["failed"], index == 1 || index == 2);
    }
    assert_eq!(fixture.tools.lock().unwrap().len(), 2);
    assert!(
        fixture
            .history()
            .iter()
            .all(|record| record.kind != "message")
    );
    let invalid_batch = json!([{"type":"assistant","tool_calls":[
        {"id":"duplicate","tool_name":"bash","arguments":"{}"},
        {"id":"duplicate","tool_name":"bash","arguments":"{}"}
    ]}]);
    assert_eq!(
        fixture
            .command("EFFECT tool_call ?", vec![invalid_batch])
            .await
            .error_kind(),
        MclErrorKind::InvalidMessage
    );
    assert_eq!(
        fixture.tools.lock().unwrap().len(),
        2,
        "identity rejection must precede dispatch"
    );
}

fn attached_inference(
    handle: InferenceHandle,
    task: tokio::task::JoinHandle<()>,
) -> InferenceHandle {
    handle.attach_task(task).unwrap();
    handle
}

async fn snapshot_command_unit(fixture: &mut Fixture, text: &str, arguments: Vec<Value>) {
    assert!(
        matches!(
            fixture.command(text, arguments).await.unwrap(),
            MclValue::Unit
        ),
        "{text} must confirm a completed operation"
    );
}

async fn snapshot_map(fixture: &mut Fixture, block: &str) -> Value {
    let MclValue::BlockSnapshots(value) = fixture
        .command("EFFECT block_snapshots ?", vec![json!(block)])
        .await
        .unwrap()
    else {
        panic!("snapshot query must return BlockSnapshots")
    };
    value
}

async fn snapshot_write(fixture: &mut Fixture, target: &str, contents: &str) {
    snapshot_command_unit(
        fixture,
        &format!("INJECT ? TO {target}"),
        vec![json!([user(contents)])],
    )
    .await;
}

async fn snapshot_assert_message(fixture: &mut Fixture, target: &str, contents: &str) {
    assert_eq!(
        messages(
            fixture
                .command(&format!("GET {target}"), vec![])
                .await
                .unwrap()
        ),
        [user(contents)]
    );
}

#[tokio::test]
async fn block_restore_preserves_other_blocks_and_branch_ancestry() {
    let mut fixture = Fixture::new();
    snapshot_command_unit(
        &mut fixture,
        "CREATE BLOCK session",
        vec![],
    )
    .await;
    snapshot_command_unit(&mut fixture, "CREATE BLOCK summary", vec![]).await;
    let initial = snapshot_map(&mut fixture, "session").await;
    assert_eq!(initial["snapshots"], json!([]));
    assert!(initial["timeline"]["upstream_id"].is_null());
    let timeline_file = initial["timeline"]["file_name"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(initial["timeline"].get("fields_json").is_none());

    for (index, label) in [(1, "original"), (2, "second")] {
        snapshot_write(
            &mut fixture,
            "session",
            &format!("{label} conversation"),
        )
        .await;
        snapshot_write(&mut fixture, "summary", &format!("{label} summary")).await;
        snapshot_command_unit(
            &mut fixture,
            "EFFECT block_snapshot ?",
            vec![json!("session")],
        )
        .await;
        let map = snapshot_map(&mut fixture, "session").await;
        assert_eq!(map["timeline"]["file_name"], timeline_file);
        assert_eq!(map["timeline"]["upstream_id"], index);
        assert_eq!(map["snapshots"].as_array().unwrap().len(), index as usize);
        assert_eq!(map["snapshots"][index as usize - 1]["snapshot_id"], index);
    }
    snapshot_write(
        &mut fixture,
        "session",
        "departing conversation",
    )
    .await;
    snapshot_write(&mut fixture, "summary", "departing summary").await;
    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_restore ? ?",
        vec![json!("session"), json!(1)],
    )
    .await;
    snapshot_assert_message(
        &mut fixture,
        "session",
        "original conversation",
    )
    .await;
    snapshot_assert_message(&mut fixture, "summary", "departing summary").await;
    let restored = snapshot_map(&mut fixture, "session").await;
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

    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_snapshot ?",
        vec![json!("session")],
    )
    .await;
    let branched = snapshot_map(&mut fixture, "session").await;
    assert_eq!(branched["snapshots"][3]["snapshot_id"], 4);
    assert_eq!(branched["snapshots"][3]["upstream_id"], 1);
    assert_eq!(branched["timeline"]["upstream_id"], 4);
    assert_eq!(
        &branched["snapshots"].as_array().unwrap()[..3],
        snapshots.as_slice()
    );

    // Restoring the departure snapshot proves it saved the live sequence, not the target.
    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_restore ? ?",
        vec![json!("session"), json!(3)],
    )
    .await;
    snapshot_assert_message(
        &mut fixture,
        "session",
        "departing conversation",
    )
    .await;
    snapshot_assert_message(&mut fixture, "summary", "departing summary").await;
    assert_eq!(
        snapshot_map(&mut fixture, "session").await["timeline"]["file_name"],
        timeline_file
    );
}

#[tokio::test]
async fn block_snapshot_identifiers_and_restore_targets_are_block_local() {
    let mut fixture = Fixture::new();
    for block in ["session", "notes"] {
        snapshot_command_unit(
            &mut fixture,
            &format!("CREATE BLOCK {block}"),
            vec![],
        )
        .await;
        snapshot_write(&mut fixture, block, block).await;
        snapshot_command_unit(&mut fixture, "EFFECT block_snapshot ?", vec![json!(block)]).await;
    }
    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_snapshot ?",
        vec![json!("session")],
    )
    .await;
    let session = snapshot_map(&mut fixture, "session").await;
    let notes = snapshot_map(&mut fixture, "notes").await;
    assert_eq!(session["timeline"]["upstream_id"], 2);
    assert_eq!(notes["timeline"]["upstream_id"], 1);
    assert_eq!(notes["snapshots"].as_array().unwrap().len(), 1);
    assert_eq!(notes["snapshots"][0]["snapshot_id"], 1);
    assert_ne!(
        session["snapshots"][0]["file_name"],
        notes["snapshots"][0]["file_name"]
    );

    // ID 2 exists for session, but must not resolve while restoring notes.
    assert!(matches!(
        fixture
            .command("EFFECT block_restore ? ?", vec![json!("notes"), json!(2)])
            .await
            .unwrap(),
        MclValue::Error(_)
    ));
    assert_eq!(snapshot_map(&mut fixture, "notes").await, notes);
    assert_eq!(snapshot_map(&mut fixture, "session").await, session);
    snapshot_assert_message(&mut fixture, "notes", "notes").await;
    snapshot_assert_message(&mut fixture, "session", "session").await;
}

#[tokio::test]
async fn block_snapshot_invalid_arguments_leave_content_and_snapshot_maps_unchanged() {
    let mut fixture = Fixture::new();
    snapshot_command_unit(
        &mut fixture,
        "CREATE BLOCK session",
        vec![],
    )
    .await;
    snapshot_command_unit(&mut fixture, "CREATE BLOCK summary", vec![]).await;
    snapshot_write(&mut fixture, "session", "keep conversation").await;
    snapshot_write(&mut fixture, "summary", "keep summary").await;
    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_snapshot ?",
        vec![json!("session")],
    )
    .await;
    let before = snapshot_map(&mut fixture, "session").await;
    for (text, arguments) in [
        ("EFFECT block_snapshot ?", vec![json!(7)]),
        (
            "EFFECT block_snapshot ?",
            vec![json!("session.conversation")],
        ),
        ("EFFECT block_snapshot ?", vec![json!("../session")]),
        ("EFFECT block_snapshot ?", vec![json!("missing")]),
        ("EFFECT block_snapshots ?", vec![json!(false)]),
        ("EFFECT block_restore ? ?", vec![json!("session"), json!(0)]),
        (
            "EFFECT block_restore ? ?",
            vec![json!("session"), json!(-1)],
        ),
        (
            "EFFECT block_restore ? ?",
            vec![json!("session"), json!(1.5)],
        ),
        (
            "EFFECT block_restore ? ?",
            vec![json!("session"), json!("1")],
        ),
        (
            "EFFECT block_restore ? ?",
            vec![json!("session"), json!(999)],
        ),
        ("EFFECT block_restore ?", vec![json!("session")]),
        (
            "EFFECT block_snapshot ? ?",
            vec![json!("session"), json!(1)],
        ),
    ] {
        assert!(
            matches!(
                fixture.command(text, arguments.clone()).await.unwrap(),
                MclValue::Error(_)
            ),
            "{text} {arguments:?}"
        );
        assert_eq!(
            snapshot_map(&mut fixture, "session").await,
            before,
            "failed operation changed snapshot ancestry: {text} {arguments:?}"
        );
        snapshot_assert_message(&mut fixture, "session", "keep conversation").await;
        snapshot_assert_message(&mut fixture, "summary", "keep summary").await;
    }
}

#[tokio::test]
async fn block_snapshot_temporary_namespaces_isolate_vm_snapshots_and_permanent_fallback() {
    let mut fixture = Fixture::new();
    snapshot_command_unit(&mut fixture, "CREATE BLOCK session", vec![]).await;
    snapshot_write(&mut fixture, "session", "permanent").await;
    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_snapshot ?",
        vec![json!("session")],
    )
    .await;
    let permanent = snapshot_map(&mut fixture, "session").await;

    let _ready_first = fixture.vm("snapshot-vm-first");
    snapshot_command_unit(
        &mut fixture,
        "CREATE TEMP BLOCK entry",
        vec![],
    )
    .await;
    snapshot_write(&mut fixture, "entry", "first VM snapshot").await;
    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_snapshot ?",
        vec![json!("entry")],
    )
    .await;
    let first = snapshot_map(&mut fixture, "entry").await;
    assert_eq!(first["snapshots"][0]["snapshot_id"], 1);
    assert_ne!(
        first["timeline"]["file_name"],
        permanent["timeline"]["file_name"]
    );
    snapshot_write(&mut fixture, "entry", "first VM departure").await;

    let _ready_second = fixture.vm("snapshot-vm-second");
    assert_eq!(snapshot_map(&mut fixture, "session").await, permanent);
    snapshot_assert_message(&mut fixture, "session", "permanent").await;
    assert!(matches!(
        fixture
            .command("EFFECT block_snapshots ?", vec![json!("entry")])
            .await
            .unwrap(),
        MclValue::Error(_)
    ));
    snapshot_command_unit(
        &mut fixture,
        "CREATE TEMP BLOCK entry",
        vec![],
    )
    .await;
    snapshot_write(&mut fixture, "entry", "second VM snapshot").await;
    // The first VM's ID 1 must not resolve in the new TEMP Block.
    assert!(matches!(
        fixture
            .command("EFFECT block_restore ? ?", vec![json!("entry"), json!(1)])
            .await
            .unwrap(),
        MclValue::Error(_)
    ));
    snapshot_assert_message(&mut fixture, "entry", "second VM snapshot").await;
    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_snapshot ?",
        vec![json!("entry")],
    )
    .await;
    let second = snapshot_map(&mut fixture, "entry").await;
    assert_eq!(second["snapshots"][0]["snapshot_id"], 1);
    assert!(first["timeline"]["file_name"].is_null());
    assert!(second["timeline"]["file_name"].is_null());
    assert!(second["snapshots"][0]["file_name"].is_null());

    let _ready_first_again = fixture.vm("snapshot-vm-first");
    assert!(matches!(
        fixture
            .command("EFFECT block_snapshots ?", vec![json!("entry")])
            .await
            .unwrap(),
        MclValue::Error(_)
    ));
    assert_eq!(snapshot_map(&mut fixture, "session").await, permanent);
    let _ready_second_again = fixture.vm("snapshot-vm-second");
    assert!(matches!(
        fixture
            .command("EFFECT block_snapshots ?", vec![json!("entry")])
            .await
            .unwrap(),
        MclValue::Error(_)
    ));
}

#[tokio::test]
async fn recorded_message_sequence_survives_context_snapshot_and_restore() {
    let mut fixture = Fixture::new();
    snapshot_command_unit(&mut fixture, "CREATE BLOCK session", vec![]).await;
    let recorded = messages(
        fixture
            .command("EFFECT history_append ?", vec![json!([user("original")])])
            .await
            .unwrap(),
    );
    let sequence = recorded[0]["sequence"].as_u64().unwrap();
    snapshot_command_unit(
        &mut fixture,
        "INJECT ? TO session",
        vec![json!(recorded)],
    )
    .await;
    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_snapshot ?",
        vec![json!("session")],
    )
    .await;
    let edited = json!({"type":"user","content":"changed","sequence":sequence});
    snapshot_command_unit(
        &mut fixture,
        "INJECT ? TO session",
        vec![json!([edited.clone()])],
    )
    .await;
    assert_eq!(
        messages(
            fixture
                .command("GET session", vec![])
                .await
                .unwrap()
        ),
        vec![edited]
    );
    assert_eq!(
        fixture
            .history()
            .into_iter()
            .find(|record| record.kind == "message")
            .unwrap()
            .payload["content"],
        "original"
    );
    snapshot_command_unit(
        &mut fixture,
        "EFFECT block_restore ? ?",
        vec![json!("session"), json!(1)],
    )
    .await;
    let restored = messages(
        fixture
            .command("GET session", vec![])
            .await
            .unwrap(),
    );
    assert_eq!(restored[0]["sequence"], sequence);
    assert_eq!(restored[0]["content"], "original");
    let again = messages(
        fixture
            .command("EFFECT history_append ?", vec![json!(restored)])
            .await
            .unwrap(),
    );
    assert_ne!(again[0]["sequence"], sequence);
    assert_eq!(
        fixture
            .history()
            .iter()
            .filter(|v| v.kind == "message")
            .count(),
        2
    );
    let mut forged = again[0].clone();
    forged["content"] = json!("forged");
    assert!(matches!(
        fixture
            .command(
                "INJECT ? TO session",
                vec![json!([forged.clone()])]
            )
            .await
            .unwrap(),
        MclValue::Unit
    ));
    let current = messages(
        fixture
            .command("GET session", vec![])
            .await
            .unwrap(),
    );
    assert_eq!(current, vec![forged]);
}

fn test_tasks() -> tool_core::ToolTasks {
    tool_core::ToolTasks::new()
}

#[tokio::test]
async fn tool_call_projects_calls_from_a_message_and_rejects_the_old_assistant_envelope() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    fixture
        .command("CREATE BLOCK projection", vec![])
        .await
        .unwrap();
    let assistant = json!({"type":"assistant","tool_calls":[{"id":"projected","tool_name":"bash","arguments":"{}"}]});
    fixture
        .command(
            "INJECT ? TO projection",
            vec![json!([assistant.clone()])],
        )
        .await
        .unwrap();
    let result = messages(
        fixture
            .command(
                "EFFECT tool_call (projection[-1].tool_calls)",
                vec![],
            )
            .await
            .unwrap(),
    );
    assert_eq!(result.len(), 1);
    assert_eq!(result[0]["tool_call_id"], "projected");
    let (tx, mut rx) = oneshot::channel();
    fixture.app.world().emit_event(MclCommand {
        id: "old-envelope".into(),
        source: mcl_core::MclSource::Entity {
            entity: fixture.client,
            address: fixture
                .app
                .world()
                .get_component::<address::Address>(fixture.client)
                .unwrap()
                .as_str()
                .into(),
            instance: None,
        },
        target: fixture.owner,
        instruction: MclInstruction {
            text: "EFFECT tool_call ?".into(),
            arguments: vec![json!([assistant])],
        },
        cancel: CancellationToken::new(),
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    assert!(matches!(
        drive(&mut fixture.app, &mut rx).await.unwrap(),
        MclValue::Error(_)
    ));
    assert_eq!(
        fixture.tools.lock().unwrap().len(),
        1,
        "old envelope dispatched another call"
    );
}

#[tokio::test]
async fn start_turn_returns_current_id_and_free_calls_do_not_inherit_it() {
    let mut fixture = Fixture::new();
    fixture.add_tool("bash");
    let first = fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    let second = fixture.command("EFFECT start_turn", vec![]).await.unwrap();
    assert_eq!(first, second);
    let MclValue::Turn(turn) = first else {
        panic!("start_turn must return an id");
    };
    fixture
        .command("EFFECT inference ?", vec![json!([user("free")])])
        .await
        .unwrap();
    let calls = json!([{"id":"free-tool","tool_name":"bash","arguments":"{}"}]);
    fixture
        .command("EFFECT tool_call ?", vec![calls])
        .await
        .unwrap();
    assert!(
        fixture
            .inference
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .turn
            .is_none()
    );
    assert!(fixture.tools.lock().unwrap().last().unwrap().turn.is_none());
    let StorageValue::History(records) = execute_storage(
        fixture
            .app
            .world()
            .get_component::<AgentStorage>(fixture.owner)
            .unwrap(),
        StorageOperation::ReadHistory,
    )
    .unwrap() else {
        panic!("audit");
    };
    for record in records.iter().filter(|record| {
        matches!(
            record.content.as_str(),
            "EFFECT inference ?" | "EFFECT tool_call ?"
        )
    }) {
        assert!(record.turn.is_none());
    }
    fixture
        .command(
            "EFFECT inference ? ?",
            vec![json!([user("bound")]), json!(turn)],
        )
        .await
        .unwrap();
    assert_eq!(
        fixture
            .inference
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .turn
            .as_deref(),
        Some(turn.as_str())
    );
}
#[tokio::test]
async fn finishing_a_turn_does_not_wait_for_or_remove_unbound_inference() {
    let mut fixture = Fixture::new();
    fixture.command("EFFECT start_turn", vec![]).await.unwrap();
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
    assert_eq!(
        fixture.command("EFFECT finish_turn", vec![]).await.unwrap(),
        MclValue::Unit
    );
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

#[tokio::test]
async fn tagged_summaries_are_assistants_at_the_inference_boundary() {
    let mut fixture = Fixture::new();
    let original = json!({"type":"assistant","tag":{"token":"summary-token","compact":{}},"reasoning":"summary reasoning","content":"compressed","tool_calls":[],"request_id":"summary-generation"});
    fixture
        .command("EFFECT history_append ?", vec![json!([original.clone()])])
        .await
        .unwrap();
    fixture
        .command("EFFECT inference ?", vec![json!([original])])
        .await
        .unwrap();
    let requests = fixture.inference.lock().unwrap();
    assert!(
        matches!(&requests.last().unwrap().messages[0],InferenceMessage::Assistant{content:Some(text),..}if text=="compressed")
    );
}

#[tokio::test]
async fn queued_config_updates_and_reads_wait_for_actual_prior_commit() {
    let mut fixture = Fixture::new();
    let mut first = fixture.enqueue("CONFIG SET ? ?", vec![json!("ordered_value"), json!(1)]);
    let mut observed_first = fixture.enqueue("CONFIG GET", vec![]);
    let mut second = fixture.enqueue("CONFIG SET ? ?", vec![json!("ordered_value"), json!(2)]);
    let mut observed_second = fixture.enqueue("CONFIG GET", vec![]);
    let last = drive(&mut fixture.app, &mut observed_second).await.unwrap();
    assert!(
        matches!(last,MclValue::Config(config)if config["ordered_value"].as_integer()==Some(2))
    );
    assert!(
        matches!(observed_first.try_recv().unwrap().unwrap(),MclValue::Config(config)if config["ordered_value"].as_integer()==Some(1))
    );
    first.try_recv().unwrap().unwrap();
    second.try_recv().unwrap().unwrap();
    assert!(
        !fixture
            .app
            .world()
            .get_component::<Agent>(fixture.owner)
            .unwrap().operations().is_serial()
    );
}

#[tokio::test]
async fn active_nonlocking_request_id_remains_reserved_until_direct_reply() {
    let mut fixture = Fixture::new();
    fixture.auto_inference.store(false, Ordering::Release);
    let mut first = fixture.enqueue_as(
        "active-id".into(),
        fixture.client,
        None,
        fixture.owner,
        "EFFECT inference ?",
        vec![json!([user("question")])],
    );
    let recorded = fixture.inference.clone();
    tick_until(&mut fixture.app, || !recorded.lock().unwrap().is_empty()).await;
    let mut duplicate = fixture.enqueue_as(
        "active-id".into(),
        fixture.client,
        None,
        fixture.owner,
        "CONFIG GET",
        vec![],
    );
    assert_eq!(
        drive(&mut fixture.app, &mut duplicate).await.error_kind(),
        MclErrorKind::ParseFailed
    );
    fixture.inference.lock().unwrap()[0]
        .reply
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .send(Ok(response()))
        .unwrap();
    drive(&mut fixture.app, &mut first).await.unwrap();
    let mut reused = fixture.enqueue_as(
        "active-id".into(),
        fixture.client,
        None,
        fixture.owner,
        "CONFIG GET",
        vec![],
    );
    assert!(matches!(
        drive(&mut fixture.app, &mut reused).await.unwrap(),
        MclValue::Config(_)
    ));
}

#[tokio::test]
async fn sandbox_use_initializes_missing_components_and_still_requires_real_aliases() {
    let mut fixture = Fixture::new();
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
    assert!(matches!(
        fixture
            .command("EFFECT sandbox_use ?", vec![json!([])])
            .await
            .unwrap(),
        MclValue::Unit
    ));
    assert!(
        fixture
            .app
            .world()
            .get_component::<Sandboxes>(fixture.owner)
            .unwrap()
            .iter()
            .next()
            .is_none()
    );
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<SelectedSandbox>(fixture.owner)
            .unwrap()
            .alias,
        None
    );
    assert_eq!(
        fixture
            .command("EFFECT sandbox_use ?", vec![json!(["missing"])])
            .await
            .error_kind(),
        MclErrorKind::AliasMissing
    );
    let path = fixture.root.path().join("existing-sandbox.sh");
    std::fs::write(&path, "#!/bin/sh\nexec \"$@\"\n").unwrap();
    fixture
        .app
        .world_mut()
        .get_component_mut::<Sandboxes>(fixture.owner)
        .unwrap()
        .insert("actual".into(), path);
    fixture
        .command("EFFECT sandbox_use ?", vec![json!(["actual"])])
        .await
        .unwrap();
    fixture
        .command("EFFECT sandbox_use ?", vec![json!([])])
        .await
        .unwrap();
    assert_eq!(
        *selections.lock().unwrap(),
        vec![Some("actual".into()), None]
    );
}

#[tokio::test]
async fn inference_unwraps_tagged_injections_and_excludes_pure_tags_and_errors() {
    let mut fixture = Fixture::new();
    let input = json!([
        {"type":"tag","tag":{"token":"group","inference":{}}},
        {"type":"system","content":"system","tag":{"private":"system-tag"}},
        {"type":"inject","tag":{"container":"metadata"},"messages":[
            {"type":"user","content":"question","tag":{"private":"user-tag"}},
            {"type":"assistant","content":"answer","tool_calls":[],"tag":{"private":"assistant-tag"}}
        ]},
        {"type":"error","message":"old failure","tag":{"token":"old"}}
    ]);
    let correlation = json!({"token":"group","custom":{"step":1}});
    fixture
        .command("EFFECT history_append ?", vec![input.clone()])
        .await
        .unwrap();
    let result = fixture
        .command(
            "EFFECT inference ? ? ?",
            vec![input, Value::Null, correlation.clone()],
        )
        .await
        .unwrap();
    assert!(
        matches!(result,MclValue::Inference{message,..}if message["type"]=="assistant" && message["tag"]==correlation)
    );
    {
        let requests = fixture.inference.lock().unwrap();
        let request = requests.last().unwrap();
        assert_eq!(request.tag, Some(correlation));
        assert_eq!(request.messages.len(), 3);
        let converted = serde_json::to_value(&request.messages).unwrap();
        assert_eq!(converted[0]["type"], "system");
        assert_eq!(converted[1]["type"], "user");
        assert_eq!(converted[2]["type"], "assistant");
        assert!(!converted.to_string().contains("tag"));
    }
    let count = fixture
        .history()
        .iter()
        .filter(|record| record.kind != "mcl")
        .count();
    for nested in [
        json!({"type":"inject","messages":[]}),
        json!({"type":"tag","tag":{}}),
        json!({"type":"error","message":"invalid nested"}),
        json!({"type":"compact","content":"removed"}),
    ] {
        let invalid = json!([{"type":"inject","messages":[nested]}]);
        assert_eq!(
            fixture
                .command("EFFECT history_append ?", vec![invalid.clone()])
                .await
                .error_kind(),
            MclErrorKind::InvalidMessage
        );
        assert_eq!(
            fixture
                .command("EFFECT inference ?", vec![invalid])
                .await
                .error_kind(),
            MclErrorKind::InvalidMessage
        );
    }
    assert_eq!(
        fixture
            .history()
            .iter()
            .filter(|record| record.kind != "mcl")
            .count(),
        count
    );
}

#[tokio::test]
async fn inference_extensions_survive_history_and_projection_without_becoming_tags() {
    let mut fixture = Fixture::new();
    fixture.auto_inference.store(false, Ordering::Release);
    let opaque = json!({"type":"compact","tag":"provider-private","nested":{"data":[1,null]},"signature":"opaque-signature"});
    let input = json!([
        {"type":"tag","tag":{"token":"extension-group"},"extension":{"marker":true}},
        {"type":"system","content":"system","tag":{"display":1},"extension":opaque},
        {"type":"inject","extension":{"container":true},"messages":[
            {"type":"user","content":"question","tag":{"display":2},"extension":opaque},
            {"type":"assistant","content":"answer","tool_calls":[{"id":"extension-call","tool_name":"visible","arguments":"{}"}],"tag":{"display":3},"extension":opaque},
            {"type":"tool_call","tool_call_id":"extension-call","tool_name":"visible","content":"result","failed":false,"tag":{"display":4},"extension":opaque}
        ]},
        {"type":"error","message":"old error","extension":{"error":true}}
    ]);
    let stored = messages(
        fixture
            .command("EFFECT history_append ?", vec![input.clone()])
            .await
            .unwrap(),
    );
    assert_eq!(stored[1]["extension"], opaque);
    assert_eq!(stored[2]["messages"][2]["extension"], opaque);
    let tag = json!({"token":"extension-group"});
    let mut pending = fixture.enqueue(
        "EFFECT inference ? ? ?",
        vec![input.clone(), Value::Null, tag.clone()],
    );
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
    let output_extension =
        json!({"vendor":"synthetic","items":[{"type":"reasoning","signature":"reply-opaque"}]});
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
    let MclValue::Inference { message, .. } = result else {
        panic!("inference result")
    };
    assert_eq!(message["extension"], output_extension);
    assert_eq!(message["tag"], tag);
    assert!(message.get("session_extension").is_none());
    let stored_reply = messages(
        fixture
            .command("EFFECT history_append ?", vec![json!([message])])
            .await
            .unwrap(),
    );
    assert_eq!(stored_reply[0]["extension"], output_extension);
    let before = fixture.inference.lock().unwrap().len();
    for bad in [Value::Null, json!("opaque"), json!([]), json!(1)] {
        let invalid = json!([{"type":"user","content":"invalid","extension":bad}]);
        assert!(matches!(
            fixture
                .command("EFFECT inference ?", vec![invalid.clone()])
                .await,
            Err(_) | Ok(MclValue::Error(_))
        ));
        assert!(matches!(
            fixture
                .command("EFFECT history_append ?", vec![invalid])
                .await,
            Err(_) | Ok(MclValue::Error(_))
        ));
    }
    assert_eq!(fixture.inference.lock().unwrap().len(), before);
}
