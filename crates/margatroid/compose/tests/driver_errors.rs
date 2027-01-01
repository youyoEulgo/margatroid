#[path = "common/plan.rs"]
mod plan;
use address::WorldAddressExt;
use execution_core::{
    ExecutionGateway, HostAction, HostOutput, Invocation, MessageAction, MessageFailure, Reference,
};
use lua_runtime_core::*;
use sekaio::World;
use sekaio_runtime_core::WorldEventExt;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

const ASSISTANT: &str =
    include_str!("../../../../resources/agent-drivers/margatroid/assistant/dev/main.lua");

#[derive(Default)]
struct Commands {
    states: Vec<Value>,
    notifications: Vec<Value>,
    blocks: BTreeMap<String, Vec<Value>>,
    snapshots: Vec<BTreeMap<String, Vec<Value>>>,
    calls: Vec<String>,
    fail: Option<String>,
    working: bool,
    finished: usize,
    receipts: Vec<(usize, Value)>,
    malformed_config: bool,
    initialization: Option<Value>,
    tool_failure: Option<String>,
    inference_responses: VecDeque<Value>,
    compact_prefixes: Vec<Vec<Value>>,
    inference_tags: Vec<Option<Value>>,
    inference_turns: Vec<Value>,
    inference_labels: Vec<Option<String>>,
    inference_times: Vec<Instant>,
}

fn inference_phases(state: &Commands) -> Vec<Option<String>> {
    state.inference_labels.clone()
}

// The typed Message codec emits these default empty arrays even for text-only rows.
fn rows(value: Value) -> Vec<Value> {
    let Value::Array(mut rows) = value else {
        panic!("expected Message")
    };
    for row in &mut rows {
        for key in ["data", "tool_calls"] {
            if row[key] == json!([]) {
                row.as_object_mut().unwrap().remove(key);
            }
        }
    }
    rows
}

impl Commands {
    fn block(&self, name: &str) -> &[Value] {
        self.blocks.get(name).map(Vec::as_slice).unwrap_or_default()
    }
    fn model(&self) -> Vec<Value> {
        [
            self.block("compact"),
            self.block("compact_saved"),
            self.block("recent"),
        ]
        .concat()
    }
    fn display(&self) -> Vec<Value> {
        [
            self.block("history"),
            self.block("compact"),
            self.block("recent"),
        ]
        .concat()
    }

    fn visit(&mut self, name: &str) -> Result<(), MessageFailure> {
        self.calls.push(name.into());
        if self.fail.as_deref() == Some(name) {
            self.fail = None;
            return Err(MessageFailure::new(
                "CommitUnknown",
                format!("injected {name}"),
            ));
        }
        Ok(())
    }

    fn evaluate(&mut self, expr: execution_core::Expression) -> Result<HostOutput, MessageFailure> {
        let mut bindings = BTreeMap::new();
        for reference in expr.references() {
            let (name, rows) = match &reference {
                Reference::Block(name) => {
                    assert!(matches!(
                        name.as_str(),
                        "history" | "compact" | "compact_saved" | "recent"
                    ));
                    ("eval block", json!(self.block(name)))
                }
                Reference::Resource(name) if name == "message:margatroid/assistant-soul:dev" => {
                    ("eval soul", json!([{"type":"system","content":"soul"}]))
                }
                Reference::Resource(name) if name == "message:margatroid/compact:dev" => {
                    ("eval compact", json!([{"type":"user","content":"compact"}]))
                }
                _ => panic!("unexpected reference {reference:?}"),
            };
            self.visit(name)?;
            bindings.insert(reference, serde_json::from_value(rows).unwrap());
        }
        Ok(HostOutput::Message(expr.eval(&bindings).unwrap()))
    }

    fn host(&mut self, action: HostAction) -> Result<HostOutput, MessageFailure> {
        use HostAction::*;
        let ok = HostOutput::Value(json!(true));
        match action {
            Invoke { step, input } => {
                let messages = match input {
                    execution_core::MessageInput::Messages(msg) => msg,
                    execution_core::MessageInput::Expression(expr) => {
                        let HostOutput::Message(msg) = self.evaluate(expr)? else {
                            unreachable!()
                        };
                        msg
                    }
                };
                let value = self.effect(&step, rows(json!(messages)))?;
                return Ok(HostOutput::Message(serde_json::from_value(value).unwrap()));
            }
            Materialize(messages) => return Ok(HostOutput::Value(json!(messages))),
            ConfigGet => {
                self.visit("config.get")?;
                if std::mem::take(&mut self.malformed_config) {
                    return Ok(ok);
                }
                let mut config: Value = toml::from_str(include_str!(
                    "../../../../resources/agent-drivers/margatroid/assistant/dev/setting.toml"
                ))
                .unwrap();
                config["compaction"]["keep_messages"] = json!(2);
                if let Some(initialization) = &self.initialization {
                    config["initialization"] = initialization.clone();
                }
                return Ok(HostOutput::Value(config));
            }
            ConfigSet { path, .. } => self.visit(&format!("config.set {path}"))?,
            SetModel(_) => self.visit("inference.set_model")?,
            Create { blocks } => {
                self.visit(&format!("block.create {}", blocks.join(" ")))?;
                for block in blocks {
                    self.blocks.entry(block).or_default();
                }
            }
            ImportTool { alias, address } => {
                assert!(address.starts_with("tool:"));
                self.visit(&format!("tools.import {alias}"))?;
            }
            ImportWrapper { alias, address } => {
                assert!(address.starts_with("wrapper:"));
                self.visit(&format!("tools.import_wrapper {alias}"))?;
            }
            SetWrapper(alias) => {
                assert_eq!(alias.as_deref(), Some("workspace_write"));
                self.visit("tools.set_wrapper")?;
            }
            Snapshot { name } => {
                assert!(name.is_none());
                self.visit("block.snapshot")?;
                self.snapshots.push(self.blocks.clone());
            }
            BlockTransaction(operations) => {
                use execution_core::{BlockInput, BlockOperation as Op};
                if operations.len() > 1 {
                    self.visit("block.transaction")?;
                }
                let mut next = self.blocks.clone();
                for op in operations {
                    match op {
                        Op::Create { blocks } => {
                            self.visit(&format!("block.create {}", blocks.join(" ")))?;
                            for block in blocks {
                                next.entry(block).or_default();
                            }
                        }
                        Op::Append {
                            block,
                            messages: BlockInput::Messages(messages),
                        } => {
                            self.visit("block.append")?;
                            next.entry(block).or_default().extend(rows(json!(messages)));
                        }
                        Op::Set {
                            block,
                            messages: BlockInput::Messages(messages),
                        } => {
                            self.visit("block.set")?;
                            next.insert(block, rows(json!(messages)));
                        }
                        Op::Append {
                            block,
                            messages: BlockInput::Expression(expr),
                        } => {
                            self.visit("block.append")?;
                            let messages = expr
                                .eval_with::<Value>(|reference| {
                                    let Reference::Block(name) = reference else {
                                        panic!()
                                    };
                                    Ok(serde_json::from_value(json!(
                                        next.get(name).cloned().unwrap_or_default()
                                    ))
                                    .unwrap())
                                })
                                .unwrap();
                            next.entry(block)
                                .or_default()
                                .extend_from_slice(messages.items());
                        }
                        Op::Clear { block } => {
                            self.visit("block.clear")?;
                            next.entry(block).or_default().clear();
                        }
                        other => panic!("unexpected compaction operation {other:?}"),
                    }
                }
                self.blocks = next;
            }
            Set { block, messages } => {
                self.visit("block.set")?;
                self.blocks.insert(block, rows(json!(messages)));
            }
            Append { block, messages } => {
                self.visit("block.append")?;
                self.blocks
                    .entry(block)
                    .or_default()
                    .extend(rows(json!(messages)));
            }
            SetSyncPayload(payload) => {
                self.visit("agent.set_sync_payload")?;
                let payload = payload.unwrap();
                assert!(payload["phase"].is_string() && payload.get("tag").is_none());
                self.states.push(payload);
            }
            Notify(event) => {
                self.visit("agent.notify")?;
                assert_eq!(event["type"], "error");
                assert!(event.get("tag").is_none());
                self.notifications.push(event);
            }
            StartTurn => {
                self.visit("turn.start")?;
                assert!(!self.working);
                self.working = true;
                return Ok(HostOutput::Value(json!("driver-error-turn")));
            }
            FinishTurn(turn) => {
                self.visit("turn.finish")?;
                assert!(self.working);
                assert_eq!(turn, "driver-error-turn");
                self.working = false;
                self.finished += 1;
            }
            Ready => self.visit("agent.ready")?,
            other => panic!("unexpected host action {other:?}"),
        }
        Ok(ok)
    }

