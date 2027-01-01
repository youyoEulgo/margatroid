#[path = "../../tests/fixture.rs"]
mod process_fixture;
use address::WorldAddressExt;
#[path = "../../../test_runtime.rs"]
mod test_runtime;
use execution_core::{
    ExecutionGateway, ExecutionSource, HostAction, HostCall, HostOutput, MessageAction,
    MessageFailure, Reference,
};
use lua_runtime_core::*;
use lua_runtime_plugin::{InstalledRuntime, VmThreads};
use sekaio::{Entity, Schedule, World};
use sekaio_async_runtime_core::Reply;
use sekaio_runtime_core::WorldEventExt;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};
use test_runtime::TestApp;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug)]
struct HostRecord {
    source: Entity,
    instance: Option<String>,
    target: Entity,
    action: HostAction,
}

struct FixtureHostCall(Mutex<Option<HostCall>>);
impl sekaio::Event for FixtureHostCall {}

struct LookupWake {
    instance: DriverLuaVmInstance,
    reply: Reply<Option<Arc<Mutex<DriverWakeSlot>>>>,
}
impl sekaio::Event for LookupWake {}

fn lookup_wake(world: &mut World) {
    for request in world.event_reader::<LookupWake>() {
        let wake = world
            .get_component::<DriverLuaVm>(request.instance.owner)
            .filter(|vm| vm.instance == request.instance)
            .map(|vm| vm.wake.clone());
        let _ = request.reply.send(wake);
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    app: TestApp,
    owner: Entity,
    workspace: Entity,
    host_calls: Arc<Mutex<Vec<HostRecord>>>,
    exits: Arc<Mutex<Vec<DriverLuaVmExited>>>,
}

impl Fixture {
    fn new(config: LuaRuntimeConfig) -> Self {
        let mut pre = Schedule::new(sekaio_runtime_core::PreUpdate);
        pre.add_system(sekaio::system(lookup_wake).on::<LookupWake>());
        let mut update = Schedule::new(sekaio_runtime_core::Update);
        update.add_system(lua_runtime_plugin::stop_driver_lua_vm_system);
        update.add_system(lua_runtime_plugin::start_driver_lua_vm_system);
        update.add_system(lua_runtime_plugin::driver_lua_vm_exit_system);
        update.add_system(lua_runtime_plugin::lookup_driver_turn_system);
        let host_calls = Arc::new(Mutex::new(Vec::new()));
        let recorded = host_calls.clone();
        update.add_system(
            sekaio::system(move |world: &mut World| {
                for event in world.event_reader::<FixtureHostCall>() {
                    let call = event.0.lock().unwrap().take().unwrap();
                    let ExecutionSource::Entity {
                        entity,
                        address,
                        instance,
                    } = call.source
                    else {
                        panic!("runtime fixture requires an entity source");
                    };
                    assert_eq!(address, "/test/runtime");
                    let owner = world.entity_by_address("/test/runtime").unwrap();
                    assert_eq!((entity, call.target), (owner, owner));
                    recorded.lock().unwrap().push(HostRecord {
                        source: entity,
                        instance: instance.clone(),
                        target: call.target,
                        action: call.action.clone(),
                    });
                    let result = match call.action {
                        HostAction::Ready => {
                            world
                                .driver_ready(&DriverLuaVmInstance {
                                    owner: entity,
                                    start_id: instance.unwrap(),
                                })
                                .unwrap();
                            Ok(HostOutput::Value(json!(true)))
                        }
                        HostAction::Materialize(rows) => Ok(HostOutput::Value(json!(rows))),
                        HostAction::BlockTransaction(ref ops)
                            if matches!(
                                ops.as_slice(),
                                [execution_core::BlockOperation::Clear { .. }]
                            ) =>
                        {
                            Err(MessageFailure::new("MissingBlock", "not found"))
                        }
                        HostAction::BlockTransaction(_)
                        | HostAction::Create { .. }
                        | HostAction::Snapshot { .. }
                        | HostAction::Snapshots
                        | HostAction::Restore { .. }
                        | HostAction::SetSyncPayload(_)
                        | HostAction::Notify(_) => Ok(HostOutput::Value(json!(null))),
                        HostAction::ConfigSet { .. } | HostAction::ConfigReset { .. } => {
                            Ok(HostOutput::Value(json!(true)))
                        }
                        HostAction::ConfigGet => Ok(HostOutput::Value(json!({"value":42}))),
                        HostAction::Clear { .. } => {
                            Err(MessageFailure::new("MissingBlock", "not found"))
                        }
                        action => panic!("unexpected host action: {action:?}"),
                    };
                    let _ = call.reply.send(result);
                }
            })
            .on::<FixtureHostCall>(),
        );
        let exits = Arc::new(Mutex::new(Vec::new()));
        let recorded = exits.clone();
        update.add_system(
            sekaio::system(move |world: &mut World| {
                recorded.lock().unwrap().extend(
                    world
                        .event_reader::<DriverLuaVmExited>()
                        .into_iter()
                        .cloned(),
                );
            })
            .on::<DriverLuaVmExited>(),
        );
        let mut app = TestApp::new(vec![pre, update]);
        app.world_mut().insert_resource(VmThreads::default());
        app.world_mut()
            .insert_resource(InstalledRuntime::new(config).unwrap());
        let owner = app.world_mut().spawn();
        let address = app
            .world_mut()
            .register_address(owner, "/test/runtime")
            .unwrap();
        app.world_mut().insert_component(owner, address);
        let directory = tempfile::tempdir().unwrap();
        let storage = storage_core::open_storage(
            &directory.path().join("agent.sqlite"),
            &directory.path().join("settings.toml"),
            "",
        )
        .unwrap();
        app.world_mut().insert_component(owner, storage);
        let workspace = app.world_mut().spawn();
        app.world_mut().insert_component(
            workspace,
            workspace_core::Workspace::new(directory.path().to_owned(), {
                for kind in ["normal", "temporary", "archived"] {
                    std::fs::create_dir_all(directory.path().join("agents").join(kind)).unwrap();
                }
                workspace_core::WorkspaceDatabase::create(
                    directory.path().join("workspace.sqlite"),
                    workspace_core::WorkspaceMetadata {
                        address: "/test".into(),
                        alias: "test".into(),
                        project_root: directory.path().to_owned(),
                    },
                )
                .unwrap()
            }),
        );
        let events = app.world().event_sender();
        let host_events = events.clone();
        app.world_mut()
            .insert_resource(LuaServices::new(move |identity, method, _| {
                let events = events.clone();
                Box::pin(async move {
                    let invalid = |message: &str| {
                        LuaRuntimeError::new(LuaRuntimeErrorKind::InvalidRequest, message)
                    };
                    match method.as_str() {
                        "execution_finished" => Ok(json!({})),
                        "wait" => {
                            let (reply, rx) = Reply::channel();
                            events.send_event(LookupWake {
                                instance: DriverLuaVmInstance {
                                    owner: identity.source,
                                    start_id: identity.instance,
                                },
                                reply,
                            });
                            let slot = rx
                                .await
                                .ok()
                                .flatten()
                                .ok_or_else(|| invalid("VM unavailable"))?;
                            tokio::select! {
                                _ = identity.cancel.cancelled() => Err(invalid("wait cancelled")),
                                result = DriverWakeSlot::wait(slot) => {
                                    result?;
                                    Ok(serde_json::Value::Null)
                                }
                            }
                        }
                        _ => Err(invalid("unknown fixture service")),
                    }
                })
            }));
        let gateway = ExecutionGateway::new(move |call| {
            assert_eq!(call.target, owner);
            let MessageAction::Evaluate(expr) = call.action else {
                panic!("expected an expression");
            };
            let refs = expr.references();
            let [Reference::Block(block)] = refs.as_slice() else {
                panic!("expected one fixture block");
            };
            let result = match block.as_str() {
                "rejected" => Err(MessageFailure::new("EffectFailed", "business failure")),
                "cancelled" => Err(MessageFailure::new("Cancelled", "call cancelled")),
                "lost" => return,
                "ctx" => Ok(serde_json::from_value(
                    json!([{"type":"user","content":"after error"}]),
                )
                .unwrap()),
                _ => panic!("unexpected block: {block}"),
            };
            let _ = call.reply.send(result);
        })
        .with_host(move |call| {
            host_events.send_event(FixtureHostCall(Mutex::new(Some(call))));
        });
        app.world_mut().insert_resource(gateway);
        Self {
            _directory: directory,
            app,
            owner,
            workspace,
            host_calls,
            exits,
        }
    }

    fn environment(&self) -> LuaEnvironment {
        LuaEnvironment { globals: BTreeMap::from([("agent_info".into(), LuaBinding::Value(LuaValue::from_json(json!({"entity": {"index": self.owner.index(), "generation": self.owner.generation()}})).unwrap()))]), modules: BTreeMap::new() }
    }

    fn start_request(
        &mut self,
        source: &str,
        environment: LuaEnvironment,
    ) -> oneshot::Receiver<Result<DriverLuaVmInstance, LuaRuntimeError>> {
        let (sender, receiver) = oneshot::channel();
        self.app.world().send_event(StartDriverLuaVm {
            owner: self.owner,
            workspace: self.workspace,
            program: LuaProgram {
                source: format!("function configure() return {{api_version=1,timeout_ms=0}} end\nfunction execute()\n{source}\nend"),
                origin: "test-driver.lua".into(),
            },
            environment,
            reply: Arc::new(Mutex::new(Some(sender))),
        });
        receiver
    }

    async fn start(&mut self, source: &str) -> Result<DriverLuaVmInstance, LuaRuntimeError> {
        let environment = self.environment();
        let mut receiver = self.start_request(source, environment);
        drive(&mut self.app, &mut receiver).await
    }

    fn stop_request(
        &self,
        instance: DriverLuaVmInstance,
    ) -> oneshot::Receiver<Result<(), LuaRuntimeError>> {
        let (sender, receiver) = oneshot::channel();
        self.app.world().send_event(StopDriverLuaVm {
            instance,
            reply: Arc::new(Mutex::new(Some(sender))),
        });
        receiver
    }

    async fn stop(&mut self, instance: DriverLuaVmInstance) -> Result<(), LuaRuntimeError> {
        let mut receiver = self.stop_request(instance);
        drive(&mut self.app, &mut receiver).await
    }

    async fn close(mut self) {
        if let Some(vm) = self.app.world().get_component::<DriverLuaVm>(self.owner) {
            let mut reply = self.stop_request(vm.instance.clone());
            let _ = drive(&mut self.app, &mut reply).await;
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while self
            .app
            .world()
            .contains_component::<DriverLuaVm>(self.owner)
        {
            self.app.tick();
            assert!(Instant::now() < deadline, "VM thread did not finish");
            tokio::task::yield_now().await;
        }
    }
}

async fn drive<T>(app: &mut TestApp, receiver: &mut oneshot::Receiver<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        app.tick();
        match receiver.try_recv() {
            Ok(value) => return value,
            Err(oneshot::error::TryRecvError::Closed) => panic!("reply sender was lost"),
            Err(oneshot::error::TryRecvError::Empty) => (),
        }
        assert!(Instant::now() < deadline, "request did not settle");
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn draining_rejects_start_before_vm_execution() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    fixture.app.begin_drain();
    let error = fixture.start("error('must not run')").await.unwrap_err();
    assert_eq!(error.kind, LuaRuntimeErrorKind::Closed);
    assert!(
        !fixture
            .app
            .world()
            .contains_component::<DriverLuaVm>(fixture.owner)
    );
    assert!(fixture.exits.lock().unwrap().is_empty());
}

#[tokio::test]
async fn draining_still_joins_an_active_vm_before_stop_reply() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture
        .start("margatroid:current_agent():run(margatroid.execution.driver:ready()); while true do end")
        .await
        .unwrap();
    fixture.app.begin_drain();
    fixture.stop(instance).await.unwrap();
    assert!(
        !fixture
            .app
            .world()
            .contains_component::<DriverLuaVm>(fixture.owner)
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    while !fixture.app.try_join().unwrap() {
        assert!(Instant::now() < deadline, "VM supervisor did not drain");
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn starts_on_owned_thread_binds_source_and_stops_without_closing_workspace() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let threads = Arc::new(Mutex::new(Vec::new()));
    let mut environment = fixture.environment();
    environment.globals.insert(
        "record".into(),
        LuaBinding::Function(Arc::new(RecordThread(threads.clone()))),
    );
    let mut receiver = fixture.start_request("assert(io ~= nil and os ~= nil and package ~= nil); assert(load ~= nil and loadfile ~= nil and dofile ~= nil); record(); margatroid:current_agent():run(margatroid.execution.driver:ready()); margatroid:wait('/test/runtime')", environment);
    let instance = drive(&mut fixture.app, &mut receiver).await.unwrap();
    assert_ne!(threads.lock().unwrap()[0], std::thread::current().id());
    let host_calls = fixture.host_calls.lock().unwrap().clone();
    assert_eq!(host_calls[0].source, fixture.owner);
    assert_eq!(host_calls[0].target, fixture.owner);
    assert_eq!(
        host_calls[0].instance.as_deref(),
        Some(instance.start_id.as_str())
    );
    assert!(matches!(host_calls[0].action, HostAction::Ready));
    fixture.stop(instance).await.unwrap();
    assert!(
        fixture
            .app
            .world()
            .get_component::<DriverLuaVm>(fixture.owner)
            .is_none()
    );
    assert!(fixture.app.world().is_alive(fixture.workspace));
    assert!(
        fixture
            .app
            .world()
            .get_component::<workspace_core::Workspace>(fixture.workspace)
            .unwrap()
            .database
            .is_open()
    );
    fixture.close().await;
}

struct RecordThread(Arc<Mutex<Vec<ThreadId>>>);
impl LuaHostFunction for RecordThread {
    fn call(&self, _: Vec<LuaValue>, _: CancellationToken) -> HostFuture {
        let threads = self.0.clone();
        Box::pin(async move {
            threads.lock().unwrap().push(std::thread::current().id());
            Ok(LuaValue::Nil)
        })
    }
}

#[tokio::test]
async fn startup_timeout_cancels_and_waits_for_vm_cleanup() {
    let mut fixture = Fixture::new(LuaRuntimeConfig {
        startup_timeout: Some(Duration::from_millis(20)),
        ..LuaRuntimeConfig::default()
    });
    let error = fixture
        .start("margatroid:wait('/test/runtime')")
        .await
        .unwrap_err();
    assert_eq!(error.kind, LuaRuntimeErrorKind::StartupTimeout);
    assert!(
        fixture
            .app
            .world()
            .get_component::<DriverLuaVm>(fixture.owner)
            .is_none()
    );
    fixture.close().await;
}

#[tokio::test]
async fn compile_error_early_exit_and_host_panic_settle_start_after_cleanup() {
    for source in ["this is not Lua", "error('boot failed')", "explode()"] {
        let mut fixture = Fixture::new(LuaRuntimeConfig::default());
        let mut environment = fixture.environment();
        environment
            .globals
            .insert("explode".into(), LuaBinding::Function(Arc::new(PanicHost)));
        let mut receiver = fixture.start_request(source, environment);
        let error = drive(&mut fixture.app, &mut receiver).await.unwrap_err();
        assert!(
            matches!(
                error.kind,
                LuaRuntimeErrorKind::CompileFailed | LuaRuntimeErrorKind::ExecutionFailed
            ),
            "{error}"
        );
        assert!(
            fixture
                .app
                .world()
                .get_component::<DriverLuaVm>(fixture.owner)
                .is_none()
        );
        let instance = fixture
            .start("margatroid:current_agent():run(margatroid.execution.driver:ready()); margatroid:wait('/test/runtime')")
            .await
            .unwrap();
        fixture.stop(instance).await.unwrap();
        fixture.close().await;
    }
}

struct PanicHost;
impl LuaHostFunction for PanicHost {
    fn call(&self, _: Vec<LuaValue>, _: CancellationToken) -> HostFuture {
        Box::pin(async {
            panic!("host panic");
        })
    }
}

#[tokio::test]
async fn old_instances_cannot_ready_wake_or_stop_a_restarted_vm() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let old = fixture
        .start("margatroid:current_agent():run(margatroid.execution.driver:ready()); margatroid:wait('/test/runtime')")
        .await
        .unwrap();
    fixture.stop(old.clone()).await.unwrap();
    let current = fixture
        .start("margatroid:current_agent():run(margatroid.execution.driver:ready()); margatroid:wait('/test/runtime')")
        .await
        .unwrap();
    assert_ne!(old.start_id, current.start_id);
    assert_eq!(
        fixture.app.world().driver_ready(&old).unwrap_err().kind,
        LuaRuntimeErrorKind::InstanceMismatch
    );
    assert_eq!(
        fixture.app.world().driver_wake(&old).unwrap_err().kind,
        LuaRuntimeErrorKind::InstanceMismatch
    );
    assert_eq!(
        fixture.stop(old).await.unwrap_err().kind,
        LuaRuntimeErrorKind::InstanceMismatch
    );
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<DriverLuaVm>(fixture.owner)
            .unwrap()
            .instance,
        current
    );
    fixture.stop(current).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn duplicate_stop_consumes_original_ended_receiver_only_once() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture
        .start("margatroid:current_agent():run(margatroid.execution.driver:ready()); margatroid:wait('/test/runtime')")
        .await
        .unwrap();
    let mut first = fixture.stop_request(instance.clone());
    let mut duplicate = fixture.stop_request(instance);
    assert_eq!(
        drive(&mut fixture.app, &mut duplicate)
            .await
            .unwrap_err()
            .kind,
        LuaRuntimeErrorKind::StopAlreadyWaiting
    );
    drive(&mut fixture.app, &mut first).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn natural_exit_releases_owned_vm_thread_without_stop_request() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let mut reply = fixture.start_request("return", fixture.environment());
    drive(&mut fixture.app, &mut reply).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while fixture
        .app
        .world()
        .contains_component::<DriverLuaVm>(fixture.owner)
    {
        fixture.app.tick();
        tokio::task::yield_now().await;
        assert!(Instant::now() < deadline);
    }
    fixture.close().await;
}

#[tokio::test]
async fn source_and_environment_validation_leave_no_vm_installed() {
    let mut fixture = Fixture::new(LuaRuntimeConfig {
        max_source_bytes: 4,
        ..LuaRuntimeConfig::default()
    });
    assert_eq!(
        fixture.start("12345").await.unwrap_err().kind,
        LuaRuntimeErrorKind::SourceTooLarge
    );
    assert!(
        fixture
            .app
            .world()
            .get_component::<DriverLuaVm>(fixture.owner)
            .is_none()
    );
    fixture.close().await;
    for name in ["", "mcl", "wait", "require", "margatroid", "bad\nname"] {
        let mut fixture = Fixture::new(LuaRuntimeConfig::default());
        let environment = LuaEnvironment {
            globals: BTreeMap::from([(name.into(), LuaBinding::Value(LuaValue::Nil))]),
            modules: BTreeMap::new(),
        };
        let mut receiver = fixture.start_request("return", environment);
        assert_eq!(
            drive(&mut fixture.app, &mut receiver)
                .await
                .unwrap_err()
                .kind,
            LuaRuntimeErrorKind::EnvironmentFailed
        );
        assert!(
            fixture
                .app
                .world()
                .get_component::<DriverLuaVm>(fixture.owner)
                .is_none()
        );
        fixture.close().await;
    }
}

#[tokio::test]
async fn standalone_vm_does_not_require_or_replace_workspace_execution_components() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let tasks = tool_core::ToolTasks::new();
    fixture
        .app
        .world_mut()
        .insert_component(fixture.owner, tasks.clone());
    let instance = fixture
        .start("margatroid:current_agent():run(margatroid.execution.driver:ready()); margatroid:wait('/test/runtime')")
        .await
        .unwrap();
    fixture.stop(instance).await.unwrap();
    assert!(
        fixture
            .app
            .world()
            .get_component::<tool_core::ToolTasks>(fixture.owner)
            .unwrap()
            .update_context()
            .same_collection(&tasks.update_context())
    );
    fixture.close().await;
}

