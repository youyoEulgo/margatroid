use address::WorldAddressExt;
use app_runtime_plugin::{RuntimePlugin, WorldEventExt};
use async_runtime_plugin::AsyncRuntimePlugin;
use core_plugin::{App, World};
use lua_runtime_core::*;
use lua_runtime_plugin::LuaRuntimePlugin;
use mcl_core::{MclCommand, MclValue, MessageArray};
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
    pending: VecDeque<Value>,
    history: Vec<Value>,
    calls: Vec<String>,
    fail: Option<String>,
    recovery_fail: Option<String>,
    recovery_after_failure: Option<String>,
    working: bool,
    finished: usize,
    malformed_config: bool,
    initialization: Option<Value>,
    inference_error: bool,
    conversation: Vec<Value>,
    snapshots: Vec<Vec<Value>>,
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

// Run the shipped drivers in a real Workspace Lua VM. The command responder is
// deliberately controlled so every boundary can fail independently of storage.
struct Fixture {
    app: App,
    _root: tempfile::TempDir,
    owner: core_plugin::Entity,
    workspace: core_plugin::Entity,
    commands: Arc<Mutex<Commands>>,
    exits: Arc<Mutex<Vec<DriverLuaVmExited>>>,
    output: Arc<Mutex<Vec<Value>>>,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default())
            .add_plugin(AsyncRuntimePlugin)
            .add_plugin(LuaRuntimePlugin::new());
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
        let address = app.world_mut().register_address(workspace, "/unit").unwrap();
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
        let events = app.world().event_sender();
        struct WakeQuery(async_runtime_plugin::Reply<Arc<Mutex<DriverWakeSlot>>>);
        impl core_plugin::Event for WakeQuery {}
        app.add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(move |w: &mut World| {
                for query in w.event_reader::<WakeQuery>() {
                    let _ = query
                        .0
                        .send(w.get_component::<DriverLuaVm>(owner).unwrap().wake.clone());
                }
            })
            .on::<WakeQuery>(),
        );
        app.world_mut().insert_resource(LuaServices::new(move|identity,method,args|{let events=events.clone();let forwarded=forwarded.clone();Box::pin(async move{
            match method.as_str(){
                "execution_finished"|"tools_register"|"task_return_result"=>Ok(json!({})),
                "agent_create"=>Ok(json!({"address":"/unit/driver-errors"})),
                "task_append_output"=>{forwarded.lock().unwrap().push(args);Ok(Value::Null)},
                "agent_info"=>Ok(json!({"address":"/unit/driver-errors","inference":{"model":"fixture"},"model":{"context_window_tokens":4096}})),
                "wait"=>{let(tx,rx)=async_runtime_plugin::Reply::channel();events.send_event(WakeQuery(tx));let slot=rx.await.unwrap();tokio::select!{_=identity.cancel.cancelled()=>Err(LuaRuntimeError::new(LuaRuntimeErrorKind::Cancelled,"cancelled")),result=DriverWakeSlot::wait(slot)=>{result?;Ok(serde_json::Value::Null)}}},
                "task_receive"=>std::future::pending::<Result<Value,LuaRuntimeError>>().await,
                "mcl_execute"=>{let(tx,rx)=oneshot::channel();events.send_event(MclCommand{id:"fixture-mcl".into(),source:mcl_core::MclSource::Entity{entity:identity.source,address:identity.address,instance:Some(identity.instance)},target:owner,instruction:mcl_core::MclInstruction{text:args["instruction"].as_str().unwrap().into(),arguments:serde_json::from_value(args["arguments"].clone()).unwrap()},cancel:identity.cancel,reply:Arc::new(Mutex::new(Some(tx)))});Ok(match rx.await.unwrap().unwrap(){MclValue::Unit=>json!({}),value=>serde_json::to_value(value).unwrap()})},
                _=>Err(LuaRuntimeError::new(LuaRuntimeErrorKind::InvalidRequest,"unknown service")),
            }
        })}));
        let commands = Arc::new(Mutex::new(Commands::default()));
        let state = commands.clone();
        app.add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(move |world: &mut World| {
                let requests: Vec<_> = world.event_reader::<MclCommand>().into_iter().cloned().collect();
                for request in requests {
                    let text = request.instruction.text.as_str();
                    let mut state = state.lock().unwrap();
                    state.calls.push(text.to_owned());
                    if text.starts_with("EFFECT inference ") {
                        state.inference_turns.push(request.instruction.arguments[0].clone());
                        assert_eq!(request.instruction.arguments.len(), 2);
                        assert!(request.instruction.arguments[1].is_object());
                        assert!(request.instruction.arguments[1]["token"].is_string());
                        if text.contains("msg.compact_context") {
                            assert_eq!(text, "EFFECT inference (msg.instructions, msg.compact_context, msg.compact_prompt) ? ?");
                            assert_eq!(request.instruction.arguments[0], Value::Null);
                        } else {
                            assert_eq!(text, "EFFECT inference (msg.instructions, session.conversation) ? ?");
                        }
                        let label = state.history.iter().rev().find(|item| item["type"] == "tag" && item["tag"]["token"] == request.instruction.arguments[1]["token"]).map(|item| {
                            if item["tag"].get("retry").is_some() { "retry".to_owned() }
                            else if item["tag"].get("compact").is_some() { "compact".to_owned() }
                            else { "inference".to_owned() }
                        });
                        state.inference_labels.push(label);
                        state.inference_times.push(Instant::now());
                        state.inference_tags.push(Some(request.instruction.arguments[1].clone()));
                    }
                    let failed = state.fail.as_deref() == Some(text) || state.recovery_fail.as_deref() == Some(text);
                    let result = if failed {
                        if state.fail.as_deref() == Some(text) {
                            state.fail = None;
                            state.recovery_fail = state.recovery_after_failure.take();
                        }
                        if state.recovery_fail.as_deref() == Some(text) { state.recovery_fail = None; }
                        MclValue::Error(json!({"type":"error", "message":format!("injected {text}"), "request_id":request.id}))
                    } else if text == "CONFIG GET" {
                        if state.malformed_config {
                            state.malformed_config = false;
                            MclValue::Unit
                        } else {
                            let mut config:toml::Table=toml::from_str("sandbox='read_only'\n[compaction]\nthreshold=0.8\nkeep_messages=2\n").unwrap();
                            let initialization=state.initialization.clone().unwrap_or_else(||toml::from_str::<Value>(include_str!("../../../../resources/agent-drivers/margatroid/assistant/dev/setting.toml")).unwrap()["initialization"].clone());
                            config.insert("initialization".into(),toml::Value::try_from(initialization).unwrap());
                            MclValue::Config(config)
                        }
                    } else if text=="EFFECT model_set ?"{MclValue::Unit
                    } else if text == "GET session.conversation" {
                        MclValue::Array(MessageArray::Message(state.conversation.clone()))
                    } else if text == "EFFECT block_snapshot ?" {
                        assert_eq!(request.instruction.arguments, vec![json!("session")]);
                        let saved = state.conversation.clone();
                        state.snapshots.push(saved);
                        MclValue::Unit
                    } else if text == "INJECT ? TO msg.compact_context" {
                        state.compact_prefixes.push(request.instruction.arguments[0].as_array().unwrap().clone());
                        MclValue::Unit
                    } else if text == "INJECT ? TO session.conversation" {
                        state.conversation = request.instruction.arguments[0].as_array().unwrap().clone();
                        MclValue::Unit
                    } else if text == "GET entry.pending[0]" {
                        MclValue::Array(MessageArray::Message(state.pending.front().cloned().into_iter().collect()))
                    } else if text == "INJECT [] TO entry.pending[0,1]" {
                        state.pending.pop_front();
                        MclValue::Unit
                    } else if text == "INJECT ? TO entry.pending[-1]" {
                        state.pending.extend(request.instruction.arguments[0].as_array().unwrap().iter().cloned());
                        MclValue::Unit
                    } else if text == "EFFECT history_append ?" {
                        let mut recorded = Vec::new();
                        for mut message in request.instruction.arguments[0].as_array().unwrap().iter().cloned() {
                            if message.get("sequence").is_none() {
                                message["sequence"] = json!(state.history.len() + 1);
                                state.history.push(message.clone());
                            }
                            recorded.push(message);
                        }
                        MclValue::Array(MessageArray::Message(recorded))
                    } else if text.starts_with("EFFECT inference ") && std::mem::take(&mut state.inference_error) {
                        MclValue::Inference{message:json!({"type":"error","message":"provider connection refused","request_id":request.id,"tag":request.instruction.arguments[1]}),stop_reason:"error".into()}
                    } else if text.starts_with("EFFECT inference ") {
                        let mut message=state.inference_responses.pop_front().unwrap_or_else(||json!({"type":"assistant", "content":"done", "stop_reason":"completed"}));
                        message["tag"] = request.instruction.arguments[1].clone();
                        let stop_reason=if message["type"]=="error"{"error"}else{"completed"}.into();
                        MclValue::Inference {message,stop_reason}
                    } else if text == "EFFECT start_turn" {
                        state.working = true;
                        MclValue::Turn("driver-error-turn".into())
                    } else if text == "EFFECT finish_turn" {
                        state.working = false;
                        state.finished += 1;
                        MclValue::Unit
                    } else {
                        MclValue::Unit
                    };
                    drop(state);
                    if text == "EFFECT ready" && !failed {
                        world.driver_ready(&DriverLuaVmInstance {owner:match &request.source {mcl_core::MclSource::Entity{entity,..}=>*entity,_=>panic!("expected entity source")}, start_id:request.source.instance().unwrap().to_owned()}).unwrap();
                    }
                    if let Some(reply) = request.reply.lock().unwrap().take() {
                        let _ = reply.send(Ok(result));
                    }
                }
            })
            .on::<MclCommand>(),
        );
        let exits = Arc::new(Mutex::new(Vec::new()));
        let records = exits.clone();
        app.add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(move |world: &mut World| {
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
            app,
            _root: root,
            owner,
            workspace,
            commands,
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
                "function configure()return {{timeout_ms=0}}end\nfunction execute()\n{source}\nend"
            )
        };
        self.app.world().send_event(StartDriverLuaVm {
            owner:self.owner, workspace:self.workspace,
            program:LuaProgram {source, origin:PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../resources/agent-drivers/margatroid/assistant/dev/shipped-driver.lua"), },
            environment:LuaEnvironment {globals:BTreeMap::from([("execution_context".into(), LuaBinding::Value(LuaValue::from_json(json!({"workspace":{"address":"/unit"},"agent_info":{"address":"/unit/parent"},"arguments":arguments,"resource_dir":"/tmp"})).unwrap()))]), modules:BTreeMap::new()},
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
    fn wake(&mut self, instance: &DriverLuaVmInstance) {
        self.commands
            .lock()
            .unwrap()
            .pending
            .push_back(json!({"type":"user", "content":"next message"}));
        self.app.world().driver_wake(instance).unwrap();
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
async fn shipped_drivers_stop_at_each_mcl_failure_and_host_logs_once() {
    for source in [ASSISTANT] {
        for stage in [
            "GET entry.pending[0]",
            "INJECT [] TO entry.pending[0,1]",
            "EFFECT history_append ?",
            "INJECT ? TO session.conversation[-1]",
            "EFFECT start_turn",
            "CONFIG GET",
            "EFFECT inference (msg.instructions, session.conversation) ? ?",
            "INJECT ? TO entry.pending[-1]",
            "EFFECT finish_turn",
        ] {
            let mut fixture = Fixture::new();
            let instance = fixture.start(source).await.unwrap();
            fixture.settle().await;
            {
                let mut state = fixture.commands.lock().unwrap();
                state.fail = Some(stage.into());
                if stage == "CONFIG GET" {
                    state.inference_responses.push_back(json!({"type":"assistant","content":"done","stop_reason":"completed","usage":{"input_tokens":1,"output_tokens":1}}));
                }
            }
            fixture.wake(&instance);
            let exits = fixture.exits.clone();
            fixture
                .drive(|| (!exits.lock().unwrap().is_empty()).then_some(()))
                .await;
            assert!(fixture.exits.lock().unwrap()[0].result.is_err());
            assert!(fixture.commands.lock().unwrap().fail.is_none());
            assert!(
                !fixture
                    .commands
                    .lock()
                    .unwrap()
                    .history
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
            assert_eq!(logs.len(), 1);
            assert!(
                logs[0]
                    .record
                    .raw_error
                    .as_deref()
                    .unwrap()
                    .contains(&format!("injected {stage}"))
            );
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
        fixture.wake(&instance);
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
                .history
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
async fn initialization_mcl_error_exits_through_host_without_ready() {
    for source in [ASSISTANT] {
        let mut fixture = Fixture::new();
        fixture.commands.lock().unwrap().fail = Some("CONFIG GET".into());
        let failure = fixture.start(source).await.unwrap_err();
        assert!(failure.to_string().contains("injected CONFIG GET"));
        assert!(
            !fixture
                .commands
                .lock()
                .unwrap()
                .calls
                .iter()
                .any(|call| call == "EFFECT ready")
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
                .contains("injected CONFIG GET")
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
                state.conversation = original.clone();
                if fail_snapshot {
                    state.fail = Some("EFFECT block_snapshot ?".into());
                }
            }
            let prefix = source.split("\n    initialize()\n").next().unwrap();
            let program = format!(
                r#"{prefix}
local before = #command("GET session.conversation").Array.Message
assert(maybe_compact({{}}) == false)
local needed = maybe_compact({{usage = {{input_tokens = {tokens}, output_tokens = 0}}}})
assert(type(needed) == "boolean")
assert(needed == ({tokens} >= 4096 * 0.8))
assert(#command("GET session.conversation").Array.Message == before)
if needed then
    local result = compact()
    assert(result.type == "assistant" and result.content == "done")
    assert(#command("GET session.conversation").Array.Message == before)
    process_compaction(result)
end
local marker = {{type = "user", content = "probe-ok"}}
command("EFFECT history_append ?", {{{{marker}}}})
command("EFFECT ready")
margatroid:wait(agent.address)
end
"#
            );
            let started = fixture.start(&program).await;
            if fail_snapshot {
                assert!(
                    started
                        .unwrap_err()
                        .to_string()
                        .contains("injected EFFECT block_snapshot")
                );
                {
                    let state = fixture.commands.lock().unwrap();
                    assert_eq!(state.conversation, original);
                    assert!(
                        !state
                            .calls
                            .iter()
                            .any(|c| c == "INJECT soul TO msg.instructions")
                    );
                    assert!(
                        !state
                            .calls
                            .iter()
                            .any(|call| call == "INJECT ? TO session.conversation")
                    );
                }
                fixture.close(None).await;
                continue;
            }
            let instance = started.unwrap();
            {
                let state = fixture.commands.lock().unwrap();
                let expected = if fail_snapshot {
                    "probe-failed"
                } else {
                    "probe-ok"
                };
                assert_eq!(state.history.last().unwrap()["content"], expected);
                if tokens == 0 || fail_snapshot {
                    assert_eq!(state.conversation, original);
                    assert!(state.snapshots.is_empty());
                    assert!(
                        !state
                            .calls
                            .iter()
                            .any(|c| c == "INJECT ? TO session.conversation")
                    );
                } else {
                    assert!(
                        state
                            .history
                            .iter()
                            .any(|message| message["type"] == "assistant"
                                && message["content"] == "done")
                    );
                    assert_eq!(state.snapshots, vec![original.clone()]);
                    assert_eq!(inference_phases(&state), vec![Some("compact".into())]);
                    assert_eq!(state.conversation.len(), 3);
                    assert_eq!(
                        state.conversation[0]["content"],
                        "Conversation checkpoint:\ndone"
                    );
                    assert_eq!(state.conversation[1..], original[2..]);
                    let snap = state
                        .calls
                        .iter()
                        .position(|c| c == "EFFECT block_snapshot ?")
                        .unwrap();
                    let replace = state
                        .calls
                        .iter()
                        .position(|c| c == "INJECT ? TO session.conversation")
                        .unwrap();
                    let refresh_compact = state
                        .calls
                        .iter()
                        .position(|c| c == "INJECT compact TO msg.compact_prompt")
                        .unwrap();
                    let inference = state
                        .calls
                        .iter()
                        .position(|c| c.starts_with("EFFECT inference "))
                        .unwrap();
                    let refresh_soul = state
                        .calls
                        .iter()
                        .position(|c| c == "INJECT soul TO msg.instructions")
                        .unwrap();
                    assert!(refresh_compact < inference);
                    assert!(snap < replace && replace < refresh_soul);
                }
            }
            fixture.close(Some(instance)).await;
        }
    }
}

fn compaction_functions(source: &str) -> String {
    let prefix = source.split("\n    initialize()\n").next().unwrap();
    let handlers = source
        .split("    local function finish_turn()")
        .nth(1)
        .unwrap()
        .split("    local function inject_context(message)")
        .next()
        .unwrap();
    format!("{prefix}\n    local function finish_turn(){handlers}")
}

#[tokio::test]
async fn compact_returns_error_or_compact_without_history_or_context_updates_until_caller_records_it()
 {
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
            state.conversation = original.clone();
            state.inference_error = true;
        }
        let prefix = compaction_functions(source);
        let program = format!(
            r#"{prefix}
local failed=compact()
assert(failed.type=="error" and failed.message=="provider connection refused")
assert(#command("GET session.conversation").Array.Message==4)
process_compaction(failed)
assert(#command("GET session.conversation").Array.Message==4)
command("EFFECT ready")
margatroid:wait(agent.address)
end
"#
        );
        let instance = fixture.start(&program).await.unwrap();
        {
            let state = fixture.commands.lock().unwrap();
            assert_eq!(state.conversation, original);
            assert!(state.snapshots.is_empty());
            assert_eq!(state.history.len(), 3);
            assert_eq!(state.history[0]["type"], "tag");
            assert_eq!(state.history[1]["type"], "error");
            assert_eq!(
                state.history[2]["tag"],
                json!({"token":state.history[0]["tag"]["token"],"failed":{}})
            );
            assert_eq!(state.history[1]["message"], "provider connection refused");
            assert!(
                !state
                    .calls
                    .iter()
                    .any(|c| c == "INJECT soul TO msg.instructions")
            );
            let refresh = state
                .calls
                .iter()
                .position(|c| c == "INJECT compact TO msg.compact_prompt")
                .unwrap();
            let inference = state
                .calls
                .iter()
                .position(|c| c.starts_with("EFFECT inference "))
                .unwrap();
            assert!(refresh < inference);
            assert!(
                !state
                    .calls
                    .iter()
                    .any(|call| call == "INJECT ? TO session.conversation")
            );
        }
        fixture.close(Some(instance)).await;
    }
}

#[tokio::test]
async fn manual_compaction_without_earlier_context_returns_and_records_error_without_inference() {
    for source in [ASSISTANT] {
        let mut fixture = Fixture::new();
        let prefix = compaction_functions(source);
        let program = format!(
            r#"{prefix}
local result=compact()
assert(result.type=="error" and result.message=="No earlier context to compact")
process_compaction(result)
command("EFFECT ready")
margatroid:wait(agent.address)
end
"#
        );
        let instance = fixture.start(&program).await.unwrap();
        {
            let state = fixture.commands.lock().unwrap();
            assert_eq!(state.history.len(), 3);
            assert_eq!(state.history[0]["type"], "tag");
            assert_eq!(state.history[1]["type"], "error");
            assert_eq!(
                state.history[2]["tag"],
                json!({"token":state.history[0]["tag"]["token"],"failed":{}})
            );
            assert!(state.conversation.is_empty());
            assert!(state.snapshots.is_empty());
            assert!(
                !state
                    .calls
                    .iter()
                    .any(|call| call.starts_with("EFFECT inference"))
            );
        }
        fixture.close(Some(instance)).await;
    }
}

#[tokio::test]
async fn configured_initialization_runs_defaults_before_custom_and_stops_on_custom_error() {
    for source in [ASSISTANT] {
        for fail_custom in [false, true] {
            let mut fixture = Fixture::new();
            {
                let mut state = fixture.commands.lock().unwrap();
                state.initialization = Some(
                    json!({"default":[{"command":"CREATE TEMP BLOCK defaults (messages)","arguments":[]},{"command":"INJECT [] TO defaults.messages","arguments":[]}],"custom":[{"command":"CREATE TEMP BLOCK custom (messages)","arguments":[]},{"command":"INJECT [] TO custom.messages","arguments":[]}]}),
                );
                if fail_custom {
                    state.fail = Some("CREATE TEMP BLOCK custom (messages)".into());
                }
            }
            let started = fixture.start(source).await;
            if fail_custom {
                assert!(
                    started
                        .as_ref()
                        .unwrap_err()
                        .to_string()
                        .contains("injected CREATE TEMP BLOCK custom")
                );
            } else {
                assert!(started.is_ok());
            }
            {
                let state = fixture.commands.lock().unwrap();
                let find = |text: &str| state.calls.iter().position(|command| command == text);
                assert!(
                    find("CREATE TEMP BLOCK defaults (messages)").unwrap()
                        < find("INJECT [] TO defaults.messages").unwrap()
                );
                assert!(
                    find("INJECT [] TO defaults.messages").unwrap()
                        < find("CREATE TEMP BLOCK custom (messages)").unwrap()
                );
                if fail_custom {
                    assert!(find("INJECT [] TO custom.messages").is_none());
                    assert!(find("EFFECT ready").is_none());
                } else {
                    assert!(
                        find("CREATE TEMP BLOCK custom (messages)").unwrap()
                            < find("INJECT [] TO custom.messages").unwrap()
                    );
                    assert!(
                        find("INJECT [] TO custom.messages").unwrap()
                            < find("EFFECT ready").unwrap()
                    );
                }
            }
            fixture.close(started.ok()).await;
        }
    }
}

fn oversized_error() -> Value {
    json!({"type":"error","code":"RequestBodyTooLarge","message":"HTTP 413 Payload Too Large; message=Failed to buffer the request body: length limit exceeded","details":{"http_status":413,"request_id":"upstream-size-error"}})
}
fn completed_summary(content: &str) -> Value {
    json!({"type":"assistant","content":content,"stop_reason":"completed"})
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
        json!({"type":"assistant","content":"latest answer"}),
    ];
    {
        let mut state = fixture.commands.lock().unwrap();
        state.conversation = original.clone();
        state.inference_responses = VecDeque::from([
            oversized_error(),
            completed_summary("checkpoint"),
            completed_summary("resumed"),
        ]);
    }
    fixture.wake(&instance);
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.compact_prefixes, vec![original[..4].to_vec()]);
        assert_eq!(state.snapshots, vec![original.clone()]);
        assert_eq!(state.inference_tags[0], state.inference_tags[2]);
        assert_ne!(state.inference_tags[0], state.inference_tags[1]);
        assert_eq!(
            inference_phases(&state),
            vec![
                Some("inference".into()),
                Some("compact".into()),
                Some("retry".into())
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
        assert_eq!(
            state.conversation[0],
            json!({"type":"user","content":"Conversation checkpoint:\ncheckpoint"})
        );
        assert_eq!(&state.conversation[1..], &original[4..]);
        assert_eq!(
            state
                .history
                .iter()
                .filter(
                    |message| message["type"] == "assistant" && message["content"] == "checkpoint"
                )
                .count(),
            1
        );
        assert!(
            state
                .history
                .iter()
                .any(|message| message["content"] == "resumed")
        );
        assert!(
            state
                .history
                .iter()
                .any(|message| message["code"] == "RequestBodyTooLarge")
        );
        assert!(!state.working);
        let snapshot = state
            .calls
            .iter()
            .position(|call| call == "EFFECT block_snapshot ?")
            .unwrap();
        let replace = state
            .calls
            .iter()
            .position(|call| call == "INJECT ? TO session.conversation")
            .unwrap();
        let retry = state
            .calls
            .iter()
            .rposition(|call| {
                call == "EFFECT inference (msg.instructions, session.conversation) ? ?"
            })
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
        json!({"type":"assistant","content":"partial summary","stop_reason":"length"}),
    ] {
        let mut fixture = Fixture::new();
        let instance = fixture.start(ASSISTANT).await.unwrap();
        fixture.settle().await;
        let original = vec![
            json!({"type":"user","content":"earlier question"}),
            json!({"type":"assistant","content":"earlier answer"}),
            json!({"type":"user","content":"recent question"}),
            json!({"type":"assistant","content":"recent answer"}),
        ];
        {
            let mut state = fixture.commands.lock().unwrap();
            state.conversation = original.clone();
            state.pending.push_back(oversized_error());
            state.inference_responses.push_back(summary.clone());
            state.working = true;
        }
        fixture.app.world().driver_wake(&instance).unwrap();
        let commands = fixture.commands.clone();
        fixture
            .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
            .await;
        {
            let state = fixture.commands.lock().unwrap();
            assert_eq!(state.conversation, original);
            assert!(state.snapshots.is_empty());
            assert_eq!(state.compact_prefixes, vec![original[..2].to_vec()]);
            assert_eq!(inference_phases(&state), vec![Some("compact".into())]);
            let failures = failed_markers(&state);
            assert_eq!(failures.len(), 2);
            assert_eq!(
                failures[0]["tag"]["token"],
                state.inference_tags[0].as_ref().unwrap()["token"]
            );
            assert_ne!(failures[0]["tag"]["token"], failures[1]["tag"]["token"]);
            assert!(state.inference_responses.is_empty());
            assert!(!state.working);
            assert!(
                state
                    .history
                    .iter()
                    .any(|message| message["code"] == "RequestBodyTooLarge")
            );
            if summary["code"] == "ResponseStatus" {
                assert!(
                    state
                        .history
                        .iter()
                        .any(|message| message["message"] == "summary provider failed")
                );
            }
        }
        fixture.settle().await;
        assert_eq!(
            inference_phases(&fixture.commands.lock().unwrap()),
            vec![Some("compact".into())]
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
async fn oversized_body_without_earlier_context_finishes_without_inference_or_replacement() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    fixture.settle().await;
    let original = vec![json!({"type":"user","content":"only current request"})];
    {
        let mut state = fixture.commands.lock().unwrap();
        state.conversation = original.clone();
        state.pending.push_back(oversized_error());
        state.working = true;
    }
    fixture.app.world().driver_wake(&instance).unwrap();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.conversation, original);
        assert!(state.snapshots.is_empty());
        assert!(state.compact_prefixes.is_empty());
        assert!(state.inference_tags.is_empty());
        assert!(!state.working);
        assert_eq!(state.history.len(), 5);
        assert_eq!(state.history[2]["message"], "No earlier context to compact");
        assert_eq!(failed_markers(&state).len(), 2);
        assert_eq!(
            state.history[3]["tag"]["token"],
            state.history[1]["tag"]["token"]
        );
        assert!(state.history[4]["tag"]["failed"].is_object());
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
            json!({"type":"user","content":"recent"}),
        ];
        {
            let mut state = fixture.commands.lock().unwrap();
            state.conversation = original.clone();
            state
                .pending
                .push_back(json!({"type":"error","code":code,"message":"upstream error"}));
            state.working = true;
        }
        fixture.app.world().driver_wake(&instance).unwrap();
        let commands = fixture.commands.clone();
        fixture
            .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
            .await;
        {
            let state = fixture.commands.lock().unwrap();
            assert_eq!(state.conversation, original);
            assert!(state.compact_prefixes.is_empty());
            assert!(state.inference_tags.is_empty());
            assert!(state.snapshots.is_empty());
            assert!(!state.working);
            assert_eq!(state.history.len(), 2);
            assert_eq!(state.history[0]["code"], code);
            assert_eq!(failed_markers(&state).len(), 1);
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
        json!({"type":"assistant","content":"latest answer"}),
    ];
    let summary = "a usable summary ".repeat(100);
    {
        let mut state = fixture.commands.lock().unwrap();
        state.conversation = original.clone();
        state.pending.push_back(oversized_error());
        state.inference_responses =
            VecDeque::from([completed_summary(&summary), completed_summary("resumed")]);
        state.working = true;
    }
    fixture.app.world().driver_wake(&instance).unwrap();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.compact_prefixes, vec![original[..2].to_vec()]);
        assert_eq!(state.snapshots, vec![original.clone()]);
        assert_eq!(
            inference_phases(&state),
            vec![Some("compact".into()), Some("retry".into())]
        );
        assert_eq!(
            state.conversation[0]["content"],
            format!("Conversation checkpoint:\n{summary}")
        );
        assert_eq!(&state.conversation[1..], &original[2..]);
    }
    fixture.close(Some(instance)).await;
}

#[tokio::test]
async fn child_reports_only_current_assistant_branch_and_not_injected_history() {
    let mut fixture = Fixture::new();
    fixture.commands.lock().unwrap().pending.push_back(
        json!({"type":"inject","messages":[{"type":"assistant","content":"historical assistant"}]}),
    );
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
                    .history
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
async fn child_error_branch_records_and_forwards_each_error_once() {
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
                .history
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

fn failed_markers(state: &Commands) -> Vec<&Value> {
    state
        .history
        .iter()
        .filter(|message| message["type"] == "tag" && message["tag"].get("failed").is_some())
        .collect()
}

fn retry_markers(state: &Commands) -> Vec<&Value> {
    state
        .history
        .iter()
        .filter(|message| message["type"] == "tag" && message["tag"].get("retry").is_some())
        .collect()
}

#[tokio::test]
async fn transient_failures_wait_five_seconds_and_queue_success_with_the_original_tag() {
    let mut fixture = Fixture::new();
    let instance = fixture.start(ASSISTANT).await.unwrap();
    fixture.settle().await;
    let original_tag = json!({"token":"persistent-retry-group","custom":{"opaque":[1,true]}});
    {
        let mut state = fixture.commands.lock().unwrap();
        let mut failure = retry_error("Timeout", Value::Null, "original");
        failure["tag"] = original_tag.clone();
        state.pending.push_back(failure);
        state.working = true;
        state.inference_responses = VecDeque::from([
            retry_error("RequestFailed", Value::Null, "retry-one"),
            completed_summary("resumed after retry"),
        ]);
    }
    let started = Instant::now();
    fixture.app.world().driver_wake(&instance).unwrap();
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(
            state.inference_tags,
            vec![Some(original_tag.clone()), Some(original_tag.clone())]
        );
        assert_eq!(state.inference_turns, vec![Value::Null, Value::Null]);
        assert_eq!(
            inference_phases(&state),
            vec![Some("retry".into()), Some("retry".into())]
        );
        assert!(state.inference_times[0].duration_since(started) >= Duration::from_secs(5));
        assert!(
            state.inference_times[1].duration_since(state.inference_times[0])
                >= Duration::from_secs(5)
        );
        let markers = retry_markers(&state);
        assert_eq!(markers.len(), 2);
        assert!(failed_markers(&state).is_empty());
        for (index, marker) in markers.iter().enumerate() {
            assert_eq!(marker["tag"]["token"], original_tag["token"]);
            assert_eq!(
                marker["tag"]["retry"],
                json!({"attempt":index + 1,"total":5,"delay_ms":5000})
            );
        }
        assert_eq!(
            state
                .history
                .iter()
                .filter(|message| message["type"] == "error")
                .count(),
            2
        );
        assert_eq!(
            state
                .history
                .iter()
                .filter(|message| message["content"] == "resumed after retry")
                .count(),
            1
        );
        assert!(state.pending.is_empty());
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
    fixture.wake(&instance);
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
        assert_eq!(retry_markers(&state).len(), 5);
        let failures = failed_markers(&state);
        assert_eq!(failures.len(), 1);
        assert_eq!(
            failures[0]["tag"],
            json!({"token":state.inference_tags[0].as_ref().unwrap()["token"],"failed":{}})
        );
        assert_eq!(state.history.last().unwrap(), failures[0]);
        assert_eq!(
            state
                .history
                .iter()
                .filter(|message| message["type"] == "error")
                .count(),
            6
        );
        assert!(!state.working);
        assert_eq!(state.finished, 1);
        assert!(state.pending.is_empty());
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
        cases.push(("ResponseStatus", json!({"http_status":status,"retryable":true}), true));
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
        cases.push(("ProviderError", json!({"provider_code":code,"retryable":true}), true));
    }
    cases.push((
        "ProviderError",
        json!({"retryable":true}),
        true,
    ));
    for status in [400, 401, 402, 403, 404, 413, 501] {
        cases.push(("ResponseStatus", json!({"http_status":status,"retryable":false}), false));
    }
    cases.extend([
        (
            "ResponseInvalid",
            json!({"provider_code":"invalid_request_error"}),
            false,
        ),
        ("ResponseInvalid", Value::Null, false),
        ("ResponseInvalid", json!({"retryable":true}), false),
        ("ProviderError", json!({"provider_code":"upstream_error","retryable":false}), false),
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
                state.pending.push_back({
                    let mut failure = retry_error(code, details.clone(), "classified-error");
                    failure["tag"] = json!({"token":"classified-group"});
                    failure
                });
                state.working = true;
            }
            fixture.app.world().driver_wake(&instance).unwrap();
            let commands = fixture.commands.clone();
            fixture
                .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
                .await;
            {
                let state = fixture.commands.lock().unwrap();
                assert_eq!(
                    state.inference_tags.len(),
                    usize::from(expected_retry),
                    "{code}: {details}"
                );
                assert_eq!(
                    retry_markers(&state).len(),
                    usize::from(expected_retry),
                    "{code}: {details}"
                );
                assert_eq!(
                    state
                        .history
                        .iter()
                        .filter(|message| message["type"] == "error")
                        .count(),
                    1
                );
                let failures = failed_markers(&state);
                assert_eq!(failures.len(), usize::from(!expected_retry));
                if !expected_retry {
                    assert_eq!(
                        failures[0]["tag"],
                        json!({"token":"classified-group","failed":{}})
                    );
                    assert_eq!(state.history.last().unwrap(), failures[0]);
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
    fixture.wake(&instance);
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (commands.lock().unwrap().finished == 1).then_some(()))
        .await;
    {
        let state = fixture.commands.lock().unwrap();
        assert_eq!(state.inference_tags.len(), 2);
        assert_eq!(retry_markers(&state).len(), 1);
        let failures = failed_markers(&state);
        assert_eq!(failures.len(), 1);
        assert_eq!(
            failures[0]["tag"]["token"],
            state.inference_tags[0].as_ref().unwrap()["token"]
        );
        assert_eq!(state.history.last().unwrap(), failures[0]);
        assert_eq!(
            state
                .history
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
    fixture.wake(&instance);
    let commands = fixture.commands.clone();
    fixture
        .drive(|| (!retry_markers(&commands.lock().unwrap()).is_empty()).then_some(()))
        .await;
    fixture.settle().await;
    let stopped = Instant::now();
    fixture.close(Some(instance)).await;
    assert!(stopped.elapsed() < Duration::from_secs(5));
    let state = commands.lock().unwrap();
    assert_eq!(state.inference_tags.len(), 1);
    assert_eq!(retry_markers(&state).len(), 1);
    assert_eq!(state.finished, 0);
}