    fn effect(&mut self, step: &Invocation, input: Vec<Value>) -> Result<Value, MessageFailure> {
        match step {
            Invocation::ToolCall { turn } => {
                assert_eq!(turn.is_some(), self.working);
                assert_eq!(input.len(), 1);
                let mut results = Vec::new();
                for call in input[0]["tool_calls"].as_array().unwrap() {
                    let name = call["tool_name"].as_str().unwrap();
                    self.visit(&format!("toolcall {name}"))?;
                    if let Some(config) = &self.initialization {
                        let item = config["custom"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|item| item["tool"] == name)
                            .unwrap();
                        assert_eq!(call["arguments"], item["arguments"]);
                    }
                    let failure = self.tool_failure.take();
                    results.push(json!({"type":"tool_call","tool_call_id":call["id"],"tool_name":name,"failed":failure.is_some(),"content":failure.as_deref().unwrap_or("tool reply")}));
                }
                Ok(Value::Array(results))
            }
            Invocation::Inference { turn, tag } => {
                self.visit("inference")?;
                let label = self.states.last().unwrap()["phase"].as_str().unwrap();
                assert_eq!(input[0]["content"], "soul");
                if label == "compact" {
                    assert!(turn.is_none());
                    assert_eq!(input.last().unwrap()["content"], "compact");
                    self.compact_prefixes
                        .push(input[1..input.len() - 1].to_vec());
                } else {
                    assert_eq!(label, "inference");
                    assert_eq!(&input[1..], self.model());
                    assert_eq!(turn.as_deref(), Some("driver-error-turn"));
                }
                self.inference_turns.push(json!(turn));
                self.inference_labels.push(Some(label.into()));
                self.inference_times.push(Instant::now());
                self.inference_tags.push(tag.clone().map(Value::Object));
                let mut message = self
                    .inference_responses
                    .pop_front()
                    .unwrap_or_else(|| completed_summary("done"));
                if message["type"] == "error" {
                    return Err(MessageFailure {
                        request_id: message["request_id"].as_str().map(str::to_owned),
                        kind: message["code"].as_str().unwrap().into(),
                        message: message["message"].as_str().unwrap().into(),
                        retryable: message["details"]["retryable"] == true,
                        details: message.get("details").filter(|v| !v.is_null()).cloned(),
                    });
                }
                if let Some(tag) = tag {
                    message["tag"] = json!(tag);
                }
                Ok(json!([message]))
            }
        }
    }
}

// Run the shipped driver in the real Workspace Lua VM with controlled gateway replies.
struct Fixture {
    app: plan::Host,
    _root: tempfile::TempDir,
    owner: sekaio::Entity,
    workspace: sekaio::Entity,
    commands: Arc<Mutex<Commands>>,
    inbox: tokio::sync::mpsc::UnboundedSender<Value>,
    exits: Arc<Mutex<Vec<DriverLuaVmExited>>>,
    output: Arc<Mutex<Vec<Value>>>,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut app = plan::Plan::new();
        app.world_mut()
            .insert_resource(lua_runtime_plugin::VmThreads::default());
        app.world_mut().insert_resource(
            lua_runtime_plugin::InstalledRuntime::new(Default::default()).unwrap(),
        );
        app.update
            .add_system(lua_runtime_plugin::stop_driver_lua_vm_system)
            .add_system(lua_runtime_plugin::start_driver_lua_vm_system)
            .add_system(lua_runtime_plugin::driver_lua_vm_exit_system)
            .add_system(lua_runtime_plugin::lookup_driver_turn_system);
        let owner = app.world_mut().spawn();
        let address = app
            .world_mut()
            .register_address(owner, "/unit/driver-errors")
            .unwrap();
        app.world_mut().insert_component(owner, address);
        let storage = storage_core::open_storage(
            &root.path().join("agent.sqlite"),
            &root.path().join("settings.toml"),
            "[compaction]\nthreshold = 0.8\n",
        )
        .unwrap();
        app.world_mut().insert_component(owner, storage);
        let workspace = app.world_mut().spawn();
        let address = app
            .world_mut()
            .register_address(workspace, "/unit")
            .unwrap();
        app.world_mut().insert_component(workspace, address);
        app.world_mut().insert_component(
            workspace,
            workspace_core::Workspace::new(root.path().to_owned(), {
                for kind in ["normal", "temporary", "archived"] {
                    std::fs::create_dir_all(root.path().join("agents").join(kind)).unwrap();
                }
                workspace_core::WorkspaceDatabase::create(
                    root.path().join("workspace.sqlite"),
                    workspace_core::WorkspaceMetadata {
                        address: "/unit".into(),
                        alias: "driver-errors".into(),
                        project_root: root.path().to_owned(),
                    },
                )
                .unwrap()
            }),
        );
        let output = Arc::new(Mutex::new(Vec::new()));
        let forwarded = output.clone();
        let (inbox, receiver) = tokio::sync::mpsc::unbounded_channel();
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));
        let commands = Arc::new(Mutex::new(Commands::default()));
        let delivery = commands.clone();
        let services = LuaServices::new(move |identity, method, args| {
            let delivery = delivery.clone();
            let receiver = receiver.clone();
            let forwarded = forwarded.clone();
            Box::pin(async move {
                match method.as_str() {
                    "execution_finished" | "tools_register" | "task_return_result" => Ok(json!({})),
                    "agent_create" => Ok(json!({"address":"/unit/driver-errors"})),
                    "task_append_output" => {
                        forwarded.lock().unwrap().push(args);
                        Ok(Value::Null)
                    }
                    "agent_info" => Ok(json!({
                        "address":"/unit/driver-errors",
                        "inference":{"model":"fixture"},
                        "model":{"context_window_tokens":4096}
                    })),
                    "task_send" => {
                        let mut state = delivery.lock().unwrap();
                        let finished = state.finished;
                        let gone = args["target"]["task_id"] == "gone";
                        state.receipts.push((finished, args));
                        if gone {
                            return Err(LuaRuntimeError::new(
                                LuaRuntimeErrorKind::Closed,
                                "task gone",
                            ));
                        }
                        Ok(Value::Null)
                    }
                    "task_receive" => {
                        let mut rx = receiver.lock().await;
                        tokio::select! {
                            _ = identity.cancel.cancelled() => Err(LuaRuntimeError::new(
                                LuaRuntimeErrorKind::Cancelled, "cancelled")),
                            item = rx.recv() => item.ok_or_else(|| LuaRuntimeError::new(
                                LuaRuntimeErrorKind::Closed, "driver stopped")),
                        }
                    }
                    _ => Err(LuaRuntimeError::new(
                        LuaRuntimeErrorKind::InvalidRequest,
                        format!("unknown service {method}"),
                    )),
                }
            })
        });
        app.world_mut().insert_resource(services);
        let state = commands.clone();
        let gateway = ExecutionGateway::new(move |call| {
            let mut state = state.lock().unwrap();
            let result = match call.action {
                MessageAction::Evaluate(expr) => state.evaluate(expr).map(|output| {
                    let HostOutput::Message(msg) = output else {
                        unreachable!()
                    };
                    msg
                }),
                MessageAction::Execute(step, input) => state
                    .effect(&step, rows(json!(input)))
                    .map(|output| serde_json::from_value(output).unwrap()),
            };
            let _ = call.reply.send(result);
        });
        struct Ready(DriverLuaVmInstance);
        impl sekaio::Event for Ready {}
        app.update.add_system(
            sekaio::system(move |world: &mut World| {
                let instances: Vec<_> = world
                    .event_reader::<Ready>()
                    .into_iter()
                    .map(|e| e.0.clone())
                    .collect();
                for instance in instances {
                    world.driver_ready(&instance).unwrap();
                }
            })
            .on::<Ready>(),
        );
        let events = app.world().event_sender();
        let state = commands.clone();
        app.world_mut()
            .insert_resource(gateway.with_host(move |call| {
                let ready = matches!(call.action, HostAction::Ready);
                let result = state.lock().unwrap().host(call.action);
                if ready && result.is_ok() {
                    events.send_event(Ready(DriverLuaVmInstance {
                        owner,
                        start_id: call.source.instance().unwrap().to_owned(),
                    }));
                }
                let _ = call.reply.send(result);
            }));
        let exits = Arc::new(Mutex::new(Vec::new()));
        let records = exits.clone();
        app.update.add_system(
            sekaio::system(move |world: &mut World| {
                records.lock().unwrap().extend(
                    world
                        .event_reader::<DriverLuaVmExited>()
                        .into_iter()
                        .cloned(),
                );
            })
            .on::<DriverLuaVmExited>(),
        );
        Self {
            app: app.finish(),
            _root: root,
            owner,
            workspace,
            commands,
            inbox,
            exits,
            output,
        }
    }
    async fn start(&mut self, source: &str) -> Result<DriverLuaVmInstance, LuaRuntimeError> {
        self.start_arguments(
            source,
            json!({"node_name":"driver-errors","alias":"Driver fixture","path":"."}),
        )
        .await
    }
    async fn start_arguments(
        &mut self,
        source: &str,
        arguments: Value,
    ) -> Result<DriverLuaVmInstance, LuaRuntimeError> {
        let (sender, mut reply) = oneshot::channel();
        let source = if source.contains("function configure(") {
            source.to_owned()
        } else {
            format!(
                "function configure()return {{api_version=1,timeout_ms=0}}end\nfunction execute()\n{source}\nend"
            )
        };
        self.app.world().send_event(StartDriverLuaVm {
            owner:self.owner, workspace:self.workspace,
            program:LuaProgram {source, origin:PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../resources/agent-drivers/margatroid/assistant/dev/shipped-driver.lua"), },
            environment:LuaEnvironment {globals:BTreeMap::from([
                ("execution_context".into(), LuaBinding::Value(LuaValue::from_json(json!({"workspace":{"address":"/unit"},"agent_info":{"address":"/unit/parent"}})).unwrap())),
                ("argument".into(), LuaBinding::Value(LuaValue::from_json(arguments).unwrap())),
            ]), modules:BTreeMap::new()},
            reply:Arc::new(Mutex::new(Some(sender))),
        });
        self.drive(|| reply.try_recv().ok()).await
    }
    async fn drive<T>(&mut self, mut result: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            self.app.tick();
            if let Some(result) = result() {
                return result;
            }
            assert!(
                Instant::now() < deadline,
                "driver failed to settle: {:?}",
                self.commands.lock().unwrap().calls
            );
            tokio::task::yield_now().await;
        }
    }
    async fn settle(&mut self) {
        // Allow the async continuation to reach wait, without assuming a fixed
        // number of commands or scheduling order after the last reply.
        for _ in 0..200 {
            self.app.tick();
            tokio::task::yield_now().await;
        }
    }
    fn send(&self, value: Value) {
        self.inbox
            .send(json!({"value":value,"source":null}))
            .unwrap();
    }
    fn delegate(&self, task_id: &str, value: Value) {
        self.inbox
            .send(json!({"value":value, "source":{
                "agent":"/unit/requester", "task_id":task_id, "execution_id":"origin-execution"
            }}))
            .unwrap();
    }
    fn send_user(&self) {
        self.send(current_user());
    }
    async fn close(mut self, instance: Option<DriverLuaVmInstance>) {
        if let Some(instance) = instance.filter(|instance| {
            self.app
                .world()
                .get_component::<DriverLuaVm>(self.owner)
                .is_some_and(|vm| vm.instance == *instance && vm.ended.is_some())
        }) {
            let (sender, mut reply) = oneshot::channel();
            self.app.world().send_event(StopDriverLuaVm {
                instance,
                reply: Arc::new(Mutex::new(Some(sender))),
            });
            self.drive(|| reply.try_recv().ok()).await.unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while self
            .app
            .world()
            .contains_component::<DriverLuaVm>(self.owner)
        {
            self.app.tick();
            tokio::task::yield_now().await;
            assert!(Instant::now() < deadline);
        }
    }
}