struct Bridge(Arc<Mutex<Vec<Vec<LuaValue>>>>);
impl LuaHostFunction for Bridge {
    fn call(&self, arguments: Vec<LuaValue>, _: CancellationToken) -> HostFuture {
        let calls = self.0.clone();
        Box::pin(async move {
            if arguments.is_empty() {
                return LuaValue::from_json(
                    json!({"array": [], "object": {}, "nested": [[]], "nulls": [null, {"value": null}]}),
                );
            }
            calls.lock().unwrap().push(arguments);
            Ok(LuaValue::Nil)
        })
    }
}

#[tokio::test]
async fn host_bridge_preserves_empty_arrays_nulls_and_rejects_mixed_sparse_cyclic_tables() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut environment = fixture.environment();
    environment.globals.insert(
        "bridge".into(),
        LuaBinding::Function(Arc::new(Bridge(calls.clone()))),
    );
    let mut receiver = fixture.start_request("local value = bridge(); bridge(value); assert(not pcall(bridge, {[1]=true,x=true})); assert(not pcall(bridge, {[2]=true})); local cycle = {}; cycle.self=cycle; assert(not pcall(bridge, cycle)); margatroid:current_agent():run(margatroid.execution.driver:ready()); margatroid:wait('/test/runtime')", environment);
    let instance = drive(&mut fixture.app, &mut receiver).await.unwrap();
    let values = calls.lock().unwrap().clone();
    assert_eq!(values.len(), 1);
    assert_eq!(
        values[0][0].to_json().unwrap(),
        json!({"array": [], "object": {}, "nested": [[]], "nulls": [null, {"value": null}]})
    );
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn sync_payload_notifications_and_snapshot_arguments() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture
        .start(
            r#"
        local agent,exc=margatroid:current_agent(),margatroid.execution
        local a,b,s=exc.driver,exc.block,exc.snapshot
        for _, invalid in ipairs({
            function() a:set_sync_payload() end,
            function() a:set_sync_payload(42) end,
            function() a:notify({1,2}) end,
            function() b:create('ctx', {}) end,
            function() b:create({'a', 1}) end,
            function() b:create({[1]='a', [3]='c'}) end,
            function() b:create({'a', extra='b'}) end,
            function() s:list('ctx') end,
            function() s:restore('ctx', 1) end,
            function() s:restore(-1) end,
        }) do assert(not pcall(invalid)) end
        local function run(command) assert(agent:run(command)==true) end
        run(a:set_sync_payload({step=1}))
        run(a:set_sync_payload(nil))
        run(a:notify({}))
        run(b:create('ctx'))
        run(s:create())
        run(s:create('saved'))
        run(s:list())
        run(s:restore(7))
        run(b:create({'a', 'b', 'a'}))
        run(a:ready())
        margatroid:wait('/test/runtime')
    "#,
        )
        .await
        .unwrap();
    let calls = fixture.host_calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 10);
    assert!(
        matches!(&calls[8].action, HostAction::BlockTransaction(ops) if matches!(ops.as_slice(), [execution_core::BlockOperation::Create { blocks }] if blocks == &["a", "b", "a"]))
    );
    assert!(
        matches!(&calls[0].action, HostAction::SetSyncPayload(Some(v)) if *v == json!({"step":1}))
    );
    assert!(matches!(calls[1].action, HostAction::SetSyncPayload(None)));
    assert!(matches!(&calls[2].action, HostAction::Notify(v) if *v == json!({})));
    assert!(
        matches!(&calls[3].action, HostAction::BlockTransaction(ops) if matches!(ops.as_slice(), [execution_core::BlockOperation::Create { blocks }] if blocks == &["ctx"]))
    );
    assert!(matches!(
        calls[4].action,
        HostAction::Snapshot { name: None }
    ));
    assert!(matches!(&calls[5].action, HostAction::Snapshot { name: Some(n) } if n == "saved"));
    assert!(matches!(calls[6].action, HostAction::Snapshots));
    assert!(matches!(calls[7].action, HostAction::Restore { id: 7 }));
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn host_passes_json_parameters_and_rejects_foreign_entity_targets() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture
        .start(
            r#"
        local agent,exc=margatroid:current_agent(),margatroid.execution
        agent:run(exc.config:set('probe', {{value=42}, {}}))
        assert(agent:run(exc.config:get()).value == 42)
        assert(not pcall(function() exc.config:get('agent:missing/target:dev') end))
        assert(not pcall(function() exc.config:reset(42) end))
        assert(not pcall(function() exc.config:reset('probe', nil) end))
        assert(agent:run(exc.config:reset('probe')) == true)
        agent:run(exc.driver:ready())
        margatroid:wait('/test/runtime')
    "#,
        )
        .await
        .unwrap();
    let records = fixture.host_calls.lock().unwrap().clone();
    assert_eq!(records.len(), 4);
    let HostAction::ConfigSet { path, value } = &records[0].action else {
        panic!("expected config write");
    };
    assert_eq!(path, "probe");
    assert_eq!(value, &json!([{"value":42}, []]));
    assert!(matches!(records[1].action, HostAction::ConfigGet));
    assert!(matches!(&records[2].action, HostAction::ConfigReset { path } if path == "probe"));
    assert!(matches!(records[3].action, HostAction::Ready));
    assert_eq!(
        records[0].instance.as_deref(),
        Some(instance.start_id.as_str())
    );
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn require_only_resolves_injected_modules() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let mut environment = fixture.environment();
    environment.modules.insert(
        "provided".into(),
        LuaBinding::Value(LuaValue::Object(BTreeMap::from([(
            "value".into(),
            LuaValue::Integer(42),
        )]))),
    );
    let mut receiver = fixture.start_request("assert(require('provided').value == 42); assert(not pcall(require, 'os')); margatroid:current_agent():run(margatroid.execution.driver:ready()); margatroid:wait('/test/runtime')", environment);
    let instance = drive(&mut fixture.app, &mut receiver).await.unwrap();
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn instruction_hook_cancels_running_lua_without_wait_or_host_calls() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture
        .start("margatroid:current_agent():run(margatroid.execution.driver:ready()); while true do end")
        .await
        .unwrap();
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn natural_exit_is_reported_and_thread_is_joined_automatically() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture
        .start("margatroid:current_agent():run(margatroid.execution.driver:ready()); error('after-ready')")
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while fixture.exits.lock().unwrap().is_empty() {
        fixture.app.tick();
        assert!(Instant::now() < deadline);
        tokio::task::yield_now().await;
    }
    let exits = fixture.exits.lock().unwrap().clone();
    assert_eq!(exits[0].instance, instance);
    assert_eq!(
        exits[0].result.as_ref().unwrap_err().kind,
        LuaRuntimeErrorKind::ExecutionFailed
    );
    while fixture
        .app
        .world()
        .contains_component::<DriverLuaVm>(fixture.owner)
    {
        fixture.app.tick();
        tokio::task::yield_now().await;
        assert!(Instant::now() < deadline);
    }
    fixture.close().await;
}

