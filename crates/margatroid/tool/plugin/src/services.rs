//! Host services shared by automatic Lua tasks and tool worker requests.

use address::WorldAddressExt;
use app_runtime_plugin::{RuntimeEventSender, WorldEventExt};
use core_plugin::{App, World};
use futures_util::FutureExt;
use lua_runtime_core::{LuaExecutionIdentity, LuaRuntimeError, LuaRuntimeErrorKind, LuaServices};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use tool_core::ToolTaskHandle;
#[cfg(test)]
#[path = "../tests/internal/creation.rs"]
mod creation_tests;

fn failure(message: impl ToString) -> LuaRuntimeError {
    LuaRuntimeError::new(LuaRuntimeErrorKind::ExecutionFailed, message.to_string())
}
pub fn install(app: &mut App) {
    if app.world().contains_resource::<LuaServices>() {
        return;
    }
    app.add_system(
        app_runtime_plugin::RuntimePlugin::PRE_UPDATE,
        core_plugin::system(service_system).on::<ServiceEvent>(),
    );
    let sender = Arc::new(app.world().event_sender());
    let weak = Arc::downgrade(&sender);
    app.world_mut()
        .insert_resource(ExecutionBindings::default());
    app.world_mut()
        .insert_resource(ServiceOwner { _sender: sender });
    app.world_mut()
        .insert_resource(LuaServices::new(move |identity, method, arguments| {
            let sender = weak.upgrade();
            Box::pin(async move {
                let sender = sender.ok_or_else(|| failure("Lua host stopped"))?;
                invoke(sender, identity, method, arguments).await
            })
        }));
}
struct ServiceOwner {
    _sender: Arc<RuntimeEventSender>,
}
impl core_plugin::Resource for ServiceOwner {}

// A single queue preserves ordering between execution, creation and cleanup requests.
struct ServiceEvent(Mutex<Option<ServiceRequest>>);
impl core_plugin::Event for ServiceEvent {}
type ServiceReply<T> = oneshot::Sender<Result<T, LuaRuntimeError>>;

enum TaskOutput {
    Return(Value),
    Append(Value),
    Replace(Value),
}
enum ServiceRequest {
    AgentData {
        identity: LuaExecutionIdentity,
        query: DataQuery,
        reply: ServiceReply<Value>,
    },
    Creator {
        identity: LuaExecutionIdentity,
        target: String,
        reply: ServiceReply<Value>,
    },
    WorkspaceAgents {
        identity: LuaExecutionIdentity,
        reply: ServiceReply<Value>,
    },
    RegistrationTask {
        checked: LuaExecutionIdentity,
        reply: ServiceReply<ToolTaskHandle>,
    },
    PublishOutput {
        identity: LuaExecutionIdentity,
        output: TaskOutput,
        reply: ServiceReply<Value>,
    },
    ListTasks {
        identity: LuaExecutionIdentity,
        reply: ServiceReply<Value>,
    },
    TaskInput {
        identity: LuaExecutionIdentity,
        reply: ServiceReply<Arc<tokio::sync::Mutex<tool_core::ToolTaskInput>>>,
    },
    ResolveTask {
        identity: LuaExecutionIdentity,
        target: tool_resource_core::TaskReference,
        finishing: bool,
        reply: ServiceReply<ToolTaskHandle>,
    },
    LogTargets {
        identity: LuaExecutionIdentity,
        reply: ServiceReply<Vec<(storage_core::AgentStorage, Value)>>,
    },
    AgentInfo {
        identity: LuaExecutionIdentity,
        target: String,
        reply: ServiceReply<Value>,
    },
    AgentDataDir {
        identity: LuaExecutionIdentity,
        target: String,
        reply: ServiceReply<Value>,
    },
    StopAgent {
        identity: LuaExecutionIdentity,
        target: String,
        reply: ServiceReply<()>,
    },
    WaitSlot {
        identity: LuaExecutionIdentity,
        target: String,
        reply: ServiceReply<Arc<Mutex<agent_core::AgentWakeSlot>>>,
    },
    FailedHandoff {
        pending: PendingAgentHandoff,
        reply: ServiceReply<Option<tool_core::TaskChildClose>>,
    },
    BeginCreation {
        checked: LuaExecutionIdentity,
        complete: tokio::sync::watch::Receiver<bool>,
        reply: ServiceReply<Invocation>,
    },
    PrepareCreation {
        checked: LuaExecutionIdentity,
        node: Option<String>,
        alias: Option<String>,
        path: PathBuf,
        original: Value,
        reply: ServiceReply<PreparedCreation>,
    },
    StartAgent {
        checked: LuaExecutionIdentity,
        task: ToolTaskHandle,
        task_id: String,
        address: String,
        project_root: PathBuf,
        ui_path: PathBuf,
        storage: storage_core::AgentStorage,
        tx: oneshot::Sender<Result<agent_core::AgentHandle, agent_core::AgentError>>,
        reply: ServiceReply<()>,
    },
    BindAgent {
        entity: core_plugin::Entity,
        execution: String,
        expected_task: ToolTaskHandle,
        parent: core_plugin::Entity,
        task_id: String,
        driver_bound: Arc<std::sync::atomic::AtomicBool>,
        reply: ServiceReply<Value>,
    },
    TakeCreations {
        execution: String,
        reply: ServiceReply<Vec<tokio::sync::watch::Receiver<bool>>>,
    },
    RemoveBindings {
        execution: String,
        reply: ServiceReply<()>,
    },
    OwnTask {
        checked: LuaExecutionIdentity,
        reply: ServiceReply<tool_core::TaskSource>,
    },
    ExecutionOwner {
        checked: LuaExecutionIdentity,
        reply: ServiceReply<ToolTaskHandle>,
    },
}

macro_rules! request {
    ($sender:ident, $variant:ident { $($field:ident),* $(,)? }) => {{
        let (reply, response) = oneshot::channel();
        $sender.send_event(ServiceEvent(Mutex::new(Some(ServiceRequest::$variant {
            $($field,)* reply,
        }))));
        response.await.map_err(failure).and_then(|result| result)
    }};
}