#[tokio::test]
async fn shipped_drivers_stop_at_each_execution_failure_and_host_logs_once() {
    for source in [ASSISTANT] {
        for stage in [
            "block.append",
            "turn.start",
            "agent.set_sync_payload",
            "agent.notify",
            "config.get",
            "eval soul",
            "eval block",
            "inference",
            "toolcall read_file",
            "turn.finish",
        ] {
            let mut fixture = Fixture::new();
            let instance = fixture.start(source).await.unwrap();
            fixture.settle().await;
            {
                let mut state = fixture.commands.lock().unwrap();
                state.fail = Some(stage.into());
                if stage == "toolcall read_file" {
                    state.inference_responses.push_back(tool_request());
                } else if stage == "agent.notify" {
                    state.inference_responses.push_back(retry_error(
                        "Timeout",
                        Value::Null,
                        "notify",
                    ));
                }
            }
            if stage == "turn.finish" {
                fixture.delegate("origin", current_user());
            } else {
                fixture.send_user();
            }
            let exits = fixture.exits.clone();
            fixture
                .drive(|| (!exits.lock().unwrap().is_empty()).then_some(()))
                .await;
            assert!(fixture.exits.lock().unwrap()[0].result.is_err());
            assert!(fixture.commands.lock().unwrap().fail.is_none());
            assert!(fixture.commands.lock().unwrap().receipts.is_empty());
            assert!(
                !fixture
                    .commands
                    .lock()
                    .unwrap()
                    .notifications
                    .iter()
                    .any(|item| item["type"] == "error")
            );
            let count = fixture.commands.lock().unwrap().calls.len();
            fixture.settle().await;
            assert_eq!(
                fixture.commands.lock().unwrap().calls.len(),
                count,
                "script continued after {stage}"
            );
            let logs = storage_core::read_agent_logs(
                fixture
                    .app
                    .world()
                    .get_component::<storage_core::AgentStorage>(fixture.owner)
                    .unwrap(),
                None,
                100,
            )
            .unwrap();
            // The original inference warning precedes an unconfirmed notification.
            assert_eq!(logs.len(), 1 + usize::from(stage == "agent.notify"));
            assert!(logs.iter().any(|log| {
                log.record
                    .raw_error
                    .as_deref()
                    .is_some_and(|raw| raw.contains(&format!("injected {stage}")))
            }));
            fixture.close(Some(instance)).await;
        }
    }
}

#[tokio::test]
async fn lua_programming_errors_are_logged_by_host_and_exit_without_script_recovery() {
    for source in [ASSISTANT] {
        let mut fixture = Fixture::new();
        let instance = fixture.start(source).await.unwrap();
        fixture.settle().await;
        {
            let mut state = fixture.commands.lock().unwrap();
            state.malformed_config = true;
            state.inference_responses.push_back(json!({"type":"assistant","content":"done","stop_reason":"completed","usage":{"input_tokens":1,"output_tokens":1}}));
        }
        fixture.send_user();
        let exits = fixture.exits.clone();
        fixture
            .drive(|| (!exits.lock().unwrap().is_empty()).then_some(()))
            .await;
        assert!(fixture.exits.lock().unwrap()[0].result.is_err());
        assert!(
            !fixture
                .commands
                .lock()
                .unwrap()
                .notifications
                .iter()
                .any(|message| message["type"] == "error"),
            "Lua programming error was converted into conversation data"
        );
        let logs = storage_core::read_agent_logs(
            fixture
                .app
                .world()
                .get_component::<storage_core::AgentStorage>(fixture.owner)
                .unwrap(),
            None,
            100,
        )
        .unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].record.source, storage_core::AgentLogSource::Driver);
        assert!(
            logs[0]
                .record
                .raw_error
                .as_deref()
                .unwrap()
                .contains("config")
        );
        assert!(
            logs[0]
                .record
                .traceback
                .as_deref()
                .is_some_and(|trace| trace.contains("shipped-driver.lua"))
        );
        let before = fixture.commands.lock().unwrap().calls.len();
        fixture.settle().await;
        assert_eq!(fixture.commands.lock().unwrap().calls.len(), before);
        fixture.close(Some(instance)).await;
    }
}

#[tokio::test]
async fn initialization_execution_error_exits_through_host_without_ready() {
    for source in [ASSISTANT] {
        let mut fixture = Fixture::new();
        fixture.commands.lock().unwrap().fail = Some("config.get".into());
        let failure = fixture.start(source).await.unwrap_err();
        assert!(failure.to_string().contains("injected config.get"));
        assert!(
            !fixture
                .commands
                .lock()
                .unwrap()
                .calls
                .iter()
                .any(|call| call == "agent.ready")
        );
        let logs = storage_core::read_agent_logs(
            fixture
                .app
                .world()
                .get_component::<storage_core::AgentStorage>(fixture.owner)
                .unwrap(),
            None,
            100,
        )
        .unwrap();
        assert_eq!(logs.len(), 1);
        assert!(
            logs[0]
                .record
                .raw_error
                .as_deref()
                .unwrap()
                .contains("injected config.get")
        );
        fixture.close(None).await;
    }
}