#[tokio::test]
async fn duplicate_start_is_rejected_and_original_instance_remains() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture
        .start("margatroid:current_agent():run(margatroid.execution.driver:ready()); margatroid:wait('/test/runtime')")
        .await
        .unwrap();
    assert_eq!(
        fixture.start("return").await.unwrap_err().kind,
        LuaRuntimeErrorKind::InvalidRequest
    );
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<DriverLuaVm>(fixture.owner)
            .unwrap()
            .instance,
        instance
    );
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn standalone_execution_gateway_uses_current_vm_identity() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    let owner = fixture.owner;
    let gateway = ExecutionGateway::new(move |call| {
        let ExecutionSource::Entity {
            entity,
            address,
            instance,
        } = call.source
        else {
            panic!("expected VM source");
        };
        assert_eq!((entity, call.target), (owner, owner));
        assert_eq!(address, "/test/runtime");
        assert!(!call.cancel.is_cancelled());
        recorded.lock().unwrap().push((call.id, instance.unwrap()));
        let result = match call.action {
            MessageAction::Evaluate(expr) => {
                let input =
                    serde_json::from_value(json!([{"type":"user","content":"hello"}])).unwrap();
                Ok(expr
                    .eval(&[(Reference::Block("ctx".into()), input)].into())
                    .unwrap())
            }
            _ => panic!("expected evaluation"),
        };
        call.reply.send(result).unwrap();
    })
    .with_host({
        let recorded = calls.clone();
        move |call| {
            let ExecutionSource::Entity {
                entity,
                address,
                instance,
            } = call.source
            else {
                panic!()
            };
            assert_eq!((entity, call.target), (owner, owner));
            assert_eq!(address, "/test/runtime");
            assert!(!call.cancel.is_cancelled());
            recorded.lock().unwrap().push((call.id, instance.unwrap()));
            let result = match call.action {
                HostAction::Materialize(rows) => Ok(HostOutput::Value(json!(rows))),
                HostAction::Invoke {
                    step,
                    input: execution_core::MessageInput::Messages(input),
                } => {
                    assert_eq!(step.name(), "inference");
                    assert_eq!(serde_json::to_value(input).unwrap()[0]["content"], "hello");
                    Err(MessageFailure {
                        request_id: Some("host-id".into()),
                        kind: "Busy".into(),
                        message: "try again".into(),
                        retryable: true,
                        details: Some(json!({"delay": 2})),
                    })
                }
                _ => panic!("unexpected operation"),
            };
            call.reply.send(result).unwrap();
        }
    });
    fixture.app.world_mut().insert_resource(gateway);
    let instance = fixture
        .start(
            r#"
        local agent, exc = margatroid:current_agent(), margatroid.execution
        assert(agent.address == '/test/runtime')
        assert(not pcall(function() margatroid:current_agent('/other') end))
        local refs = agent:run(exc.message:eval(margatroid.message:expression('ctx')))
        local ok, err = pcall(agent.run, agent, exc.inference:call(refs))
        assert(not ok and err.stage == 'inference' and err.step == nil)
        assert(err.kind == 'Busy' and err.message == 'try again')
        assert(err.request_id == 'host-id')
        assert(err.retryable and err.details.delay == 2)
        assert(agent:run(exc.message:materialize(refs))[0]:content() == 'hello')
    "#,
        )
        .await
        .unwrap();
    fixture.close().await;
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_ne!(calls[0].0, calls[1].0);
    assert!(calls.iter().all(|(_, id)| id == &instance.start_id));
}