fn service_system(world: &mut World) {
    for event in world.event_reader::<ServiceEvent>() {
        let Some(request) = event.0.lock().unwrap().take() else {
            continue;
        };
        match request {
            ServiceRequest::AgentData {
                identity,
                query,
                reply,
            } => {
                start_data(world, identity, query, reply);
            }
            ServiceRequest::Creator {
                identity,
                target,
                reply,
            } => {
                let _ = reply.send(creator_reference(world, &identity, &target));
            }
            ServiceRequest::WorkspaceAgents { identity, reply } => {
                let _ = reply.send(handle_workspace_agents(world, identity));
            }
            ServiceRequest::RegistrationTask { checked, reply } => {
                let _ = reply.send(handle_registration_task(world, checked));
            }
            ServiceRequest::PublishOutput {
                identity,
                output,
                reply,
            } => {
                let _ = reply.send(handle_publish_output(world, identity, output));
            }
            ServiceRequest::ListTasks { identity, reply } => {
                let _ = reply.send(handle_list_tasks(world, identity));
            }
            ServiceRequest::TaskInput { identity, reply } => {
                let _ = reply.send(handle_task_input(world, identity));
            }
            ServiceRequest::ResolveTask {
                identity,
                target,
                finishing,
                reply,
            } => {
                let _ = reply.send(handle_resolve_task(world, identity, target, finishing));
            }
            ServiceRequest::LogTargets { identity, reply } => {
                let _ = reply.send(handle_log_targets(world, identity));
            }
            ServiceRequest::AgentInfo {
                identity,
                target,
                reply,
            } => {
                let _ = reply.send(handle_agent_info(world, identity, target));
            }
            ServiceRequest::AgentDataDir {
                identity,
                target,
                reply,
            } => {
                let _ = reply.send(handle_agent_data_dir(world, identity, target));
            }
            ServiceRequest::StopAgent {
                identity,
                target,
                reply,
            } => {
                let _ = reply.send(handle_stop_agent(world, identity, target));
            }
            ServiceRequest::WaitSlot {
                identity,
                target,
                reply,
            } => {
                let _ = reply.send(handle_wait_slot(world, identity, target));
            }
            ServiceRequest::FailedHandoff { pending, reply } => {
                let _ = reply.send(handle_failed_handoff(world, pending));
            }
            ServiceRequest::BeginCreation {
                checked,
                complete,
                reply,
            } => {
                let _ = reply.send(handle_begin_creation(world, checked, complete));
            }
            ServiceRequest::PrepareCreation {
                checked,
                node,
                alias,
                path,
                original,
                reply,
            } => {
                let _ = reply.send(handle_prepare_creation(
                    world, checked, node, alias, path, original,
                ));
            }
            ServiceRequest::StartAgent {
                checked,
                task,
                task_id,
                address,
                project_root,
                ui_path,
                storage,
                tx,
                reply,
            } => {
                let _ = reply.send(handle_start_agent(
                    world,
                    checked,
                    task,
                    task_id,
                    address,
                    project_root,
                    ui_path,
                    storage,
                    tx,
                ));
            }
            ServiceRequest::BindAgent {
                entity,
                execution,
                expected_task,
                parent,
                task_id,
                driver_bound,
                reply,
            } => {
                let _ = reply.send(handle_bind_agent(
                    world,
                    entity,
                    execution,
                    expected_task,
                    parent,
                    task_id,
                    driver_bound,
                ));
            }
            ServiceRequest::TakeCreations { execution, reply } => {
                let _ = reply.send(handle_take_creations(world, execution));
            }
            ServiceRequest::RemoveBindings { execution, reply } => {
                let _ = reply.send(handle_remove_bindings(world, execution));
            }
            ServiceRequest::OwnTask { checked, reply } => {
                let result = validate_execution(world, &checked)
                    .and_then(|_| creator_task(world, checked.source, &checked.instance))
                    .map(|(task_id, handle)| tool_core::TaskSource {
                        agent: checked.address,
                        task_id,
                        execution_id: handle.execution_id().into(),
                    });
                let _ = reply.send(result);
            }
            ServiceRequest::ExecutionOwner { checked, reply } => {
                let _ = reply.send(handle_execution_owner(world, checked));
            }
        }
    }
}

fn handle_workspace_agents(
    world: &World,
    identity: LuaExecutionIdentity,
) -> Result<Value, LuaRuntimeError> {
    validate_execution(world, &identity)?;
    Ok(json!(world.query_with::<agent_core::Agent>().result().into_iter().filter_map(|entity|{let agent=world.get_component::<agent_core::Agent>(entity)?;if agent.workspace()!=identity.workspace{return None;}Some(json!({"address":world.get_component::<address::Address>(entity)?.as_str(),"state":format!("{:?}",agent.state()).to_lowercase()}))}).collect::<Vec<_>>()))
}

fn handle_registration_task(
    world: &World,
    checked: LuaExecutionIdentity,
) -> Result<ToolTaskHandle, LuaRuntimeError> {
    validate_execution(world, &checked)?;
    let task = world
        .get_component::<tool_core::LuaExecutionTask>(checked.source)
        .ok_or_else(|| failure("execution task missing"))?;
    if world
        .get_component::<lua_runtime_core::DriverLuaVm>(checked.source)
        .is_none_or(|vm| vm.instance.start_id != checked.instance)
    {
        return Err(failure("execution identity changed"));
    }
    Ok(task.handle.clone())
}

fn handle_publish_output(
    world: &World,
    identity: LuaExecutionIdentity,
    output: TaskOutput,
) -> Result<Value, LuaRuntimeError> {
    validate_execution(world, &identity)?;
    let task = world
        .get_component::<tool_core::LuaExecutionTask>(identity.source)
        .ok_or_else(|| failure("execution task missing"))?;
    match output {
        TaskOutput::Return(value) => {
            task.handle
                .return_result(tool_core::parse_tool_result(&value))
                .map_err(failure)?;
            acknowledge_execution(world, &identity);
        }
        TaskOutput::Append(value) => task.handle.write(value).map_err(failure)?,
        TaskOutput::Replace(value) => task.handle.replace(value).map_err(failure)?,
    }
    Ok(Value::Null)
}

fn handle_list_tasks(
    world: &World,
    identity: LuaExecutionIdentity,
) -> Result<Value, LuaRuntimeError> {
    validate_execution(world, &identity)?;
    let tasks = world
        .get_component::<tool_core::ToolTasks>(identity.source)
        .ok_or_else(|| failure("tasks missing"))?;
    serde_json::to_value(tasks.list_returned()).map_err(failure)
}

fn handle_task_input(
    world: &World,
    identity: LuaExecutionIdentity,
) -> Result<Arc<tokio::sync::Mutex<tool_core::ToolTaskInput>>, LuaRuntimeError> {
    validate_execution(world, &identity)?;
    Ok(world
        .get_component::<tool_core::LuaExecutionTask>(identity.source)
        .ok_or_else(|| failure("execution task missing"))?
        .input
        .clone())
}

pub(crate) fn task_reference(
    value: Value,
) -> Result<tool_resource_core::TaskReference, LuaRuntimeError> {
    match value {
        Value::String(task_id) => Ok(tool_resource_core::TaskReference {
            agent: None,
            task_id,
        }),
        value => serde_json::from_value(value).map_err(failure),
    }
}

fn creator_reference(
    world: &World,
    identity: &LuaExecutionIdentity,
    target: &str,
) -> Result<Value, LuaRuntimeError> {
    validate_execution(world, identity)?;
    let entity = world.entity_by_address(target).map_err(failure)?;
    let agent = world
        .get_component::<agent_core::Agent>(entity)
        .filter(|a| {
            a.workspace() == identity.workspace && a.state() == agent_core::AgentState::Running
        })
        .ok_or_else(|| failure("target Agent is not running in this Workspace"))?;
    let (owner, task_id) = agent.task_owner();
    if super::handler::workspace_of(world, owner).map_err(failure)? != identity.workspace {
        return Err(failure("creator outside Workspace"));
    }
    let handle = world
        .get_component::<tool_core::ToolTasks>(owner)
        .ok_or_else(|| failure("creator missing"))?
        .get(task_id)
        .map_err(failure)?;
    if agent.creator_execution_id() != Some(handle.execution_id())
        || handle.cancel_token().is_cancelled()
        || handle.is_cleanup_complete()
    {
        return Err(failure("creator task closed or replaced"));
    }
    let address = world
        .get_component::<address::Address>(owner)
        .ok_or_else(|| failure("creator address missing"))?;
    serde_json::to_value(tool_core::TaskSource {
        agent: address.as_str().into(),
        task_id: task_id.into(),
        execution_id: handle.execution_id().into(),
    })
    .map_err(failure)
}