#[tokio::test]
async fn compaction_snapshots_before_replacement_and_preserves_context_on_snapshot_failure() {
    for source in [ASSISTANT] {
        for (tokens, fail_snapshot) in [(4000, false), (4000, true), (0, false)] {
            let mut fixture = Fixture::new();
            let original = vec![
                json!({"type":"user","content":"old question"}),
                json!({"type":"assistant","content":"old answer"}),
                json!({"type":"user","content":"recent question"}),
                json!({"type":"assistant","content":"recent answer"}),
            ];
            {
                let mut state = fixture.commands.lock().unwrap();
                state.blocks.insert("recent".into(), original.clone());
                if fail_snapshot {
                    state.fail = Some("block.snapshot".into());
                }
            }
            let prefix = source.split("\n    initialize()\n").next().unwrap();
            let program = format!(
                r#"{prefix}
local before = evaluate(conversation):len()
local function assistant(usage)
    return margatroid.message:assistant({{content="answer", usage=usage}})
end
assert(maybe_compact(assistant()) == false)
local needed = maybe_compact(assistant({{input_tokens = {tokens}, output_tokens = 0}}))
assert(type(needed) == "boolean")
assert(needed == ({tokens} >= 4096 * 0.8))
assert(evaluate(conversation):len() == before)
if needed then
    local result, err, retained = compact()
    assert(result:kind() == "assistant" and result:content() == "done")
    assert(evaluate(conversation):len() == before)
    assert(process_compaction(result, err, retained))
end
agent:run(exc.driver:ready())
margatroid.task:receive()
end
"#
            );
            let started = fixture.start(&program).await;
            if fail_snapshot {
                assert!(
                    started
                        .unwrap_err()
                        .to_string()
                        .contains("injected block.snapshot")
                );
                {
                    let state = fixture.commands.lock().unwrap();
                    assert_eq!(state.model(), original);
                    assert!(state.snapshots.is_empty());
                    assert!(!state.calls.iter().any(|call| call == "block.set"));
                }
                fixture.close(None).await;
                continue;
            }
            let instance = started.unwrap();
            {
                let state = fixture.commands.lock().unwrap();
                if tokens == 0 {
                    assert_eq!(state.model(), original);
                    assert!(state.snapshots.is_empty());
                    assert!(!state.calls.iter().any(|c| c == "block.set"));
                } else {
                    assert_eq!(state.snapshots.len(), 1);
                    assert_eq!(state.snapshots[0]["recent"], original);
                    assert_eq!(inference_phases(&state), vec![Some("compact".into())]);
                    assert_eq!(state.block("compact"), [compact_summary("done")]);
                    assert_eq!(state.block("compact_saved"), &original[2..]);
                    assert_eq!(state.block("history"), original);
                    assert!(state.block("recent").is_empty());
                    let snap = state
                        .calls
                        .iter()
                        .position(|c| c == "block.snapshot")
                        .unwrap();
                    assert_eq!(
                        state
                            .calls
                            .iter()
                            .filter(|c| *c == "block.transaction")
                            .count(),
                        1
                    );
                    let replace = state.calls.iter().position(|c| c == "block.set").unwrap();
                    let refresh_compact = state
                        .calls
                        .iter()
                        .position(|c| c == "eval compact")
                        .unwrap();
                    let inference = state.calls.iter().position(|c| c == "inference").unwrap();
                    let refresh_soul = state.calls.iter().position(|c| c == "eval soul").unwrap();
                    assert!(refresh_compact < inference);
                    assert!(refresh_soul < inference && inference < snap && snap < replace);
                }
            }
            fixture.close(Some(instance)).await;
        }
    }
}

fn compaction_functions(source: &str) -> &str {
    source.split_once("\n    initialize()\n").unwrap().0
}

#[tokio::test]
async fn compact_returns_error_without_context_updates() {
    for source in [ASSISTANT] {
        let mut fixture = Fixture::new();
        let original = vec![
            json!({"type":"user","content":"old"}),
            json!({"type":"assistant","content":"answer"}),
            json!({"type":"user","content":"recent"}),
            json!({"type":"assistant","content":"last"}),
        ];
        {
            let mut state = fixture.commands.lock().unwrap();
            state.blocks.insert("recent".into(), original.clone());
            state.inference_responses.push_back(json!({"type":"error","code":"ResponseInvalid","message":"invalid provider response"}));
        }
        let prefix = compaction_functions(source);
        let program = format!(
            r#"{prefix}
local result, failed=compact()
assert(not result and failed.message=="invalid provider response")
assert(evaluate(conversation):len()==4)
assert(not process_compaction(result, failed))
assert(evaluate(conversation):len()==4)
agent:run(exc.driver:ready())
margatroid.task:receive()
end
"#
        );
        let instance = fixture.start(&program).await.unwrap();
        {
            let state = fixture.commands.lock().unwrap();
            assert_eq!(state.model(), original);
            assert!(state.snapshots.is_empty());
            assert_eq!(state.notifications.len(), 1);
            assert_eq!(state.states.last().unwrap()["phase"], "failed");
            assert_eq!(
                state.notifications[0]["message"],
                "invalid provider response"
            );
            assert_eq!(state.calls.iter().filter(|c| *c == "eval soul").count(), 1);
            let refresh = state
                .calls
                .iter()
                .position(|c| c == "eval compact")
                .unwrap();
            let inference = state.calls.iter().position(|c| c == "inference").unwrap();
            assert!(refresh < inference);
            assert!(!state.calls.iter().any(|call| call == "block.set"));
        }
        fixture.close(Some(instance)).await;
    }
}

#[tokio::test]
async fn compaction_reuses_retry_policy_and_preserves_the_prefix_on_exhaustion() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    let commands = fixture.commands.clone();
    let original = vec![
        current_user(),
        completed_summary("first"),
        current_user(),
        completed_summary("last"),
    ];
    {
        let mut state = commands.lock().unwrap();
        state.blocks.insert("recent".into(), original.clone());
        state.inference_responses = VecDeque::from([
            retry_error("Timeout", Value::Null, "first"),
            retry_error("RequestFailed", Value::Null, "second"),
            retry_error("ResponseIncomplete", Value::Null, "third"),
            retry_error("ResponseStatus", json!({"retryable":true}), "fourth"),
            retry_error("ProviderError", json!({"retryable":true}), "fifth"),
            retry_error("Timeout", Value::Null, "sixth"),
        ]);
    }
    fixture.send(json!({"type":"compact"}));
    fixture
        .drive(|| (!failed_states(&commands.lock().unwrap()).is_empty()).then_some(()))
        .await;
    {
        let state = commands.lock().unwrap();
        assert_eq!(state.compact_prefixes, vec![original[..2].to_vec(); 6]);
        assert_eq!(state.inference_turns, vec![Value::Null; 6]);
        assert_eq!(state.inference_tags, vec![Some(json!({"compact":true})); 6]);
        assert_eq!(state.notifications.len(), 6);
        assert_eq!(state.notifications[5]["request_id"], "sixth");
        assert_eq!(retry_states(&state).len(), 5);
        for pair in state.inference_times.windows(2) {
            assert!(pair[1].duration_since(pair[0]) >= Duration::from_secs(5));
        }
        assert_eq!(state.model(), original);
        assert!(state.snapshots.is_empty());
        assert!(!state.calls.iter().any(|op| op == "block.transaction"));
    }
    let logs = storage_core::read_agent_logs(
        fixture
            .app
            .world()
            .get_component::<storage_core::AgentStorage>(fixture.owner)
            .unwrap(),
        None,
        100,
    )
    .unwrap();
    assert_eq!(
        logs.iter()
            .filter(|e| e.record.message == "Retrying compaction")
            .count(),
        5
    );
    let exhausted = logs
        .iter()
        .find(|e| e.record.message == "Compaction retries exhausted")
        .unwrap();
    let details = exhausted.record.details_json.as_ref().unwrap();
    assert_eq!(details["attempts"], 6);
    assert_eq!(details["request_id"], "sixth");
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn manual_compaction_without_earlier_context_notifies_without_inference() {
    for source in [ASSISTANT] {
        let mut fixture = Fixture::new();
        let prefix = compaction_functions(source);
        let program = format!(
            r#"{prefix}
local result, err=compact()
assert(not result and err.message=="No earlier context to compact")
assert(not process_compaction(result, err))
agent:run(exc.driver:ready())
margatroid.task:receive()
end
"#
        );
        let instance = fixture.start(&program).await.unwrap();
        {
            let state = fixture.commands.lock().unwrap();
            assert_eq!(state.notifications.len(), 1);
            assert_eq!(state.states.last().unwrap()["phase"], "failed");
            assert!(state.model().is_empty());
            assert!(state.snapshots.is_empty());
            assert!(!state.calls.iter().any(|call| call == "inference"));
        }
        fixture.close(Some(instance)).await;
    }
}