#[tokio::test]
async fn execution_failures_are_values_and_same_vm_continues_until_explicit_stop() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture.start(r#"
        local agent, exc = margatroid:current_agent(), margatroid.execution
        for block, kind in pairs({rejected='EffectFailed', cancelled='Cancelled', lost='CleanupFailed'}) do
            local result, err = pcall(agent.run,agent,exc.message:eval(margatroid.message:expression(block)))
            assert(not result and err.stage == 'eval' and err.kind == kind)
            assert(type(err.message) == 'string' and not err.retryable)
        end
        local cleared, failure = pcall(agent.run,agent,exc.block:clear('missing'))
        assert(not cleared and failure.stage == 'host' and failure.kind == 'MissingBlock')
        for _, args in ipairs({{}, {''}, {true}, {'ctx', 'extra'}}) do
            assert(not pcall(function() margatroid.message:expression(table.unpack(args)) end))
        end
        local cycle = {}; cycle.self = cycle
        for _, invalid in ipairs({{[2]=true}, function() end, cycle}) do
            assert(not pcall(function() margatroid.message:sequence(invalid) end))
        end
        local result = agent:run(exc.message:eval(margatroid.message:expression('ctx')))
        assert(agent:run(exc.message:materialize(result))[0]:content() == 'after error')
        margatroid:current_agent():run(margatroid.execution.driver:ready())
        while true do margatroid:wait('/test/runtime') end
    "#).await.unwrap();
    assert!(fixture.exits.lock().unwrap().is_empty());
    assert_eq!(
        fixture
            .app
            .world()
            .get_component::<DriverLuaVm>(fixture.owner)
            .unwrap()
            .instance,
        instance
    );
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn shared_host_logs_use_current_turn_and_do_not_log_caught_faults_or_cancellation() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    fixture.app.world_mut().insert_component(
        fixture.owner,
        agent_core::Agent::new(
            fixture.workspace,
            fixture.workspace,
            "driver-task".into(),
            fixture._directory.path().to_owned(),
        ),
    );
    use agent_core::WorldAgentExt;
    fixture.app.world_mut().agent_ready(fixture.owner).unwrap();
    fixture
        .app
        .world_mut()
        .agent_set_turn(fixture.owner, Some("first-turn".into()))
        .unwrap();
    let instance = fixture
        .start(
            r#"
        assert(mcl == nil and wait == nil and agent_info == nil)
        assert(margatroid.context.kind == 'driver')
        assert(not pcall(function() margatroid.task:finish() end))
        assert(not pcall(function() error('handled') end))
        assert(not pcall(function() margatroid:log('trace', 'bad level') end))
        assert(not pcall(function() margatroid:log('info', 'bad details', {1}) end))
        assert(not pcall(function() margatroid:log('info', 'decoded array', margatroid.data:decode('json', '[]')) end))
        assert(not pcall(function() margatroid:log('info', 'explicit null', margatroid.data.null) end))
        margatroid:log('info', 'first', {answer=42})
        margatroid:log('debug', 'empty details', {})
        margatroid:current_agent():run(margatroid.execution.driver:ready())
        margatroid:wait('/test/runtime')
        margatroid:log('warn', 'second')
        assert(margatroid:current_agent():run(margatroid.execution.config:get()))
        margatroid:wait('/test/runtime')
    "#,
        )
        .await
        .unwrap();
    agent_core::WorldAgentExt::agent_set_turn(
        fixture.app.world_mut(),
        fixture.owner,
        Some("second-turn".into()),
    )
    .unwrap();
    fixture.app.world().driver_wake(&instance).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !fixture
        .host_calls
        .lock()
        .unwrap()
        .iter()
        .any(|record| matches!(record.action, HostAction::ConfigGet))
    {
        fixture.app.tick();
        assert!(Instant::now() < deadline);
        tokio::task::yield_now().await;
    }
    fixture.stop(instance.clone()).await.unwrap();
    let storage = fixture
        .app
        .world()
        .get_component::<storage_core::AgentStorage>(fixture.owner)
        .unwrap();
    let logs = storage_core::read_agent_logs(storage, None, 100).unwrap();
    assert_eq!(logs.len(), 3);
    assert_eq!(
        logs[0].record.context_json.as_ref().unwrap()["turn"],
        "first-turn"
    );
    assert_eq!(logs[1].record.details_json, Some(json!({})));
    assert_eq!(logs[1].record.level, storage_core::AgentLogLevel::Debug);
    assert_eq!(
        logs[2].record.context_json.as_ref().unwrap()["turn"],
        "second-turn"
    );
    assert_eq!(logs[0].record.details_json, Some(json!({"answer": 42})));
    assert_eq!(logs[2].record.level, storage_core::AgentLogLevel::Warn);
    assert!(logs.iter().all(|log| log.record.raw_error.is_none()));
    assert_eq!(
        logs[0].record.context_json.as_ref().unwrap()["instance"],
        instance.start_id
    );
    fixture.close().await;
}