// Parse only the operation's own fields. No write operation accepts an address.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct GetData {
    key: String,
    agent: Option<String>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ListData {
    agent: Option<String>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SetData {
    entries: BTreeMap<String, Value>,
    visibility: String,
}
enum DataQuery {
    Get(GetData),
    List(ListData),
    Set(SetData),
    Delete(String),
}
impl DataQuery {
    fn target(&self) -> Option<&str> {
        match self {
            Self::Get(q) => q.agent.as_deref(),
            Self::List(q) => q.agent.as_deref(),
            _ => None,
        }
    }
    fn execute(
        self,
        storage: &storage_core::AgentStorage,
        public_only: bool,
    ) -> Result<Value, LuaRuntimeError> {
        match self {
            Self::Get(q) => {
                let mut fields = serde_json::Map::new();
                if let Some(value) =
                    storage_core::get_agent_data(storage, &q.key, public_only).map_err(failure)?
                {
                    fields.insert("value".into(), value);
                }
                Ok(Value::Object(fields))
            }
            Self::List(_) => serde_json::to_value(
                storage_core::list_agent_data(storage, public_only).map_err(failure)?,
            )
            .map_err(failure),
            Self::Set(q) if !public_only => {
                let visible = match q.visibility.as_str() {
                    "private" => false,
                    "workspace" => true,
                    _ => return Err(failure("invalid Agent data visibility")),
                };
                if q.entries.is_empty() {
                    return Err(failure("empty Agent data batch"));
                }
                storage_core::set_agent_data(
                    storage,
                    q.entries
                        .into_iter()
                        .map(|(k, v)| (k, v, visible))
                        .collect(),
                )
                .map_err(failure)?;
                Ok(Value::Bool(true))
            }
            Self::Delete(key) if !public_only => {
                storage_core::delete_agent_data(storage, &key).map_err(failure)?;
                Ok(Value::Bool(true))
            }
            _ => Err(failure("cannot write another Agent's data")),
        }
    }
}
fn data_target(
    world: &World,
    identity: &LuaExecutionIdentity,
    address: Option<&str>,
) -> Result<(storage_core::AgentStorage, bool), LuaRuntimeError> {
    let own = bound_target(world, identity)?;
    let target = match address {
        None => own,
        Some(a) => world.entity_by_address(a).map_err(failure)?,
    };
    let agent = world
        .get_component::<agent_core::Agent>(target)
        .ok_or_else(|| failure("Agent data unavailable"))?;
    if agent.workspace() != identity.workspace || agent.state() == agent_core::AgentState::Closing {
        return Err(failure("Agent unavailable in this Workspace"));
    }
    let storage = world
        .get_component::<storage_core::AgentStorage>(target)
        .ok_or_else(|| failure("Agent storage missing"))?;
    Ok((storage.clone(), target != own))
}
fn start_data(
    world: &World,
    identity: LuaExecutionIdentity,
    query: DataQuery,
    reply: ServiceReply<Value>,
) {
    let (storage, public_only) = match data_target(world, &identity, query.target()) {
        Ok(target) => target,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    // A cancelled Lua waiter must not orphan an already submitted SQLite write.
    let runtime = world
        .get_resource::<async_runtime_plugin::AsyncRuntimeHandle>()
        .expect("AsyncRuntime missing");
    if let Err(err) = runtime.spawn(async move {
        let result = tokio::task::spawn_blocking(move || {
            if identity.cancel.is_cancelled() {
                return Err(failure("execution cancelled"));
            }
            query.execute(&storage, public_only)
        })
        .await
        .unwrap_or_else(|e| Err(failure(format!("Agent data operation unconfirmed: {e}"))));
        let _ = reply.send(result);
    }) {
        tracing::warn!(error=%err,"Agent data worker unavailable");
    }
}

fn handle_resolve_task(
    world: &World,
    identity: LuaExecutionIdentity,
    target: tool_resource_core::TaskReference,
    finishing: bool,
) -> Result<ToolTaskHandle, LuaRuntimeError> {
    validate_execution(world, &identity)?;
    let entity = if let Some(address) = target.agent {
        let address = address::Address::validate(&address).map_err(failure)?;
        world
            .entity_by_address(address)
            .map_err(|_| failure("task Agent missing"))?
    } else {
        identity.source
    };
    if super::handler::workspace_of(world, entity).map_err(failure)? != identity.workspace {
        return Err(failure("task outside Workspace"));
    }
    let handle = world
        .get_component::<tool_core::ToolTasks>(entity)
        .ok_or_else(|| failure("tasks missing"))?
        .get(&target.task_id)
        .map_err(failure)?;
    if finishing && entity == identity.source && handle.execution_id() == identity.instance {
        handle.cancel();
        identity.cancel.cancel();
        return Err(failure("execution finished"));
    }
    Ok(handle)
}

fn handle_log_targets(
    world: &World,
    identity: LuaExecutionIdentity,
) -> Result<Vec<(storage_core::AgentStorage, Value)>, LuaRuntimeError> {
    validate_execution(world, &identity)?;
    Ok(log_targets(world, &identity.instance).unwrap_or_default())
}

fn handle_agent_info(
    world: &World,
    identity: LuaExecutionIdentity,
    target: String,
) -> Result<Value, LuaRuntimeError> {
    validate_execution(world, &identity)?;
    agent_info(world, &identity, &target)
}

fn handle_agent_data_dir(
    world: &World,
    identity: LuaExecutionIdentity,
    target: String,
) -> Result<Value, LuaRuntimeError> {
    validate_execution(world, &identity)?;
    let address = address::Address::validate(&target).map_err(failure)?;
    let entity = world
        .entity_by_address(address)
        .map_err(|_| failure("Agent data directory target missing"))?;
    let agent = world
        .get_component::<agent_core::Agent>(entity)
        .ok_or_else(|| failure("Agent data directory target missing"))?;
    if agent.workspace() != identity.workspace {
        return Err(failure("Agent data directory target outside Workspace"));
    }
    let storage = world
        .get_component::<storage_core::AgentStorage>(entity)
        .ok_or_else(|| failure("Agent storage missing"))?;
    Ok(json!(storage.data_dir()))
}

fn handle_stop_agent(
    world: &World,
    identity: LuaExecutionIdentity,
    target: String,
) -> Result<(), LuaRuntimeError> {
    validate_execution(world, &identity)?;
    let address = address::Address::validate(&target).map_err(failure)?;
    let entity = world
        .entity_by_address(address)
        .map_err(|_| failure("stop Agent missing"))?;
    let agent = world
        .get_component::<agent_core::Agent>(entity)
        .ok_or_else(|| failure("stop Agent missing"))?;
    if agent.workspace() != identity.workspace {
        return Err(failure("stop target outside Workspace"));
    }
    let (tx, rx) = oneshot::channel::<Result<(), agent_core::AgentError>>();
    // Stop may cancel the caller's own tool task: supervise the original reply externally.
    world
        .get_resource::<async_runtime_plugin::AsyncRuntimeHandle>()
        .expect("AsyncRuntime missing")
        .spawn(async move {
            match rx.await {
                Ok(Ok(_)) => {}
                other => tracing::error!(result=?other,"injected Agent stop failed"),
            }
        })
        .map_err(failure)?;
    world.send_event(agent_core::StopAgent {
        entity,
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    Ok(())
}

fn handle_wait_slot(
    world: &World,
    identity: LuaExecutionIdentity,
    target: String,
) -> Result<Arc<Mutex<agent_core::AgentWakeSlot>>, LuaRuntimeError> {
    validate_execution(world, &identity)?;
    let address = address::Address::validate(&target).map_err(failure)?;
    let entity = world
        .entity_by_address(address)
        .map_err(|_| failure("wait Agent missing"))?;
    if world
        .get_component::<agent_core::Agent>(entity)
        .is_none_or(|agent| agent.workspace() != identity.workspace)
    {
        return Err(failure("wait target outside Workspace"));
    }
    acknowledge_execution(world, &identity);
    Ok(world
        .get_component::<agent_core::Agent>(entity)
        .ok_or_else(|| failure("Agent missing"))?
        .wake_slot())
}

fn handle_failed_handoff(
    world: &World,
    pending: PendingAgentHandoff,
) -> Result<Option<tool_core::TaskChildClose>, LuaRuntimeError> {
    let matches = world
        .query_with::<storage_core::AgentStorage>()
        .result()
        .into_iter()
        .filter(|entity| {
            world
                .get_component::<storage_core::AgentStorage>(*entity)
                .is_some_and(|s| s.same_database(&pending.storage))
        })
        .collect::<Vec<_>>();
    if matches.is_empty() {
        return Ok(None);
    }
    if matches.len() != 1 {
        return Err(failure(
            "ambiguous live storage ownership after failed handoff",
        ));
    }
    let entity = matches[0];
    let agent = world
        .get_component::<agent_core::Agent>(entity)
        .ok_or_else(|| failure("live failed-handoff storage has no Agent owner"))?;
    if agent.parent() != pending.parent
        || agent.task_id() != pending.task_id
        || world
            .get_component::<address::Address>(entity)
            .is_none_or(|a| a.as_str() != pending.address)
    {
        return Err(failure("live failed-handoff storage ownership mismatch"));
    }
    let task = world
        .get_component::<tool_core::ToolTasks>(pending.parent)
        .ok_or_else(|| failure("failed-handoff parent task collection missing"))?
        .get(&pending.task_id)
        .map_err(failure)?;
    task.child_close(entity)
        .map(Some)
        .ok_or_else(|| failure("live failed-handoff Agent has no retained close callback"))
}

fn handle_begin_creation(
    world: &World,
    checked: LuaExecutionIdentity,
    complete: tokio::sync::watch::Receiver<bool>,
) -> Result<Invocation, LuaRuntimeError> {
    validate_execution(world, &checked)?;
    let invocation = world
        .get_resource::<ExecutionBindings>()
        .unwrap()
        .invocations
        .lock()
        .unwrap()
        .get(&checked.instance)
        .cloned()
        .ok_or_else(|| failure("trusted Driver invocation missing"))?;
    world
        .get_resource::<ExecutionBindings>()
        .unwrap()
        .creating
        .lock()
        .unwrap()
        .entry(checked.instance)
        .or_default()
        .push(complete);
    Ok(invocation)
}

fn handle_prepare_creation(
    world: &World,
    checked: LuaExecutionIdentity,
    node: Option<String>,
    alias: Option<String>,
    path: PathBuf,
    original: Value,
) -> Result<PreparedCreation, LuaRuntimeError> {
    validate_execution(world, &checked)?;
    let (task_id, creator) = creator_task(world, checked.source, &checked.instance)?;
    let workspace = world
        .get_component::<workspace_core::Workspace>(checked.workspace)
        .ok_or_else(|| failure("Workspace missing"))?;
    if workspace.state != workspace_core::WorkspaceState::Running {
        return Err(failure("Workspace is not running"));
    }
    let database = workspace.database.clone();
    let root = world
        .get_component::<agent_core::Agent>(checked.source)
        .map(|a| a.project_root().to_owned())
        .unwrap_or_else(|| workspace.project_root.clone());
    let key = match &node {
        Some(node) => node.clone(),
        None => database.temporary_operation_key().map_err(failure)?,
    };
    let operation = Arc::new(database.try_operation(&key).map_err(failure)?);
    let record = database
        .prepare_agent(
            &operation,
            checked.address.clone(),
            node,
            alias,
            path,
            original,
        )
        .map_err(failure)?;
    let address = format!(
        "{}/{}",
        checked.address.trim_end_matches('/'),
        record.runtime_name
    );
    if world.entity_by_address(&address).is_ok() {
        return Err(failure("Agent node already running or closing"));
    }
    Ok(PreparedCreation {
        database,
        operation,
        record,
        creator,
        task_id,
        parent: checked.source,
        root,
    })
}

fn handle_start_agent(
    world: &World,
    checked: LuaExecutionIdentity,
    task: ToolTaskHandle,
    task_id: String,
    address: String,
    project_root: PathBuf,
    ui_path: PathBuf,
    storage: storage_core::AgentStorage,
    tx: oneshot::Sender<Result<agent_core::AgentHandle, agent_core::AgentError>>,
) -> Result<(), LuaRuntimeError> {
    validate_execution(world, &checked)?;
    if task.cancel_token().is_cancelled() {
        return Err(failure("creator cancelled"));
    }
    world.send_event(agent_core::StartAgent {
        workspace: checked.workspace,
        parent: checked.source,
        task_id,
        address: address.clone(),
        project_root,
        ui_path,
        persistence: storage,
        reply: Arc::new(Mutex::new(Some(tx))),
    });
    Ok(())
}

fn handle_bind_agent(
    world: &World,
    entity: core_plugin::Entity,
    execution: String,
    expected_task: ToolTaskHandle,
    parent: core_plugin::Entity,
    task_id: String,
    driver_bound: Arc<std::sync::atomic::AtomicBool>,
) -> Result<Value, LuaRuntimeError> {
    let agent = world
        .get_component::<agent_core::Agent>(entity)
        .ok_or_else(|| failure("created Agent missing"))?;
    if agent.parent() != parent
        || agent.task_id() != task_id
        || agent.creator_execution_id() != Some(expected_task.execution_id())
        || expected_task.execution_id() != execution
    {
        return Err(failure("created Agent binding mismatch"));
    }
    let storage = world
        .get_component::<storage_core::AgentStorage>(entity)
        .cloned()
        .ok_or_else(|| failure("created storage missing"))?;
    let registry = world.get_resource::<ExecutionBindings>().unwrap();
    registry
        .diagnostics
        .lock()
        .unwrap()
        .entry(execution)
        .or_default()
        .insert(
            next(),
            MonitoredAgent {
                entity,
                session: agent.instance().into(),
                storage,
            },
        );
    let address = world
        .get_component::<address::Address>(entity)
        .ok_or_else(|| failure("Agent address missing"))?
        .as_str();
    if expected_task.cancel_token().is_cancelled() {
        return Err(failure("creator cancelled during handoff"));
    }
    driver_bound.store(true, std::sync::atomic::Ordering::Release);
    Ok(json!({"address":address}))
}

fn handle_take_creations(
    world: &World,
    execution: String,
) -> Result<Vec<tokio::sync::watch::Receiver<bool>>, LuaRuntimeError> {
    Ok(world
        .get_resource::<ExecutionBindings>()
        .unwrap()
        .creating
        .lock()
        .unwrap()
        .remove(&execution)
        .unwrap_or_default())
}

fn handle_remove_bindings(world: &World, execution: String) -> Result<(), LuaRuntimeError> {
    let state = world.get_resource::<ExecutionBindings>().unwrap();
    state.diagnostics.lock().unwrap().remove(&execution);
    state.invocations.lock().unwrap().remove(&execution);
    Ok(())
}

fn handle_execution_owner(
    world: &World,
    checked: LuaExecutionIdentity,
) -> Result<ToolTaskHandle, LuaRuntimeError> {
    creator_task(world, checked.source, &checked.instance).map(|(_, h)| h)
}

async fn invoke(
    sender: Arc<RuntimeEventSender>,
    identity: LuaExecutionIdentity,
    method: String,
    arguments: Value,
) -> Result<Value, LuaRuntimeError> {
    if method == "execution_finished" {
        return finish_execution(sender, identity, arguments).await;
    }
    if identity.cancel.is_cancelled() {
        return Err(failure("Lua execution cancelled"));
    }
    match method.as_str() {
        "workspace_agents" => request!(sender, WorkspaceAgents { identity }),
        "agent_creator" => {
            let target = serde_json::from_value(arguments).map_err(failure)?;
            request!(sender, Creator { identity, target })
        }
        "agent_get_data" | "agent_list_data" | "agent_set_data" | "agent_delete_data" => {
            let query = match method.as_str() {
                "agent_get_data" => {
                    DataQuery::Get(serde_json::from_value(arguments).map_err(failure)?)
                }
                "agent_list_data" => {
                    DataQuery::List(serde_json::from_value(arguments).map_err(failure)?)
                }
                "agent_set_data" => {
                    DataQuery::Set(serde_json::from_value(arguments).map_err(failure)?)
                }
                _ => DataQuery::Delete(serde_json::from_value(arguments).map_err(failure)?),
            };
            request!(sender, AgentData { identity, query })
        }
        "task_wait_closed" => {
            let peer: tool_core::TaskSource = serde_json::from_value(arguments).map_err(failure)?;
            if peer.execution_id == identity.instance {
                return Err(failure("cannot wait for the current task"));
            }
            let cancel = identity.cancel.clone();
            let target = tool_resource_core::TaskReference {
                agent: Some(peer.agent),
                task_id: peer.task_id,
            };
            let finishing = false;
            let handle = request!(
                sender,
                ResolveTask {
                    identity,
                    target,
                    finishing
                }
            )?;
            if handle.execution_id() != peer.execution_id {
                return Err(failure("target task was replaced"));
            }
            tokio::select! {biased;_=cancel.cancelled()=>Err(failure("execution cancelled")),_=handle.wait_closed()=>Ok(Value::Bool(true))}
        }
        "tools_register" => {
            let registration: tool_resource_core::RegisterToolsRequest =
                serde_json::from_value(arguments).map_err(failure)?;
            let checked = identity.clone();
            let source = identity.source;
            let weak = Arc::downgrade(&sender);
            let task = request!(sender, RegistrationTask { checked })?;
            super::handler::register_from_execution(
                weak,
                source,
                identity.instance,
                task,
                registration,
            )
            .await
            .map_err(failure)?;
            Ok(Value::Null)
        }
        "task_return_result" | "task_append_output" | "task_replace_output" => {
            let output = match method.as_str() {
                "task_return_result" => TaskOutput::Return(arguments),
                "task_append_output" => TaskOutput::Append(arguments),
                _ => TaskOutput::Replace(arguments),
            };
            request!(sender, PublishOutput { identity, output })
        }
        "task_list" => {
            if !arguments.is_null() {
                return Err(failure("task.list takes no arguments"));
            }
            request!(sender, ListTasks { identity })
        }
        "task_receive" => {
            let cancel = identity.cancel.clone();
            let input = request!(sender, TaskInput { identity })?;
            tokio::select! {biased;_=cancel.cancelled()=>Err(failure("execution cancelled")),value=async{input.lock().await.recv_from().await}=>value.map(|(value,source)|json!({"value":value,"source":source})).ok_or_else(||failure("execution mailbox closed"))}
        }
        "task_read_output" | "task_send" | "task_finish" => {
            let caller_cancel = identity.cancel.clone();
            let mut arguments = arguments;
            let mut source = None;
            let target = if method == "task_send" {
                let include = arguments
                    .get("with_source")
                    .and_then(Value::as_bool)
                    .ok_or_else(|| failure("missing task source selection"))?;
                if include {
                    let checked = identity.clone();
                    source = Some(request!(sender, OwnTask { checked })?);
                }
                task_reference(arguments["target"].take())?
            } else {
                task_reference(arguments.take())?
            };
            let finishing = method == "task_finish";
            let target_handle = request!(
                sender,
                ResolveTask {
                    identity,
                    target,
                    finishing
                }
            )?;
            match method.as_str() {
                "task_read_output" => {
                    serde_json::to_value(target_handle.read().map_err(failure)?).map_err(failure)
                }
                "task_send" => {
                    let expected: Option<String> =
                        serde_json::from_value(arguments["expected"].take()).map_err(failure)?;
                    super::handler::send_input(
                        &target_handle,
                        expected.as_deref(),
                        arguments["value"].take(),
                        source,
                    )
                    .map_err(failure)
                }
                _ => {
                    let finished = target_handle.finish();
                    tokio::select! {biased;_=caller_cancel.cancelled()=>Err(failure("caller cancelled while finishing target task")),result=finished=>{result.map_err(failure)?;Ok(Value::Null)}}
                }
            }
        }
        "execution_log" => {
            let mut record: storage_core::AgentLogRecord =
                serde_json::from_value(arguments).map_err(failure)?;
            record.source = storage_core::AgentLogSource::Driver;
            let mut trusted = record.context_json.take().unwrap_or_else(|| json!({}));
            let values = trusted
                .as_object_mut()
                .ok_or_else(|| failure("log context must be object"))?;
            values.insert("instance".into(), json!(identity.instance));
            values.insert("source_address".into(), json!(identity.address));
            record.context_json = Some(trusted);
            let agents = request!(sender, LogTargets { identity })?;
            let count = agents.len();
            for (storage, context) in agents {
                let mut record = record.clone();
                let mut full = record.context_json.take().unwrap_or_else(|| json!({}));
                full.as_object_mut()
                    .ok_or_else(|| failure("log context must be object"))?
                    .extend(context.as_object().unwrap().clone());
                record.context_json = Some(full);
                tokio::task::spawn_blocking(move || {
                    storage_core::append_agent_log(&storage, record)
                })
                .await
                .map_err(failure)?
                .map_err(failure)?;
            }
            Ok(json!(count))
        }
        "agent_info" => {
            let target = arguments
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| failure("agent.info requires an Agent address"))?
                .to_owned();
            request!(sender, AgentInfo { identity, target })
        }
        "agent_data_dir" => {
            let target = arguments
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| failure("agent.data_dir requires an Agent address"))?
                .to_owned();
            request!(sender, AgentDataDir { identity, target })
        }
        "agent_stop" => {
            let target = arguments
                .as_str()
                .ok_or_else(|| failure("agent.stop requires Agent address"))?
                .to_owned();
            request!(sender, StopAgent { identity, target })?;
            Ok(json!({}))
        }
        "agent_create" => create_agent(sender, identity, arguments).await,
        "wait" => {
            let target = arguments
                .as_str()
                .ok_or_else(|| failure("wait requires Agent address"))?
                .to_owned();
            let cancel = identity.cancel.clone();
            let slot = request!(sender, WaitSlot { identity, target })?;
            tokio::select! {biased;_=cancel.cancelled()=>Err(failure("wait cancelled")),result=agent_core::AgentWakeSlot::wait(slot)=>{result.map_err(failure)?;Ok(Value::Null)}}
        }
        _ => Err(failure(format!("unknown Lua host operation {method}"))),
    }
}
fn agent_info(
    world: &World,
    identity: &LuaExecutionIdentity,
    target: &str,
) -> Result<Value, LuaRuntimeError> {
    let entity = world.entity_by_address(target).map_err(failure)?;
    let agent = world
        .get_component::<agent_core::Agent>(entity)
        .ok_or_else(|| failure("agent.info target is not an Agent"))?;
    if agent.workspace() != identity.workspace {
        return Err(failure("agent.info target outside Workspace"));
    }
    let required_address = |entity| {
        world
            .get_component::<address::Address>(entity)
            .map(|value| value.as_str().to_owned())
            .ok_or_else(|| failure("agent.info related entity address missing"))
    };
    let address = required_address(entity)?;
    let workspace = required_address(agent.workspace())?;
    let parent = required_address(agent.parent())?;
    let inference = world.get_component::<inference_core::AgentInferenceConfig>(entity);
    let parameters = inference.map(|config| config.parameters.clone());
    let model = parameters.as_ref().and_then(|parameters| {
        world
            .get_resource::<inference_core::ModelRoutes>()?
            .get(&parameters.model)
            .map(|route| {
                json!({
                    "id": parameters.model,
                    "model": route.model,
                    "provider": route.provider,
                    "api_type": route.api_type,
                    "context_window_tokens": route.context_window_tokens,
                    "thinking": route.thinking,
                    "reasoning_effort": route.reasoning_effort,
                })
            })
    });
    let tools = world
        .get_component::<tool_resource_core::Tools>(entity)
        .into_iter()
        .flat_map(tool_resource_core::Tools::iter)
        .map(|(alias, entry)| {
            json!({
                "alias": alias,
                "script_path": entry.script_path,
                "description": entry.description,
                "input_schema": entry.input_schema,
                "owner_task_id": entry.owner_task_id,
                "binding": entry.binding,
            })
        })
        .collect::<Vec<_>>();
    let wrappers = world
        .get_component::<wrapper_resource_core::Wrappers>(entity)
        .into_iter()
        .flat_map(wrapper_resource_core::Wrappers::iter)
        .map(|(alias, path)| json!({"alias": alias, "path": path}))
        .collect::<Vec<_>>();
    let wrapper = world
        .get_component::<wrapper_resource_core::SelectedWrapper>(entity)
        .and_then(|selected| selected.alias.clone());
    let data_dir = world
        .get_component::<storage_core::AgentStorage>(entity)
        .map(|storage| storage.data_dir().to_owned());
    let state = match agent.state() {
        agent_core::AgentState::Starting => "starting",
        agent_core::AgentState::Running => "running",
        agent_core::AgentState::Closing => "closing",
    };
    Ok(json!({
        "address": address,
        "workspace": workspace,
        "parent": parent,
        "task_id": agent.task_id(),
        "project_root": agent.project_root(),
        "state": state,
        "driver_state": agent.driver_state(),
        "turn": agent.turn(),
        "inference": parameters,
        "model": model,
        "tools": tools,
        "wrappers": wrappers,
        "wrapper": wrapper,
        "data_dir": data_dir,
    }))
}

fn next() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
fn acknowledge_execution(world: &World, identity: &LuaExecutionIdentity) {
    if let Some(vm) = world.get_component::<lua_runtime_core::DriverLuaVm>(identity.source) {
        if vm.instance.start_id == identity.instance {
            if let Some(sender) = vm.ready.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = sender.send(Ok(()));
            }
        }
    }
}

fn validate_execution(
    world: &World,
    identity: &LuaExecutionIdentity,
) -> Result<(), LuaRuntimeError> {
    if identity.cancel.is_cancelled()
        || !world.is_alive(identity.source)
        || world
            .get_component::<address::Address>(identity.source)
            .is_none_or(|address| address.as_str() != identity.address)
    {
        return Err(failure("Lua execution is closed or replaced"));
    }
    let current = if identity.instance.starts_with("task-instance:") {
        world
            .get_component::<tool_core::ToolTasks>(identity.source)
            .is_some_and(|tasks| {
                tasks.list().iter().any(|(_, handle)| {
                    handle.execution_id() == identity.instance
                        && !handle.cancel_token().is_cancelled()
                        && !handle.is_cleanup_complete()
                })
            })
    } else {
        world
            .get_component::<lua_runtime_core::DriverLuaVm>(identity.source)
            .is_some_and(|vm| {
                vm.instance.start_id == identity.instance && !vm.cancel.is_cancelled()
            })
    };
    if !current {
        return Err(failure("Lua execution identity is stale"));
    }
    Ok(())
}

#[derive(Clone)]
struct MonitoredAgent {
    entity: core_plugin::Entity,
    session: String,
    storage: storage_core::AgentStorage,
}
#[derive(Clone)]
struct Invocation {
    source: core_plugin::Entity,
    workspace: Option<core_plugin::Entity>,
    address: Option<String>,
    owner_session: Option<String>,
    driver_bound: Arc<std::sync::atomic::AtomicBool>,
    task_id: String,
    path: Arc<Mutex<PathBuf>>,
    arguments: Value,
}
#[derive(Default)]
struct ExecutionBindings {
    invocations: Mutex<HashMap<String, Invocation>>,
    diagnostics: Arc<Mutex<HashMap<String, BTreeMap<u64, MonitoredAgent>>>>,
    creating: Mutex<HashMap<String, Vec<tokio::sync::watch::Receiver<bool>>>>,
}
impl core_plugin::Resource for ExecutionBindings {}

pub(crate) type MessageRoute = (
    execution_core::ExecutionGateway,
    execution_core::ExecutionSource,
    core_plugin::Entity,
    String,
);

pub(crate) fn message_route(
    world: &World,
    identity: LuaExecutionIdentity,
) -> Result<MessageRoute, LuaRuntimeError> {
    let target = bound_target(world, &identity)?;
    let agent = world
        .get_component::<agent_core::Agent>(target)
        .ok_or_else(|| failure("Agent missing"))?;
    let source = execution_core::ExecutionSource::Entity {
        entity: identity.source,
        address: identity.address,
        instance: Some(identity.instance),
    };
    let gateway = world
        .get_resource::<execution_core::ExecutionGateway>()
        .cloned()
        .ok_or_else(|| failure("message gateway unavailable"))?;
    Ok((gateway, source, target, agent.instance().into()))
}
fn bound_target(
    world: &World,
    identity: &LuaExecutionIdentity,
) -> Result<core_plugin::Entity, LuaRuntimeError> {
    use agent_core::{Agent, AgentState};
    validate_execution(world, identity)?;
    let owner = identity.source;
    if world.entity_by_address(&identity.address).ok() != Some(owner)
        || !world.is_alive(identity.workspace)
        || !world
            .get_component::<workspace_core::Workspace>(identity.workspace)
            .is_some_and(|w| w.state == workspace_core::WorkspaceState::Running)
        || world
            .get_component::<Agent>(owner)
            .is_some_and(|a| a.state() == AgentState::Closing)
    {
        return Err(failure("message source or Workspace is closed"));
    }
    let registry = world
        .get_resource::<ExecutionBindings>()
        .ok_or_else(|| failure("bindings unavailable"))?;
    let invocations = registry.invocations.lock().unwrap();
    let invocation = invocations
        .get(&identity.instance)
        .ok_or_else(|| failure("message invocation missing"))?;
    if invocation.source != owner
        || invocation.workspace != Some(identity.workspace)
        || invocation.address.as_deref() != Some(identity.address.as_str())
        || invocation.owner_session.as_deref()
            != world.get_component::<Agent>(owner).map(Agent::instance)
    {
        return Err(failure("message source has changed"));
    }
    let bindings = registry.diagnostics.lock().unwrap();
    let bound = match bindings.get(&identity.instance) {
        Some(entries) if entries.len() == 1 => entries.values().next(),
        Some(_) => return Err(failure("ambiguous message target")),
        None => None,
    };
    let target = bound.map_or(owner, |binding| binding.entity);
    let agent = world
        .get_component::<Agent>(target)
        .filter(|a| {
            world.is_alive(target)
                && a.workspace() == identity.workspace
                && a.state() != AgentState::Closing
        })
        .ok_or_else(|| failure("no live message target in Workspace"))?;
    if let Some(binding) = bound {
        if agent.instance() != binding.session
            || agent.parent() != owner
            || agent.task_id() != invocation.task_id
            || !world
                .get_component::<storage_core::AgentStorage>(target)
                .is_some_and(|s| s.is_open() && s.same_database(&binding.storage))
        {
            return Err(failure("bound Agent is closed or replaced"));
        }
    }
    Ok(target)
}
pub(crate) fn register_invocation(
    world: &World,
    handle: &tool_core::ToolTaskHandle,
    task_id: &str,
    source: core_plugin::Entity,
    path: &std::path::Path,
    arguments: &Value,
) -> (Arc<Mutex<PathBuf>>, Arc<std::sync::atomic::AtomicBool>) {
    let driver_bound = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let path = Arc::new(Mutex::new(path.to_path_buf()));
    world
        .get_resource::<ExecutionBindings>()
        .expect("Lua services installed")
        .invocations
        .lock()
        .unwrap()
        .insert(
            handle.execution_id().into(),
            Invocation {
                source,
                workspace: crate::handler::workspace_of(world, source).ok(),
                address: world
                    .get_component::<address::Address>(source)
                    .map(|a| a.as_str().into()),
                owner_session: world
                    .get_component::<agent_core::Agent>(source)
                    .map(|a| a.instance().into()),
                driver_bound: driver_bound.clone(),
                task_id: task_id.into(),
                path: path.clone(),
                arguments: arguments.clone(),
            },
        );
    (path, driver_bound)
}
fn tool_failure(message: impl ToString) -> tool_core::ToolError {
    tool_core::ToolError::new(tool_core::ToolErrorKind::CleanupFailed, message.to_string())
}
fn creator_task(
    world: &World,
    source: core_plugin::Entity,
    instance: &str,
) -> Result<(String, tool_core::ToolTaskHandle), LuaRuntimeError> {
    world
        .get_component::<tool_core::ToolTasks>(source)
        .and_then(|tasks| {
            tasks
                .list()
                .into_iter()
                .find(|(_, h)| h.execution_id() == instance)
        })
        .ok_or_else(|| failure("Agent creator task missing"))
}
pub(crate) fn log_targets(
    world: &World,
    execution: &str,
) -> Option<Vec<(storage_core::AgentStorage, Value)>> {
    let registry = world.get_resource::<ExecutionBindings>()?;
    let bindings = registry.diagnostics.lock().unwrap();
    let agents = bindings.get(execution)?;
    Some(
        agents
            .values()
            .filter_map(|bound| {
                let agent = world.get_component::<agent_core::Agent>(bound.entity)?;
                let address = world.get_component::<address::Address>(bound.entity)?;
                let storage = world.get_component::<storage_core::AgentStorage>(bound.entity)?;
                if agent.instance() != bound.session
                    || !storage.same_database(&bound.storage)
                    || !storage.is_open()
                {
                    return None;
                }
                Some((
                    storage.clone(),
                    json!({"agent":address.as_str(),"turn":agent.turn()}),
                ))
            })
            .collect(),
    )
}
struct CreationDone(tokio::sync::watch::Sender<bool>);
impl Drop for CreationDone {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArguments {
    node_name: Option<String>,
    alias: Option<String>,
    project_root: String,
    config_path: String,
    ui_path: String,
}
struct PreparedCreation {
    database: workspace_core::WorkspaceDatabase,
    operation: Arc<workspace_core::WorkspaceOperation>,
    record: workspace_core::WorkspaceAgent,
    creator: tool_core::ToolTaskHandle,
    task_id: String,
    parent: core_plugin::Entity,
    root: PathBuf,
}
#[derive(Clone)]
struct PendingAgentHandoff {
    world: std::sync::Weak<RuntimeEventSender>,
    address: String,
    parent: core_plugin::Entity,
    task_id: String,
    storage: storage_core::AgentStorage,
}
struct Compensation {
    pending_handoff: Option<PendingAgentHandoff>,
    agent: Option<agent_core::AgentHandle>,
    storage: Option<storage_core::AgentStorage>,
    directory: PathBuf,
    remove_directory: bool,
    operation: Option<Arc<workspace_core::WorkspaceOperation>>,
}
async fn compensate(state: Arc<Mutex<Compensation>>) -> Result<(), tool_core::ToolError> {
    let pending = state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pending_handoff
        .clone();
    if let Some(pending) = pending {
        let sender = pending
            .world
            .upgrade()
            .ok_or_else(|| tool_failure("World unavailable while checking failed Agent handoff"))?;
        let close = request!(sender, FailedHandoff { pending }).map_err(tool_failure)?;
        if let Some(close) = close {
            close().await?;
        }
        state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_handoff = None;
    }
    let agent = state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .agent
        .clone();
    if let Some(agent) = agent {
        agent.close().await.map_err(tool_failure)?;
        state.lock().unwrap_or_else(|e| e.into_inner()).agent = None;
    }
    tokio::task::spawn_blocking(move || {
        let mut state = state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(storage) = &state.storage {
            storage_core::close_storage(storage).map_err(tool_failure)?;
        }
        state.storage = None;
        if state.remove_directory {
            // Directory is exactly the candidate returned by WorkspaceDatabase::agent_directory.
            let target = state.directory.clone();
            if !target.is_absolute() {
                return Err(tool_failure("cleanup directory is not absolute"));
            }
            match std::fs::remove_dir_all(&target) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(tool_failure(e)),
            }
            state.remove_directory = false;
        }
        state.operation = None;
        Ok(())
    })
    .await
    .map_err(tool_failure)?
}
async fn create_agent(
    sender: Arc<RuntimeEventSender>,
    identity: LuaExecutionIdentity,
    arguments: Value,
) -> Result<Value, LuaRuntimeError> {
    let args: CreateArguments = serde_json::from_value(arguments).map_err(failure)?;
    let checked = identity.clone();
    let (done, complete) = tokio::sync::watch::channel(false);
    // Cancellation can drop this future while BeginCreation's reply is in flight.
    let done = CreationDone(done);
    let invocation = request!(sender, BeginCreation { checked, complete })?;
    let (tx, rx) = oneshot::channel();
    tokio::spawn(async move {
        let _done = done;
        let result =
            std::panic::AssertUnwindSafe(create_supervised(sender, identity, args, invocation))
                .catch_unwind()
                .await
                .unwrap_or_else(|_| Err(failure("Agent creation supervisor panicked")));
        let _ = tx.send(result);
    });
    rx.await.map_err(failure)?
}
async fn create_supervised(
    sender: Arc<RuntimeEventSender>,
    identity: LuaExecutionIdentity,
    args: CreateArguments,
    invocation: Invocation,
) -> Result<Value, LuaRuntimeError> {
    if let Some(declared) = invocation
        .arguments
        .get("node_name")
        .filter(|v| !v.is_null())
    {
        if declared.as_str() != args.node_name.as_deref() {
            return Err(failure("Driver node_name differs from requested node"));
        }
    }
    let checked = identity.clone();
    let node = args.node_name.clone();
    let alias = args.alias.clone();
    let path = invocation
        .path
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let original = invocation.arguments;
    let prepared = request!(
        sender,
        PrepareCreation {
            checked,
            node,
            alias,
            path,
            original
        }
    )?;
    let directory = prepared
        .database
        .agent_directory(&prepared.record)
        .map_err(failure)?;
    let cleanup = Arc::new(Mutex::new(Compensation {
        pending_handoff: None,
        agent: None,
        storage: None,
        directory: directory.clone(),
        remove_directory: false,
        operation: Some(prepared.operation.clone()),
    }));
    let worker_cleanup = cleanup.clone();
    let database = prepared.database.clone();
    let operation = prepared.operation.clone();
    let record = prepared.record.clone();
    let root = prepared.root;
    use lua_runtime_core::host::path::native_separators;
    let project = native_separators(&args.project_root);
    let config = native_separators(&args.config_path);
    let preparation = tokio::task::spawn_blocking(move || {
        let root = std::fs::canonicalize(root).map_err(failure)?;
        if !project.is_absolute() {
            return Err(failure("Agent project_root must be absolute"));
        }
        let project = std::fs::canonicalize(project).map_err(failure)?;
        if !project.is_dir() || !project.starts_with(&root) {
            return Err(failure(
                "Agent project_root outside actual parent work scope",
            ));
        }
        let existing = database.agent_by_id(&record.id).is_ok();
        if !existing {
            std::fs::create_dir(&directory).map_err(failure)?;
            worker_cleanup.lock().unwrap().remove_directory = true;
        } else if !directory.is_dir() {
            std::fs::create_dir(&directory).map_err(failure)?;
        }
        let real = std::fs::canonicalize(&directory).map_err(failure)?;
        if real != directory {
            return Err(failure("Agent persistence directory is a symlink"));
        }
        let settings = directory.join("setting.toml");
        let defaults = if settings.exists() {
            String::new()
        } else {
            std::fs::read_to_string(config).map_err(failure)?
        };
        let storage =
            storage_core::open_storage(&directory.join("state.sqlite"), &settings, &defaults)
                .map_err(failure)?;
        worker_cleanup.lock().unwrap().storage = Some(storage.clone());
        if let Err(commit_error) = database.commit_agent(&operation, record.clone()) {
            match database.agent_by_id(&record.id) {
                Ok(_) => worker_cleanup.lock().unwrap().remove_directory = false,
                Err(error) if error.kind == workspace_core::WorkspaceErrorKind::Missing => {}
                Err(_) => worker_cleanup.lock().unwrap().remove_directory = false,
            }
            return Err(failure(commit_error));
        }
        worker_cleanup.lock().unwrap().remove_directory = false;
        Ok((
            storage,
            project,
            format!(
                "{}/{}",
                record.parent_node.trim_end_matches('/'),
                record.runtime_name
            ),
        ))
    })
    .await
    .map_err(failure)
    .and_then(|r| r);
    let result = async {
        let (storage, project_root, address) = preparation?;
        cleanup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_handoff = Some(PendingAgentHandoff {
            world: Arc::downgrade(&sender),
            address: address.clone(),
            parent: prepared.parent,
            task_id: prepared.task_id.clone(),
            storage: storage.clone(),
        });
        let (tx, rx) = oneshot::channel();
        let checked = identity.clone();
        let task = prepared.creator.clone();
        let task_id = prepared.task_id.clone();
        let ui_path = native_separators(&args.ui_path);
        request!(
            sender,
            StartAgent {
                checked,
                task,
                task_id,
                address,
                project_root,
                ui_path,
                storage,
                tx
            }
        )?;
        let handle = rx.await.map_err(failure)?.map_err(failure)?;
        {
            let mut cleanup = cleanup.lock().unwrap_or_else(|e| e.into_inner());
            cleanup.agent = Some(handle.clone());
            cleanup.pending_handoff = None;
        }
        // Agent System already bound this exact handle before replying.
        if identity.cancel.is_cancelled() {
            handle.close().await.map_err(failure)?;
            return Err(failure("Agent creator cancelled"));
        }
        let entity = handle.entity();
        let execution = identity.instance.clone();
        let expected_task = prepared.creator.clone();
        let parent = prepared.parent;
        let task_id = invocation.task_id;
        let driver_bound = invocation.driver_bound;
        let info = request!(
            sender,
            BindAgent {
                entity,
                execution,
                expected_task,
                parent,
                task_id,
                driver_bound
            }
        );
        if info.is_err() {
            handle.close().await.map_err(failure)?;
        }
        info
    }
    .await;
    if result.is_err() {
        if let Err(close) = compensate(cleanup.clone()).await {
            let retry = cleanup.clone();
            prepared
                .creator
                .retain_cleanup(Arc::new(move || {
                    let retry = retry.clone();
                    Box::pin(compensate(retry))
                }))
                .map_err(failure)?;
            return Err(failure(format!(
                "Agent creation failed; storage cleanup retained: {close}"
            )));
        }
    } else {
        cleanup.lock().unwrap().operation = None;
    }
    result
}
pub(crate) async fn finish_task(
    sender: Arc<RuntimeEventSender>,
    handle: tool_core::ToolTaskHandle,
) -> Result<(), tool_core::ToolError> {
    let execution = handle.execution_id().to_owned();
    let mut pending = request!(sender, TakeCreations { execution }).map_err(tool_failure)?;
    for watch in &mut pending {
        while !*watch.borrow_and_update() {
            watch.changed().await.map_err(tool_failure)?;
        }
    }
    let execution = handle.execution_id().to_owned();
    request!(sender, RemoveBindings { execution }).map_err(tool_failure)?;
    Ok(())
}
async fn finish_execution(
    sender: Arc<RuntimeEventSender>,
    identity: LuaExecutionIdentity,
    _diagnostic: Value,
) -> Result<Value, LuaRuntimeError> {
    let checked = identity.clone();
    let handle = request!(sender, ExecutionOwner { checked })?;
    finish_task(sender, handle.clone()).await.map_err(failure)?;
    handle.close_registrations();
    handle.finish_children().await.map_err(failure)?;
    handle.retry_cleanups().await.map_err(failure)?;
    Ok(json!({}))
}