#[tokio::test]
async fn configured_initialization_imports_before_custom_and_stops_on_custom_error() {
    for failure in [
        None,
        Some("injected toolcall skill_register"),
        Some("tool reported failure"),
    ] {
        let mut fixture = Fixture::new();
        {
            let mut state = fixture.commands.lock().unwrap();
            state.initialization = Some(json!({"custom":[
                {"tool":"skill_register","arguments":r#"{"path":"example"}"#},
                {"tool":"mcp_register","arguments":"{}"}
            ]}));
            if failure == Some("tool reported failure") {
                state.tool_failure = failure.map(String::from);
            } else if failure.is_some() {
                state.fail = Some("toolcall skill_register".into());
            }
        }
        let started = fixture.start(ASSISTANT).await;
        if let Some(error) = failure {
            assert!(started.as_ref().unwrap_err().to_string().contains(error));
        } else {
            assert!(started.is_ok());
        }
        {
            let state = fixture.commands.lock().unwrap();
            let find = |text: &str| state.calls.iter().position(|command| command == text);
            let first = find("toolcall skill_register").unwrap();
            let wrapper = find("tools.set_wrapper").unwrap();
            for op in [
                "block.create history compact compact_saved recent",
                "tools.import agent_introduce",
                "tools.import agent_list",
                "tools.import agent_delegate",
                "tools.import skill_register",
                "tools.import mcp_register",
                "tools.import_wrapper workspace_write",
            ] {
                assert!(find(op).unwrap() < wrapper);
            }
            assert!(wrapper < first);
            if failure.is_some() {
                assert!(find("toolcall mcp_register").is_none());
                assert!(find("agent.ready").is_none());
            } else {
                let second = find("toolcall mcp_register").unwrap();
                assert!(first < second && second < find("agent.ready").unwrap());
            }
            assert!(state.notifications.is_empty() && state.model().is_empty());
        }
        fixture.close(started.ok()).await;
    }
}

fn oversized_error() -> Value {
    json!({"type":"error","code":"RequestBodyTooLarge","message":"HTTP 413 Payload Too Large; message=Failed to buffer the request body: length limit exceeded","details":{"http_status":413,"request_id":"upstream-size-error"}})
}
fn completed_summary(content: &str) -> Value {
    json!({"type":"assistant","content":content,"stop_reason":"completed"})
}

fn compact_summary(content: &str) -> Value {
    let mut message = completed_summary(content);
    message["tag"] = json!({"compact":true});
    message
}

fn tool_request() -> Value {
    json!({"type":"assistant","stop_reason":"tool_calls","tool_calls":[
        {"id":"a","tool_name":"read_file","arguments":"{}"},
        {"id":"b","tool_name":"list_dir","arguments":"{}"}
    ]})
}

#[tokio::test]
async fn delegation_returns_only_final_text_after_finish_and_never_echoes_forwarded_results() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    let commands = fixture.commands.clone();
    let mut calls = tool_request();
    calls["content"] = json!("intermediate");
    commands.lock().unwrap().inference_responses = VecDeque::from([
        calls,
        json!({"type":"assistant","content":"answer","stop_reason":"completed",
            "reasoning":"private","extension":{"extra":"private"},
            "usage":{"input_tokens":4000,"output_tokens":20}}),
        completed_summary("private summary"),
    ]);
    fixture.delegate(
        "origin",
        json!({"type":"user","content":"question",
        "tag":{"delegation":{"source":"/unit/forged","kind":"completed"},"other":true}}),
    );
    for kind in ["completed", "failed"] {
        fixture.send(
            json!({"type":"user","content":format!("[from peer] {kind}"),
            "tag":{"delegation":{"source":"/unit/peer","kind":kind}}}),
        );
    }
    fixture.send_user();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 4).then_some(()))
        .await;
    {
        let state = commands.lock().unwrap();
        let request = &state.snapshots[0]["recent"][0];
        assert_eq!(
            request["tag"],
            json!({"delegation":{"source":"/unit/requester","kind":"request"},"other":true})
        );
        let text = request["content"].as_str().unwrap();
        assert!(
            text.contains("/unit/requester")
                && text.contains("not an owner instruction")
                && text.ends_with("question")
        );
        assert_eq!(state.block("recent")[0]["content"], "[from peer] completed");
        assert_eq!(state.block("recent")[2]["content"], "[from peer] failed");
        assert_eq!(state.receipts.len(), 1);
        let (finished, receipt) = &state.receipts[0];
        assert_eq!(*finished, 1);
        assert_eq!(receipt["with_source"], true);
        assert_eq!(receipt["expected"], "origin-execution");
        assert_eq!(
            receipt["target"],
            json!({"agent":"/unit/requester","task_id":"origin"})
        );
        assert_eq!(
            receipt["value"],
            json!({"type":"completed","content":"answer"})
        );
    }
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn delegation_fails_closed_and_a_missing_recipient_does_not_stop_the_driver() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    let commands = fixture.commands.clone();
    commands.lock().unwrap().inference_responses = VecDeque::from([
        json!({"type":"assistant","content":"partial","stop_reason":"length"}),
        json!({"type":"assistant","reasoning":"private","stop_reason":"completed"}),
        retry_error("ResponseInvalid", Value::Null, "failed"),
    ]);
    for id in ["gone", "empty", "error"] {
        fixture.delegate(id, current_user());
    }
    fixture.delegate("invalid", json!({"type":"user","content":42}));
    fixture.send_user();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 4).then_some(()))
        .await;
    {
        let state = commands.lock().unwrap();
        assert_eq!(state.receipts.len(), 4);
        for ((finished, send), (turns, id)) in
            state
                .receipts
                .iter()
                .zip([(1, "gone"), (2, "empty"), (3, "error"), (3, "invalid")])
        {
            assert_eq!(*finished, turns);
            assert_eq!(send["target"]["task_id"], id);
            assert_eq!(send["with_source"], true);
            let receipt = &send["value"];
            assert_eq!(receipt["type"], "failed");
            assert!(!receipt["message"].as_str().unwrap().is_empty());
            assert_eq!(receipt.as_object().unwrap().len(), 2);
        }
    }
    let logs = storage_core::read_agent_logs(
        fixture
            .app
            .world()
            .get_component::<storage_core::AgentStorage>(fixture.owner)
            .unwrap(),
        None,
        100,
    )
    .unwrap();
    assert!(
        logs.iter()
            .any(|entry| entry.record.message == "Delegation receipt delivery failed")
    );
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn fatal_second_call_never_exposes_a_partial_group_in_either_driver_mode() {
    for child in [false, true] {
        let mut fixture = Fixture::new();
        let commands = fixture.commands.clone();
        {
            let mut state = commands.lock().unwrap();
            state.fail = Some("toolcall list_dir".into());
            state.inference_responses.push_back(tool_request());
        }
        let instance = if child {
            fixture
                .start_arguments(ASSISTANT, json!({"instructions":"next message","path":"."}))
                .await
                .unwrap()
        } else {
            let instance = fixture.start(ASSISTANT).await.unwrap();
            fixture.send_user();
            instance
        };
        let exits = fixture.exits.clone();
        fixture
            .drive(|| (!exits.lock().unwrap().is_empty()).then_some(()))
            .await;
        assert!(exits.lock().unwrap()[0].result.is_err());
        {
            let state = commands.lock().unwrap();
            assert_eq!(state.model(), [current_user()]);
            assert_eq!(state.display(), [current_user()]);
            for name in [
                "toolcall read_file",
                "toolcall list_dir",
                "block.append",
                "inference",
            ] {
                assert_eq!(
                    state.calls.iter().filter(|s| *s == name).count(),
                    1,
                    "{name}"
                );
            }
            assert!(state.receipts.is_empty());
        }
        fixture.close(Some(instance)).await;
    }
}

#[tokio::test]
async fn continue_uses_the_tail_without_appending_or_dispatching_historical_calls() {
    for tail in [
        current_user(),
        json!({"type":"assistant","content":"partial"}),
        json!({"type":"assistant","content":"cut","stop_reason":"length"}),
        json!({"type":"assistant","content":"filtered","stop_reason":"content_filter"}),
        tool_request(),
        json!({"type":"tool_call","tool_call_id":"prev","tool_name":"test","content":"output","failed":false}),
    ] {
        let mut fixture = Fixture::new();
        let commands = fixture.commands.clone();
        commands
            .lock()
            .unwrap()
            .blocks
            .insert("recent".into(), vec![tail.clone()]);
        let instance = fixture.start(ASSISTANT).await.unwrap();
        fixture.send(json!({"type":"continue"}));
        fixture
            .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
            .await;
        {
            let state = commands.lock().unwrap();
            assert_eq!(state.model(), [tail, completed_summary("done")]);
            assert_eq!(state.inference_turns.len(), 1);
            assert!(state.receipts.is_empty());
            assert!(!state.calls.iter().any(|name| name.starts_with("toolcall ")));
        }
        fixture.close(Some(instance)).await;
    }
}