#[tokio::test]
async fn uncaught_compile_and_runtime_faults_persist_before_start_reply_with_brief_errors() {
    for (source, stage, trace) in [
        ("local =", "compile", false),
        (
            "local function nested() error('specific failure') end; nested()",
            "execute",
            true,
        ),
    ] {
        let mut fixture = Fixture::new(LuaRuntimeConfig::default());
        let error = fixture.start(source).await.unwrap_err();
        let storage = fixture
            .app
            .world()
            .get_component::<storage_core::AgentStorage>(fixture.owner)
            .unwrap();
        let logs = storage_core::read_agent_logs(storage, None, 100).unwrap();
        assert_eq!(logs.len(), 1);
        let record = &logs[0].record;
        assert_eq!(record.stage, stage);
        assert_eq!(record.source, storage_core::AgentLogSource::Driver);
        assert_eq!(record.origin.as_deref(), Some("test-driver.lua"));
        assert!(
            record
                .raw_error
                .as_ref()
                .unwrap()
                .contains("test-driver.lua")
        );
        assert_eq!(record.traceback.is_some(), trace);
        assert!(!error.description.contains("stack traceback:"));
        if trace {
            assert_eq!(error.description, "specific failure");
        }
        fixture.close().await;
    }
}

#[tokio::test]
async fn driver_api_version_warns_only_for_absent_or_different_integers() {
    for (version, warning) in [
        ("1", None),
        ("nil", Some("missing")),
        ("23", Some("23")),
        ("'1'", None),
    ] {
        let mut fixture = Fixture::new(LuaRuntimeConfig::default());
        let (sender, mut reply) = oneshot::channel();
        fixture.app.world().send_event(StartDriverLuaVm {
            owner: fixture.owner,
            workspace: fixture.workspace,
            program: LuaProgram {
                origin: "version.lua".into(),
                source: format!(
                    r#"
                    function configure()
                        assert(margatroid.context.api_version == 1)
                        return {{timeout_ms=0, api_version={version}}}
                    end
                    function execute() assert(margatroid.context.api_version == 1) end
                "#
                ),
            },
            environment: fixture.environment(),
            reply: Arc::new(Mutex::new(Some(sender))),
        });
        let result = drive(&mut fixture.app, &mut reply).await;
        if version == "'1'" {
            assert!(
                result
                    .unwrap_err()
                    .description
                    .contains("api_version must be an integer")
            );
        } else {
            result.unwrap();
            let storage = fixture
                .app
                .world()
                .get_component::<storage_core::AgentStorage>(fixture.owner)
                .unwrap();
            let logs = storage_core::read_agent_logs(storage, None, 100).unwrap();
            assert_eq!(logs.len(), usize::from(warning.is_some()));
            if let Some(expected) = warning {
                let record = &logs[0].record;
                assert_eq!(record.level, storage_core::AgentLogLevel::Warn);
                assert_eq!(record.source, storage_core::AgentLogSource::Driver);
                assert_eq!(record.stage, "configure");
                assert_eq!(record.origin.as_deref(), Some("version.lua"));
                assert!(record.message.contains(expected));
                assert!(record.message.contains("api_version = 1"));
            }
        }
        fixture.close().await;
    }
}