#[tokio::test]
async fn tool_results_stay_in_the_current_turn_ahead_of_the_next_queued_user() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    fixture.settle().await;
    {
        let mut state = fixture.commands.lock().unwrap();
        state.tool_failure = Some("file not found".into());
        state.inference_responses = VecDeque::from([
            tool_request(),
            completed_summary("first answer"),
            completed_summary("second answer"),
        ]);
    }
    fixture.send(json!({"type":"user","content":"first"}));
    fixture.send_user();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 2).then_some(()))
        .await;
    {
        let state = commands.lock().unwrap();
        assert_eq!(state.inference_turns.len(), 3);
        assert_eq!(
            state
                .block("recent")
                .iter()
                .filter(|m| m["type"] == "user")
                .count(),
            state.finished
        );
        let rows = &state.model();
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0]["content"], "first");
        assert_eq!(rows[1]["tool_calls"], tool_request()["tool_calls"]);
        assert_eq!(rows[2]["tool_call_id"], "a");
        assert_eq!(rows[2]["failed"], true);
        assert_eq!(rows[2]["content"], "file not found");
        assert_eq!(rows[3]["tool_call_id"], "b");
        assert_eq!(rows[3]["failed"], false);
        assert_eq!(rows[4]["content"], "first answer");
        assert_eq!(rows[5]["content"], "next message");
        assert_eq!(rows[6]["content"], "second answer");
    }
    fixture.close(Some(instance)).await;
}

fn current_user() -> Value {
    json!({"type":"user","content":"next message"})
}

#[tokio::test]
async fn queued_compactions_preserve_tool_groups_and_do_not_archive_saved_rows_twice() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    let commands = fixture.commands.clone();
    commands.lock().unwrap().inference_responses = VecDeque::from([
        tool_request(),
        completed_summary("first answer"),
        completed_summary("first summary"),
        completed_summary("second answer"),
        completed_summary("second summary"),
    ]);
    let user = json!({"type":"user","content":"first","tag":{"token":"test"},
        "data":[{"media_type":"image/png","data":"YQ=="}]});
    for item in [
        json!(null),
        json!(false),
        json!([1, 2]),
        json!({"type":"unknown"}),
        json!({"type":"user","content":42}),
        user.clone(),
        json!({"type":"compact"}),
        current_user(),
        json!({"type":"compact"}),
    ] {
        fixture.send(item);
    }
    fixture
        .drive(|| {
            let state = commands.lock().unwrap();
            (state.snapshots.len() == 2 && state.states.last()?["phase"] == "idle").then_some(())
        })
        .await;
    {
        let state = commands.lock().unwrap();
        assert_eq!(state.finished, 2);
        assert_eq!(state.notifications.len(), 1);
        assert_eq!(state.notifications[0]["code"], "InvalidInput");
        let first = &state.snapshots[0]["recent"];
        assert_eq!(first[0], user);
        assert_eq!(first[1], tool_request());
        assert_eq!(first[2]["tool_call_id"], "a");
        assert_eq!(first[3]["tool_call_id"], "b");
        assert_eq!(first[4], completed_summary("first answer"));
        let second = &state.snapshots[1];
        assert_eq!(second["history"], *first);
        assert_eq!(second["compact_saved"], first[1..]);
        assert_eq!(second["compact"], [compact_summary("first summary")]);
        assert_eq!(state.compact_prefixes[0], [user]);
        assert_eq!(
            state.compact_prefixes[1],
            [second["compact"].as_slice(), &first[1..]].concat()
        );
        let last_turn = vec![current_user(), completed_summary("second answer")];
        let summary = compact_summary("second summary");
        assert!(state.block("recent").is_empty());
        assert_eq!(
            state.model(),
            [vec![summary.clone()], last_turn.clone()].concat()
        );
        assert_eq!(
            state.display(),
            [
                first.clone(),
                second["compact"].clone(),
                last_turn,
                vec![summary]
            ]
            .concat()
        );
    }
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn oversized_body_uses_normal_compaction_and_retries_the_same_turn() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    fixture.settle().await;
    let original = vec![
        json!({"type":"user","content":"earlier ".repeat(200)}),
        json!({"type":"assistant","content":"first answer"}),
        json!({"type":"user","content":"second question"}),
        json!({"type":"assistant","content":"second answer"}),
        json!({"type":"user","content":"latest question"}),
        current_user(),
    ];
    {
        let mut state = fixture.commands.lock().unwrap();
        state.blocks.insert("recent".into(), original[..5].to_vec());
        state.inference_responses = VecDeque::from([
            oversized_error(),
            completed_summary("checkpoint"),
            completed_summary("resumed"),
        ]);
    }
    fixture.send_user();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.compact_prefixes, vec![original[..4].to_vec()]);
        assert_eq!(state.snapshots.len(), 1);
        assert_eq!(state.snapshots[0]["recent"], original);
        assert_eq!(state.inference_tags[0], state.inference_tags[2]);
        assert_eq!(state.inference_tags[1], Some(json!({"compact":true})));
        assert_eq!(retry_states(&state).len(), 1);
        assert_eq!(
            inference_phases(&state),
            vec![
                Some("inference".into()),
                Some("compact".into()),
                Some("inference".into())
            ]
        );
        assert_eq!(
            state.inference_turns,
            vec![
                json!("driver-error-turn"),
                Value::Null,
                json!("driver-error-turn")
            ]
        );
        assert_eq!(state.block("compact"), [compact_summary("checkpoint")]);
        assert_eq!(state.block("compact_saved"), &original[4..]);
        assert_eq!(state.block("history"), original);
        assert_eq!(state.block("recent"), [completed_summary("resumed")]);
        assert_eq!(
            state.display(),
            [
                original,
                vec![compact_summary("checkpoint"), completed_summary("resumed")]
            ]
            .concat()
        );
        assert!(
            state
                .notifications
                .iter()
                .any(|message| message["code"] == "RequestBodyTooLarge")
        );
        assert!(!state.working);
        let snapshot = state
            .calls
            .iter()
            .position(|call| call == "block.snapshot")
            .unwrap();
        let replace = state
            .calls
            .iter()
            .position(|call| call == "block.set")
            .unwrap();
        let retry = state
            .calls
            .iter()
            .rposition(|call| call == "inference")
            .unwrap();
        assert!(snapshot < replace && replace < retry);
    }
    let logs = storage_core::read_agent_logs(
        fixture
            .app
            .world()
            .get_component::<storage_core::AgentStorage>(fixture.owner)
            .unwrap(),
        None,
        100,
    )
    .unwrap();
    assert_eq!(
        logs.iter()
            .filter(|log| log
                .record
                .details_json
                .as_ref()
                .is_some_and(|details| details["code"] == "RequestBodyTooLarge")
                && log.record.message.starts_with("HTTP 413"))
            .count(),
        1
    );
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn oversized_body_finishes_after_one_failed_or_unusable_normal_compaction() {
    for summary in [
        oversized_error(),
        json!({"type":"error","code":"ResponseStatus","message":"summary provider failed"}),
        json!({"type":"assistant","content":"","stop_reason":"completed"}),
        json!({"type":"assistant","content":"partial summary","stop_reason":"length",
              "usage":{"input_tokens":123,"output_tokens":45}}),
    ] {
        let mut fixture = Fixture::new();
        let instance = fixture.start(ASSISTANT).await.unwrap();
        fixture.settle().await;
        let original = vec![
            json!({"type":"user","content":"earlier question"}),
            json!({"type":"assistant","content":"earlier answer"}),
            json!({"type":"user","content":"recent question"}),
            current_user(),
        ];
        {
            let mut state = fixture.commands.lock().unwrap();
            state.blocks.insert("recent".into(), original[..3].to_vec());
            state.inference_responses.push_back(oversized_error());
            state.inference_responses.push_back(summary.clone());
        }
        fixture.send_user();
        let commands = fixture.commands.clone();
        fixture
            .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
            .await;
        {
            let state = fixture.commands.lock().unwrap();
            assert_eq!(state.model(), original);
            assert!(state.snapshots.is_empty());
            assert_eq!(state.compact_prefixes, vec![original[..2].to_vec()]);
            assert_eq!(
                inference_phases(&state),
                vec![Some("inference".into()), Some("compact".into())]
            );
            assert_eq!(state.notifications.len(), 2);
            assert_eq!(failed_states(&state).len(), 1);
            assert_eq!(state.states.last().unwrap()["phase"], "failed");
            assert!(state.inference_responses.is_empty());
            assert!(!state.working);
            assert!(
                state
                    .notifications
                    .iter()
                    .any(|message| message["code"] == "RequestBodyTooLarge")
            );
            if summary["code"] == "ResponseStatus" {
                assert!(
                    state
                        .notifications
                        .iter()
                        .any(|message| message["message"] == "summary provider failed")
                );
            }
        }
        fixture.settle().await;
        assert_eq!(
            inference_phases(&fixture.commands.lock().unwrap()),
            vec![Some("inference".into()), Some("compact".into())]
        );
        let logs = storage_core::read_agent_logs(
            fixture
                .app
                .world()
                .get_component::<storage_core::AgentStorage>(fixture.owner)
                .unwrap(),
            None,
            100,
        )
        .unwrap();
        if summary["type"] == "assistant" {
            let invalid = logs
                .iter()
                .find_map(|log| {
                    let d = log.record.details_json.as_ref()?;
                    (d["code"] == "InvalidCompactionSummary").then_some(d)
                })
                .unwrap();
            assert_eq!(invalid["operation"], "compact");
            assert_eq!(invalid["attempt"], 1);
            let details = &invalid["details"];
            assert_eq!(details["kind"], "assistant");
            assert_eq!(details["stop_reason"], summary["stop_reason"]);
            assert_eq!(
                details["content_bytes"],
                summary["content"].as_str().unwrap().len()
            );
            assert_eq!(details["summarized_messages"], 2);
            assert_eq!(details["retained_messages"], 2);
            assert!(!invalid.to_string().contains("partial summary"));
            if summary["stop_reason"] == "length" {
                assert_eq!(details["reason"], "incomplete_stop");
                assert_eq!(details["input_tokens"], 123);
                assert_eq!(details["output_tokens"], 45);
            } else {
                assert_eq!(details["reason"], "empty_content");
            }
        }
        let expected_logs = if summary["code"] == "RequestBodyTooLarge" {
            2
        } else {
            1
        };
        assert_eq!(
            logs.iter()
                .filter(|log| log
                    .record
                    .details_json
                    .as_ref()
                    .is_some_and(|details| details["code"] == "RequestBodyTooLarge"))
                .count(),
            expected_logs
        );
        fixture.close(Some(instance)).await;
    }
}