#[tokio::test]
async fn automatic_lua_can_finish_without_agent_storage() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    fixture
        .app
        .world_mut()
        .remove_component::<storage_core::AgentStorage>(fixture.owner);
    fixture.start("return").await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn driver_can_use_shared_data_files_processes_and_wait_any() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let mut environment = fixture.environment();
    environment.globals.insert(
        "fixture".into(),
        LuaBinding::Value(LuaValue::String(
            process_fixture::program().to_str().unwrap().into(),
        )),
    );
    let mut reply = fixture.start_request(r#"
        local value = margatroid.data:decode('json', '{"hello":"world"}')
        assert(value.hello == 'world')
        assert(margatroid.data:decode('base64', margatroid.data:encode('base64', 'payload')) == 'payload')
        margatroid.files:write('driver.txt', 'content')
        assert(margatroid.files:read('driver.txt') == 'content')
        local process = margatroid.process:start(fixture, {'print', 'process works'})
        local winner, output = margatroid:wait_any({stdout=function() return process:read() end})
        assert(winner == 'stdout' and output.data == 'process works')
        assert(process:wait().exit_code == 0)
        local running = margatroid.process:start(fixture, {'stream'})
        running:write('still running')
        assert(running:read().data == 'still running')
        margatroid:current_agent():run(margatroid.execution.driver:ready())
        margatroid:wait('/test/runtime')
    "#, environment);
    let instance = drive(&mut fixture.app, &mut reply).await.unwrap();
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn uncaught_host_callback_keeps_typed_message_and_full_traceback() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let mut environment = fixture.environment();
    environment.globals.insert(
        "bridge".into(),
        LuaBinding::Function(Arc::new(Bridge(Arc::new(Mutex::new(Vec::new()))))),
    );
    let mut receiver = fixture.start_request(
        "local cycle = {}; cycle.self = cycle; bridge(cycle)",
        environment,
    );
    let error = drive(&mut fixture.app, &mut receiver).await.unwrap_err();
    assert_eq!(error.description, "cyclic Lua table cannot be a host value");
    let storage = fixture
        .app
        .world()
        .get_component::<storage_core::AgentStorage>(fixture.owner)
        .unwrap();
    let logs = storage_core::read_agent_logs(storage, None, 100).unwrap();
    assert_eq!(logs.len(), 1);
    assert!(
        logs[0]
            .record
            .raw_error
            .as_ref()
            .unwrap()
            .contains("stack traceback:")
    );
    assert!(
        logs[0]
            .record
            .traceback
            .as_ref()
            .unwrap()
            .contains("test-driver.lua")
    );
    fixture.close().await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn stop_reaps_driver_process_before_ended_acknowledgement() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let calls = Arc::new(Mutex::new(Vec::new()));
    let mut environment = fixture.environment();
    environment.globals.insert(
        "record_process".into(),
        LuaBinding::Function(Arc::new(Bridge(calls.clone()))),
    );
    let mut receiver = fixture.start_request(
        r#"
        local process = margatroid.process:start('/bin/sh', {'-c', 'echo $$; exec cat'})
        record_process(process:read().data)
        margatroid:current_agent():run(margatroid.execution.driver:ready())
        margatroid:wait('/test/runtime')
    "#,
        environment,
    );
    let instance = drive(&mut fixture.app, &mut receiver).await.unwrap();
    let pid = match &calls.lock().unwrap()[0][0] {
        LuaValue::String(pid) => pid.trim().parse::<u32>().unwrap(),
        _ => panic!("process did not return its pid"),
    };
    assert!(std::path::Path::new(&format!("/proc/{pid}")).exists());
    fixture.stop(instance).await.unwrap();
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    fixture.close().await;
}