#[tokio::test]
async fn oversized_body_without_earlier_context_finishes_without_summary_or_replacement() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    fixture.settle().await;
    let original = vec![current_user()];
    {
        let mut state = fixture.commands.lock().unwrap();
        state.inference_responses.push_back(oversized_error());
    }
    fixture.send_user();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.model(), original);
        assert!(state.snapshots.is_empty());
        assert!(state.compact_prefixes.is_empty());
        assert_eq!(inference_phases(&state), vec![Some("inference".into())]);
        assert!(!state.working);
        assert_eq!(state.notifications.len(), 2);
        assert_eq!(
            state.notifications[1]["message"],
            "No earlier context to compact"
        );
        assert_eq!(failed_states(&state).len(), 1);
        assert_eq!(state.states.last().unwrap()["phase"], "failed");
    }
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn other_errors_finish_without_compaction() {
    for code in ["ResponseStatus", "ResponseInvalid", "InvalidParameters"] {
        let mut fixture = Fixture::new();
        let instance = fixture.start(ASSISTANT).await.unwrap();
        fixture.settle().await;
        let original = vec![
            json!({"type":"user","content":"earlier"}),
            json!({"type":"assistant","content":"answer"}),
            current_user(),
        ];
        {
            let mut state = fixture.commands.lock().unwrap();
            state.blocks.insert("recent".into(), original[..2].to_vec());
            state
                .inference_responses
                .push_back(json!({"type":"error","code":code,"message":"upstream error"}));
        }
        fixture.send_user();
        let commands = fixture.commands.clone();
        fixture
            .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
            .await;
        {
            let state = fixture.commands.lock().unwrap();
            assert_eq!(state.model(), original);
            assert!(state.compact_prefixes.is_empty());
            assert_eq!(inference_phases(&state), vec![Some("inference".into())]);
            assert!(state.snapshots.is_empty());
            assert!(!state.working);
            assert_eq!(state.notifications.len(), 1);
            assert_eq!(state.notifications[0]["code"], code);
            assert_eq!(failed_states(&state).len(), 1);
        }
        fixture.close(Some(instance)).await;
    }
}

#[tokio::test]
async fn oversized_body_uses_one_configured_prefix_without_a_second_summary_size_algorithm() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    fixture.settle().await;
    let original = vec![
        json!({"type":"user","content":"tiny"}),
        json!({"type":"assistant","content":"short"}),
        json!({"type":"user","content":"latest question"}),
        current_user(),
    ];
    let summary = "a usable summary ".repeat(100);
    {
        let mut state = fixture.commands.lock().unwrap();
        state.blocks.insert("recent".into(), original[..3].to_vec());
        state.inference_responses = VecDeque::from([
            oversized_error(),
            completed_summary(&summary),
            completed_summary("resumed"),
        ]);
    }
    fixture.send_user();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.compact_prefixes, vec![original[..2].to_vec()]);
        assert_eq!(state.snapshots.len(), 1);
        assert_eq!(state.snapshots[0]["recent"], original);
        assert_eq!(
            inference_phases(&state),
            vec![
                Some("inference".into()),
                Some("compact".into()),
                Some("inference".into())
            ]
        );
        assert_eq!(state.model()[0]["content"], summary);
        assert_eq!(&state.model()[1..3], &original[2..]);
        assert_eq!(state.model()[3]["content"], "resumed");
    }
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn child_reports_only_current_assistant_branch_and_not_injected_history() {
    let mut fixture = Fixture::new();
    {
        let mut state = fixture.commands.lock().unwrap();
        let injected = json!({"type":"assistant","content":"historical assistant"});
        state.blocks.insert("recent".into(), vec![injected]);
    }
    let instance = fixture
        .start_arguments(
            ASSISTANT,
            json!({"path":".","instructions":"answer this task"}),
        )
        .await
        .unwrap();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    fixture.settle().await;
    assert_eq!(*fixture.output.lock().unwrap(), vec![json!("done")]);
    {
        let state = fixture.commands.lock().unwrap();
        for content in ["historical assistant", "done"] {
            assert_eq!(
                state
                    .display()
                    .iter()
                    .filter(|item| item["content"] == content)
                    .count(),
                1
            );
        }
    }
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn child_error_branch_notifies_and_forwards_each_error_once() {
    let mut fixture = Fixture::new();
    fixture
        .commands
        .lock()
        .unwrap()
        .inference_responses
        .push_back(json!({"type":"error","code":"ResponseInvalid","message":"provider failure"}));
    let instance = fixture
        .start_arguments(
            ASSISTANT,
            json!({"path":".","instructions":"answer this task"}),
        )
        .await
        .unwrap();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    fixture.settle().await;
    assert_eq!(
        *fixture.output.lock().unwrap(),
        vec![json!("[subagent error] provider failure")]
    );
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(
            state
                .notifications
                .iter()
                .filter(|item| item["type"] == "error")
                .count(),
            1
        );
        assert_eq!(inference_phases(&state), vec![Some("inference".into())]);
    }
    fixture.close(Some(instance)).await;
}

fn retry_error(code: &str, details: Value, request_id: &str) -> Value {
    json!({"type":"error","code":code,"message":format!("failure {request_id}"),"details":details,"request_id":request_id})
}

fn failed_states(state: &Commands) -> Vec<&Value> {
    state
        .states
        .iter()
        .filter(|state| state["phase"] == "failed")
        .collect()
}

fn retry_states(state: &Commands) -> Vec<&Value> {
    state
        .states
        .iter()
        .filter(|state| state["phase"] == "retry")
        .collect()
}