#[tokio::test]
async fn uncaught_invalid_log_details_persist_one_fault_without_recursive_logging() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let error = fixture
        .start("margatroid:log('info', 'bad details', margatroid.data:decode('json', '[]'))")
        .await
        .unwrap_err();
    assert_eq!(error.description, "expected an object");
    let storage = fixture
        .app
        .world()
        .get_component::<storage_core::AgentStorage>(fixture.owner)
        .unwrap();
    let logs = storage_core::read_agent_logs(storage, None, 100).unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].record.stage, "execute");
    assert_eq!(logs[0].record.level, storage_core::AgentLogLevel::Error);
    assert_eq!(logs[0].record.message, "expected an object");
    assert!(logs[0].record.details_json.is_none());
    assert!(logs[0].record.raw_error.is_some());
    assert!(logs[0].record.traceback.is_some());
    fixture.close().await;
}

#[tokio::test]
async fn driver_host_denies_tools_and_tasks_and_keeps_context_and_namespaces_readonly() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture
        .start(
            r#"
        assert(margatroid.context.kind == 'driver')
        assert(margatroid.version == nil and margatroid.arguments == nil and margatroid.null == nil)
        assert(margatroid.tool == nil)
        for _, name in ipairs({'read_file','write_file','path_info','path_resolve','directory_list',
            'json_encode','json_decode','yaml_encode','yaml_decode','toml_encode','toml_decode',
            'base64_encode','base64_decode','process_open','await_any','task_return','task_finish',
            'task_write','task_replace','task_read','task_send','task_receive','tool_inject'}) do
            assert(margatroid[name] == nil, 'legacy method remains: '..name)
        end
        for _, operation in ipairs({
            function() margatroid.tools:register({}) end,
            function() margatroid.task:return_result('forbidden') end,
            function() margatroid.task:finish('forbidden') end,
            function() margatroid.task:append_output('forbidden') end,
            function() margatroid.task:replace_output('forbidden') end,
            function() margatroid.task:read_output('forbidden') end,
            function() margatroid.task:send('forbidden', {}) end,
            function() margatroid.task:receive() end,
            function() margatroid.context={} end,
            function() margatroid.data.null={} end,
            function() margatroid.files={} end,
            function() margatroid.mcl={} end,
            function() margatroid.mcl.expression=nil end,
        }) do assert(not pcall(operation)) end
        local context=margatroid.context
        context.kind='tool'
        assert(margatroid.context.kind == 'driver')
        assert(margatroid.data.null ~= nil)
        margatroid:current_agent():run(margatroid.execution.driver:ready())
        margatroid:wait('/test/runtime')
    "#,
        )
        .await
        .unwrap();
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn standalone_entries_receive_fresh_argument_and_no_registration_binding() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let mut environment = fixture.environment();
    environment.globals.insert(
        "execution_context".into(),
        LuaBinding::Value(
            LuaValue::from_json(json!({
                "workspace":{"address":"/test"}
            }))
            .unwrap(),
        ),
    );
    environment.globals.insert("argument".into(),LuaBinding::Value(LuaValue::from_json(json!({
        "node_name":"runtime","alias":"Fixture","path":".","nested":{"value":42},"binding":"caller",
        "expected_root":fixture._directory.path()
    })).unwrap()));
    let (sender, mut reply) = oneshot::channel();
    fixture.app.world().send_event(StartDriverLuaVm {
        owner: fixture.owner,
        workspace: fixture.workspace,
        program: LuaProgram {
            origin: "arguments.lua".into(),
            source: r#"
            function configure(argument, binding)
                assert(binding == nil and argument.binding == 'caller')
                assert(argument.node_name=='runtime' and argument.nested.value==42)
                assert(margatroid.context.project_root == argument.expected_root)
                assert(margatroid.context.arguments == nil and margatroid.context.binding == nil)
                argument.nested.value=0
                return {timeout_ms=0}
            end
            function execute(argument, binding)
                assert(binding == nil and _G.argument == nil and _G.execution_context == nil)
                assert(argument.alias=='Fixture' and argument.path=='.' and argument.nested.value==42)
                assert(margatroid.context.workspace.address=='/test')
                assert(margatroid.context.kind=='driver' and margatroid.context.task_id ~= nil)
                assert(margatroid.context.arguments == nil and margatroid.context.binding == nil)
            end
        "#
            .into(),
        },
        environment,
        reply: Arc::new(Mutex::new(Some(sender))),
    });
    drive(&mut fixture.app, &mut reply).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn standalone_http_posts_raw_bytes_and_preserves_non_success_response() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/binary", listener.local_addr().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut header = Vec::new();
        let mut one = [0];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut one).unwrap();
            header.push(one[0]);
        }
        let header = String::from_utf8(header).unwrap();
        let length = header
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|value| value.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        let mut body = vec![0; length];
        stream.read_exact(&mut body).unwrap();
        tx.send((header, body)).unwrap();
        stream.write_all(b"HTTP/1.1 418 Teapot\r\nContent-Length: 4\r\nX-Test: one\r\nX-Test: two\r\nConnection: close\r\n\r\n\x00\xffok").unwrap();
    });
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let source = format!(
        r#"
        assert(not pcall(function() margatroid.http={{}} end))
        assert(not pcall(function() margatroid.http.request=function()end end))
        local response=margatroid.http:request({{url={url:?},method='POST',headers={{{{name='X-Token',value='test-only-token'}}}},body=string.char(0,255)..'hi'}})
        assert(response.status==418)
        assert(response.body==string.char(0,255)..'ok')
        local values={{}}
        for _,header in ipairs(response.headers)do if header.name=='x-test' then values[#values+1]=header.value end end
        assert(#values==2 and values[1]=='one' and values[2]=='two')
        margatroid:current_agent():run(margatroid.execution.driver:ready())
        margatroid:wait('/test/runtime')
    "#
    );
    let instance = fixture.start(&source).await.unwrap();
    let (header, body) = rx.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(header.starts_with("POST /binary HTTP/1.1"));
    assert!(
        header
            .to_ascii_lowercase()
            .contains("x-token: test-only-token")
    );
    assert_eq!(body, b"\x00\xffhi");
    server.join().unwrap();
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn standalone_http_timeout_releases_request() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/stalled", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut header = Vec::new();
        let mut one = [0];
        while !header.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut one).unwrap();
            header.push(one[0]);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nx")
            .unwrap();
        match stream.read(&mut one) {
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) => {}
            other => panic!("timed-out HTTP response must release connection: {other:?}"),
        }
    });
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let (tx, mut rx) = oneshot::channel();
    let source = format!(
        r#"
        function configure()
            assert(margatroid.http ~= nil)
            local ok=margatroid.http.request
            assert(ok ~= nil)
            -- configure has no enabled network capability.
            return {{timeout_ms=30000}}
        end
        function execute()
            local ok,error=pcall(function() return margatroid.http:request({{url={url:?},timeout_ms=100}}) end)
            assert(not ok and tostring(error):lower():find('timeout'))
            margatroid:current_agent():run(margatroid.execution.driver:ready())
            margatroid:wait('/test/runtime')
        end
    "#
    );
    fixture.app.world().send_event(StartDriverLuaVm {
        owner: fixture.owner,
        workspace: fixture.workspace,
        program: LuaProgram {
            source,
            origin: "http-test.lua".into(),
        },
        environment: fixture.environment(),
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    let instance = drive(&mut fixture.app, &mut rx).await.unwrap();
    server.join().unwrap();
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn standalone_http_is_unavailable_during_configure() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let (tx, mut rx) = oneshot::channel();
    fixture.app.world().send_event(StartDriverLuaVm {
        owner:fixture.owner,workspace:fixture.workspace,
        program:LuaProgram{source:"function configure() margatroid.http:request({url='http://127.0.0.1:1/'}) return {timeout_ms=1000} end function execute() end".into(),origin:"http-configure.lua".into()},
        environment:fixture.environment(),reply:Arc::new(Mutex::new(Some(tx))),
    });
    let error = drive(&mut fixture.app, &mut rx).await.unwrap_err();
    assert!(
        error.to_string().contains("configure") || error.to_string().contains("unavailable"),
        "{error}"
    );
    fixture.close().await;
}

#[tokio::test]
async fn stopping_standalone_vm_releases_inflight_http_response() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/cancel", listener.local_addr().unwrap());
    let (sent, received) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nx")
            .unwrap();
        sent.send(()).unwrap();
        match stream.read(&mut byte) {
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) => {}
            other => panic!("stopped VM retained HTTP response: {other:?}"),
        }
    });
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let instance = fixture
        .start(&format!(
            r#"
        margatroid:current_agent():run(margatroid.execution.driver:ready())
        margatroid.http:request({{url={url:?},timeout_ms=30000}})
        error('cancelled request resumed normally')
    "#
        ))
        .await
        .unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        if received.try_recv().is_ok() {
            break;
        }
        fixture.app.tick();
        assert!(Instant::now() < until, "HTTP request was not sent");
        tokio::task::yield_now().await;
    }
    fixture.stop(instance).await.unwrap();
    server.join().unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn agent_info_standalone_bridge_preserves_target_identity_and_null_model() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let original = fixture
        .app
        .world()
        .get_resource::<LuaServices>()
        .unwrap()
        .clone();
    let expected_source = fixture.owner;
    let expected_workspace = fixture.workspace;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recorded = calls.clone();
    fixture.app.world_mut().insert_resource(LuaServices::new(move |identity,method,args| {
        let original=original.clone();let recorded=recorded.clone();
        Box::pin(async move {
            if method=="agent_info" {
                assert_eq!(identity.source,expected_source);
                assert_eq!(identity.workspace,expected_workspace);
                assert_eq!(identity.address,"/test/runtime");
                assert!(!identity.instance.is_empty());
                recorded.lock().unwrap().push(args.clone());
                if args!="/test/runtime" {
                    return Err(LuaRuntimeError::new(LuaRuntimeErrorKind::InvalidRequest,"target rejected"));
                }
                Ok(json!({"address":"/test/runtime","workspace":"/test","parent":"/test","task_id":"owner-task","project_root":"/project","state":"running","turn":null,"inference":null,"model":null,"tools":[],"wrappers":[],"wrapper":null,"data_dir":null}))
            } else {
                original.call(identity,method,args).await
            }
        })
    }));
    let instance = fixture
        .start(
            r#"
        local info=margatroid.agent:info('/test/runtime')
        assert(info.address=='/test/runtime' and info.workspace=='/test')
        assert(info.inference==margatroid.data.null and info.model==margatroid.data.null)
        assert(info.turn==margatroid.data.null and #info.tools==0)
        assert(not pcall(function()margatroid.agent:info('/foreign')end))
        margatroid:current_agent():run(margatroid.execution.driver:ready())
        margatroid:wait('/test/runtime')
    "#,
        )
        .await
        .unwrap();
    assert_eq!(
        *calls.lock().unwrap(),
        vec![json!("/test/runtime"), json!("/foreign")]
    );
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}