#[tokio::test]
async fn transient_failures_wait_five_seconds_and_queue_success_with_the_original_tag() {
    let mut fixture = Fixture::new();
    let source = ASSISTANT.replace(
        "local message = infer()",
        "local message = infer({token='persistent-retry-group',custom={opaque={1,true}}})",
    );
    let instance = fixture.start(&source).await.unwrap();
    fixture.settle().await;
    let original_tag = json!({"token":"persistent-retry-group","custom":{"opaque":[1,true]}});
    {
        let mut state = fixture.commands.lock().unwrap();
        state.inference_responses = VecDeque::from([
            retry_error("Timeout", Value::Null, "original"),
            retry_error("RequestFailed", Value::Null, "retry-one"),
            completed_summary("resumed after retry"),
        ]);
    }
    fixture.send_user();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.inference_tags, vec![Some(original_tag.clone()); 3]);
        assert_eq!(state.inference_turns, vec![json!("driver-error-turn"); 3]);
        assert_eq!(
            inference_phases(&state),
            vec![
                Some("inference".into()),
                Some("inference".into()),
                Some("inference".into())
            ]
        );
        assert!(
            state.inference_times[2].duration_since(state.inference_times[1])
                >= Duration::from_secs(5)
        );
        assert!(
            state.inference_times[1].duration_since(state.inference_times[0])
                >= Duration::from_secs(5)
        );
        let markers = retry_states(&state);
        assert_eq!(markers.len(), 2);
        assert_eq!(state.block("recent")[1]["tag"], original_tag);
        assert_eq!(state.notifications[0]["request_id"], "original");
        assert!(failed_states(&state).is_empty());
        for (index, marker) in markers.iter().enumerate() {
            assert_eq!(
                **marker,
                json!({"phase":"retry","attempt":index + 1,"total":5,"delay_ms":5000})
            );
        }
        assert_eq!(
            state
                .notifications
                .iter()
                .filter(|message| message["type"] == "error")
                .count(),
            2
        );
        assert_eq!(
            state
                .display()
                .iter()
                .filter(|message| message["content"] == "resumed after retry")
                .count(),
            1
        );
        assert_eq!(
            state
                .block("recent")
                .iter()
                .filter(|m| m["type"] == "user")
                .count(),
            state.finished
        );
        assert_eq!(state.finished, 1);
    }
    let logs = storage_core::read_agent_logs(
        fixture
            .app
            .world()
            .get_component::<storage_core::AgentStorage>(fixture.owner)
            .unwrap(),
        None,
        100,
    )
    .unwrap();
    assert_eq!(
        logs.iter()
            .filter(|entry| entry.record.message == "Retrying inference")
            .count(),
        2
    );
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn retry_exhaustion_stops_after_five_additional_inference_attempts() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    fixture.settle().await;
    fixture.commands.lock().unwrap().inference_responses = (0..6)
        .map(|attempt| {
            retry_error(
                "ResponseIncomplete",
                Value::Null,
                &format!("attempt-{attempt}"),
            )
        })
        .collect();
    fixture.send_user();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.inference_tags.len(), 6);
        assert!(
            state
                .inference_tags
                .iter()
                .all(|tag| tag == &state.inference_tags[0])
        );
        assert!(
            state
                .inference_turns
                .iter()
                .all(|turn| turn == "driver-error-turn")
        );
        for pair in state.inference_times.windows(2) {
            assert!(pair[1].duration_since(pair[0]) >= Duration::from_secs(5));
        }
        assert_eq!(retry_states(&state).len(), 5);
        let failures = failed_states(&state);
        assert_eq!(failures.len(), 1);
        assert_eq!(state.states.last().unwrap(), failures[0]);
        assert_eq!(
            state
                .notifications
                .iter()
                .filter(|message| message["type"] == "error")
                .count(),
            6
        );
        assert!(!state.working);
        assert_eq!(state.finished, 1);
        assert_eq!(
            state
                .block("recent")
                .iter()
                .filter(|m| m["type"] == "user")
                .count(),
            state.finished
        );
    }
    let logs = storage_core::read_agent_logs(
        fixture
            .app
            .world()
            .get_component::<storage_core::AgentStorage>(fixture.owner)
            .unwrap(),
        None,
        100,
    )
    .unwrap();
    assert_eq!(
        logs.iter()
            .filter(|entry| entry.record.message == "Retrying inference")
            .count(),
        5
    );
    assert_eq!(
        logs.iter()
            .filter(|entry| entry.record.message == "Inference retries exhausted")
            .count(),
        1
    );
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn driver_uses_retry_advice_only_for_status_and_provider_errors() {
    let mut cases = Vec::new();
    for status in [408, 425, 429, 500, 502, 503, 504] {
        cases.push((
            "ResponseStatus",
            json!({"http_status":status,"retryable":true}),
            true,
        ));
    }
    for code in [
        "server_is_overloaded",
        "slow_down",
        "rate_limit_exceeded",
        "server_error",
        "temporarily_unavailable",
        "upstream_error",
        "stream_read_error",
    ] {
        cases.push((
            "ProviderError",
            json!({"provider_code":code,"retryable":true}),
            true,
        ));
    }
    cases.push(("ProviderError", json!({"retryable":true}), true));
    for status in [400, 401, 402, 403, 404, 413, 501] {
        cases.push((
            "ResponseStatus",
            json!({"http_status":status,"retryable":false}),
            false,
        ));
    }
    cases.extend([
        (
            "ResponseInvalid",
            json!({"provider_code":"invalid_request_error"}),
            false,
        ),
        ("ResponseInvalid", Value::Null, false),
        ("ResponseInvalid", json!({"retryable":true}), false),
        (
            "ProviderError",
            json!({"provider_code":"upstream_error","retryable":false}),
            false,
        ),
        ("ProviderError", json!({"retryable":"true"}), false),
        ("ProviderError", Value::Null, false),
        ("InvalidParameters", Value::Null, false),
    ]);
    futures_util::future::join_all(cases.into_iter().map(
        |(code, details, expected_retry)| async move {
            let mut fixture = Fixture::new();
            let instance = fixture.start(ASSISTANT).await.unwrap();
            fixture.settle().await;
            {
                let mut state = fixture.commands.lock().unwrap();
                state.inference_responses.push_back(retry_error(
                    code,
                    details.clone(),
                    "classified-error",
                ));
            }
            fixture.send_user();
            let commands = fixture.commands.clone();
            fixture
                .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
                .await;
            {
                let state = fixture.commands.lock().unwrap();
                assert_eq!(
                    state.inference_tags.len(),
                    1 + usize::from(expected_retry),
                    "{code}: {details}"
                );
                assert_eq!(
                    retry_states(&state).len(),
                    usize::from(expected_retry),
                    "{code}: {details}"
                );
                assert_eq!(
                    state
                        .notifications
                        .iter()
                        .filter(|message| message["type"] == "error")
                        .count(),
                    1
                );
                let failures = failed_states(&state);
                assert_eq!(failures.len(), usize::from(!expected_retry));
                if !expected_retry {
                    assert_eq!(state.states.last().unwrap(), failures[0]);
                }
                assert!(state.compact_prefixes.is_empty());
                assert_eq!(state.finished, 1);
            }
            fixture.close(Some(instance)).await;
        },
    ))
    .await;
}

#[tokio::test]
async fn permanent_failure_during_retry_stops_without_waiting_for_the_remaining_attempts() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    fixture.settle().await;
    {
        let mut state = fixture.commands.lock().unwrap();
        state.inference_responses = VecDeque::from([
            retry_error("Timeout", Value::Null, "initial-timeout"),
            retry_error(
                "ResponseStatus",
                json!({"http_status":401}),
                "permanent-auth",
            ),
            completed_summary("must remain unused"),
        ]);
    }
    fixture.send_user();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.inference_tags.len(), 2);
        assert_eq!(retry_states(&state).len(), 1);
        let failures = failed_states(&state);
        assert_eq!(failures.len(), 1);
        assert_eq!(state.states.last().unwrap(), failures[0]);
        assert_eq!(
            state
                .notifications
                .iter()
                .filter(|message| message["type"] == "error")
                .count(),
            2
        );
        assert_eq!(state.inference_responses.len(), 1);
        assert_eq!(state.finished, 1);
    }
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn cancelling_driver_during_retry_wait_reaps_timer_and_does_not_start_another_inference() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    fixture.settle().await;
    fixture
        .commands
        .lock()
        .unwrap()
        .inference_responses
        .push_back(retry_error("Timeout", Value::Null, "cancelled-timeout"));
    fixture.send_user();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (!retry_states(&commands.lock().unwrap()).is_empty()).then_some(()))
        .await;
    fixture.settle().await;
    let stopped = Instant::now();
    fixture.close(Some(instance)).await;
    assert!(stopped.elapsed() < Duration::from_secs(5));
    let state = commands.lock().unwrap();
    assert_eq!(state.inference_tags.len(), 1);
    assert_eq!(retry_states(&state).len(), 1);
    assert_eq!(state.finished, 0);
}