#[tokio::test]
async fn standalone_task_api_requires_explicit_targets_and_preserves_peer_generation() {
    let mut fixture = Fixture::new(LuaRuntimeConfig::default());
    let original = fixture
        .app
        .world()
        .get_resource::<LuaServices>()
        .unwrap()
        .clone();
    fixture.app.world_mut().insert_resource(LuaServices::new(move |identity, method, args| {
        let original = original.clone();
        Box::pin(async move {
            match method.as_str() {
                "task_list" => {
                    assert_eq!(args, identity.address);
                    Ok(json!([]))
                }
                "task_receive" => Ok(json!({"value":1,"source":{"agent":"/test/runtime","task_id":"service","execution_id":"generation"}})),
                "task_read_output" | "task_finish" => {
                    assert_eq!(args["target"], json!({"agent":"/test/runtime","task_id":"service"}));
                    assert_eq!(args["expected"], "generation");
                    Ok(json!(true))
                }
                "task_send" => {
                    assert_eq!(args["target"], json!({"agent":"/test/runtime","task_id":"service"}));
                    assert!(args["expected"].is_null());
                    Ok(json!(true))
                }
                _ => original.call(identity, method, args).await,
            }
        })
    }));
    let instance = fixture
        .start(
            r#"
        local t, address = margatroid.task, margatroid.context.task_address
        assert(not pcall(function() t:list() end))
        assert(not pcall(function() t:list(address, address) end))
        assert(not pcall(function() t:read_output('service') end))
        assert(not pcall(function() t:finish({task_id='service'}) end))
        assert(not pcall(function() t:send('service', 1, nil) end))
        assert(#t:list(address) == 0)
        local _, peer = t:receive()
        assert(t:read_output(peer))
        assert(t:send({agent=address, task_id='service'}, 1, nil))
        assert(t:finish(peer))
        margatroid:current_agent():run(margatroid.execution.driver:ready())
        margatroid:wait('/test/runtime')
    "#,
        )
        .await
        .unwrap();
    fixture.stop(instance).await.unwrap();
    fixture.close().await;
}
