mod diagnostics;
#[path = "message.rs"]
mod message;
use diagnostics::*;
use lua_runtime_core::host::{self, data, process};
use storage_core::{AgentLogLevel, AgentLogRecord, AgentLogSource, AgentStorage};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use address::WorldAddressExt;
use agent_core::{Agent, AgentState};
use app_runtime_plugin::RuntimeEventSender;
use async_runtime_plugin::{AsyncRuntimeHandle, Reply};
use core_plugin::{Entity, Event, World};
use futures_util::{FutureExt, StreamExt};
use mlua::{HookTriggers, Lua, LuaSerdeExt, Value as LuaValue, VmState};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tool_core::{
    parse_tool_result, ToolConfiguration, ToolError, ToolErrorKind as Kind, ToolExecuteRequest,
    ToolTaskHandle, ToolTasks,
};
use tool_resource_core::{RegisterToolsRequest, RegistrationId, TaskReference, ToolEntry, Tools};
use workspace_core::Workspace;
use wrapper_resource_core::{read_wrapper, SelectedWrapper, WrapperReadLimits, Wrappers};

use crate::types::{
    HostFrame, HostWire, NoExternalSchema, RunnerFrame, RunnerRequest, RunnerWire, SharedBridge,
    ToolContext, ToolExecutionContext, WorkerBridge,
};
use crate::ToolPlugin;

fn error(kind: Kind, message: impl Into<String>) -> ToolError {
    ToolError::new(kind, message)
}

fn observe_tasks(world: &World, owner: core_plugin::Entity) {
    if let (Some(observer), Some(address), Some(tasks)) = (
        world
            .get_resource::<ToolPlugin>()
            .and_then(|p| p.observe_tasks.as_ref()),
        world.get_component::<address::Address>(owner),
        world.get_component::<ToolTasks>(owner),
    ) {
        observer(owner, address.as_str().to_owned(), tasks);
    }
}

pub(crate) fn handle_tool_execute(world: &mut World, event: ToolExecuteRequest) {
    use crate::types::ToolInvocation;
    let (request, path, registered, reply) = match event {
        ToolExecuteRequest::Registered {
            id,
            agent,
            turn,
            alias,
            call_id,
            arguments,
            reply,
        } => (
            ToolInvocation {
                id,
                agent,
                turn,
                alias,
                call_id,
                arguments,
            },
            None,
            true,
            reply,
        ),
        ToolExecuteRequest::Path {
            initiator,
            path,
            arguments,
            reply,
        } => {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let id = format!(
                "tool-path:{}:{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            );
            (
                ToolInvocation {
                    id: id.clone(),
                    agent: initiator,
                    turn: None,
                    alias: path.to_string_lossy().into_owned(),
                    call_id: id,
                    arguments,
                },
                Some(path),
                false,
                reply,
            )
        }
    };
    let Some(reply) = reply.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    if registered
        && !world
            .get_component::<Agent>(request.agent)
            .is_some_and(|agent| {
                world.is_alive(request.agent)
                    && matches!(agent.state(), AgentState::Starting | AgentState::Running)
                    && request.turn.as_ref().is_none_or(|turn| {
                        !turn.is_empty()
                            && agent.state() == AgentState::Running
                            && agent.turn().as_ref() == Some(turn)
                    })
            })
    {
        let _ = reply.send(Ok(tool_core::ToolExecuteResponse::aborted(
            request.call_id,
            request.alias,
        )));
        return;
    }
    let prepared = (|| {
        if !world.is_alive(request.agent) {
            return Err(error(Kind::AgentMissing, "initiator missing"));
        }
        if request.id.trim().is_empty()
            || request.call_id.trim().is_empty()
            || request.alias.trim().is_empty()
        {
            return Err(error(
                Kind::InvalidRequest,
                "request id, call id and alias must be nonempty",
            ));
        }
        let config = world
            .get_resource::<ToolPlugin>()
            .expect("ToolPlugin missing")
            .clone();
        let tasks = world
            .get_component::<ToolTasks>(request.agent)
            .cloned()
            .ok_or_else(|| error(Kind::TaskMissing, "ToolTasks missing"))?;
        if !tasks.is_accepting() {
            return Err(error(Kind::Closed, "initiator no longer accepts tasks"));
        }
        let tool_entry = if let Some(path) = path {
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(error(
                    Kind::InvalidRequest,
                    "tool path must be absolute without traversal",
                ));
            }
            ToolEntry {
                script_path: path,
                description: String::new(),
                input_schema: json!({}),
                owner_task_id: None,
                owner_agent: None,
                binding: None,
            }
        } else {
            let entry = world
                .get_component::<Tools>(request.agent)
                .and_then(|tools| tools.get(&request.alias))
                .cloned()
                .ok_or_else(|| error(Kind::AliasMissing, "tool alias is not registered"))?;
            validate_arguments(&entry.input_schema, &request.arguments)?;
            entry
        };
        let wrapper_path = world
            .get_component::<SelectedWrapper>(request.agent)
            .and_then(|s| s.alias.as_deref())
            .map(|alias| {
                world
                    .get_component::<Wrappers>(request.agent)
                    .and_then(|s| s.get(alias))
                    .map(Path::to_owned)
                    .ok_or_else(|| error(Kind::AliasMissing, "selected wrapper missing"))
            })
            .transpose()?;
        let workspace_id = workspace_of(world, request.agent).ok();
        let workspace = workspace_id.map(|id| {
            let workspace = world.get_component::<Workspace>(id).ok_or_else(||error(Kind::InvalidRequest,"Workspace component is missing"))?;
            let metadata = workspace.database.metadata().map_err(|_|error(Kind::InvalidRequest,"Workspace metadata is unavailable"))?;
            Ok::<_, ToolError>(json!({"address": world.get_component::<address::Address>(id).map(|a| a.as_str()), "alias": metadata.alias, "project_root": workspace.project_root}))
        }).transpose()?.unwrap_or(Value::Null);
        let project_root = world
            .get_component::<Agent>(request.agent)
            .filter(|a| !a.project_root().as_os_str().is_empty())
            .map(|a| a.project_root().to_path_buf())
            .or_else(|| {
                workspace_id.and_then(|id| {
                    world
                        .get_component::<Workspace>(id)
                        .map(|w| w.project_root.clone())
                })
            })
            .unwrap_or_default();
        let address = world
            .get_component::<address::Address>(request.agent)
            .map(|a| a.as_str().to_owned())
            .unwrap_or_default();
        let storage = world.get_component::<AgentStorage>(request.agent).cloned();
        Ok((
            config,
            tasks,
            tool_entry,
            wrapper_path,
            workspace,
            project_root,
            address,
            storage,
        ))
    })();
    let (config, tasks, tool_entry, wrapper_path, workspace, project_root, agent_address, storage) =
        match prepared {
            Ok(value) => value,
            Err(failure) => {
                let _ = reply.send(Err(failure));
                return;
            }
        };
    let weak = Arc::downgrade(
        &world
            .get_resource::<crate::ToolRuntime>()
            .expect("Tool runtime missing")
            .0,
    );
    let cleanup = Arc::new(tokio::sync::Mutex::new(()));
    let cleanup_proven = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finish_proven = cleanup_proven.clone();
    let finish_tasks = tasks.clone();
    let finish_id = request.id.clone();
    let finish_world = weak.clone();
    let finish: tool_core::TaskFinish = Arc::new(move |handle| {
        let (reply, rx) = Reply::channel();
        if let Some(sender) = finish_world.upgrade() {
            sender.send_event(CleanupToolTask {
                gate: cleanup.clone(),
                tasks: finish_tasks.clone(),
                id: finish_id.clone(),
                world: finish_world.clone(),
                proof: finish_proven.clone(),
                handle,
                reply,
            });
        }
        Box::pin(async move {
            rx.await
                .map_err(|_| error(Kind::CleanupFailed, "cleanup supervisor lost"))?
        })
    });
    let Ok((handle, input)) = ToolTaskHandle::new(
        &config.limits,
        request.call_id.clone(),
        request.alias.clone(),
        reply,
        tasks.update_context(),
        request.turn.clone(),
        finish,
    ) else {
        return;
    };
    if let Err(failure) = tasks.register(request.id.clone(), handle.clone()) {
        let _ = handle.return_result(Err(failure));
        return;
    }
    observe_tasks(world, request.agent);
    let version_warning = Arc::default();
    let (trusted_path, driver_bound) = crate::services::register_invocation(
        world,
        &handle,
        &request.id,
        request.agent,
        &tool_entry.script_path,
        &request.arguments,
        Arc::clone(&version_warning),
    );
    let context = ToolExecutionContext {
        version_warning,
        driver_bound,
        storage,
        agent_name: agent_address.rsplit('/').next().unwrap_or("").to_owned(),
        agent_address,
        workspace,
        diagnostic_received: false,
        path_entry: !registered,
        cleanup_proven,
        trusted_path,
        request,
        tool_entry,
        world: weak,
        wrapper_path,
        project_root,
        runner_path: config.runner_path,
        limits: config.limits,
        configuration: None,
        handle,
        tasks,
        input,
    };
    let launch = ToolLaunchGuard::new(context);
    let Some(runtime) = world.get_resource::<AsyncRuntimeHandle>() else {
        return; // The armed guard reports SubmitFailed and releases the registered task.
    };
    if let Err(failure) = runtime.spawn(launch_tool(launch)) {
        // Rejection drops the future and its armed launch guard.
        tracing::error!(?failure, "tool launch submission failed");
    }
}

#[derive(Clone)]
struct CleanupToolTask {
    gate: Arc<tokio::sync::Mutex<()>>,
    tasks: ToolTasks,
    id: String,
    world: std::sync::Weak<RuntimeEventSender>,
    proof: Arc<std::sync::atomic::AtomicBool>,
    handle: ToolTaskHandle,
    reply: ToolReply<()>,
}
impl Event for CleanupToolTask {}

impl CleanupToolTask {
    async fn cleanup(&self) -> Result<(), ToolError> {
        let handle = &self.handle;
        if handle.is_cleanup_complete() {
            return Ok(());
        }
        handle.wait_execution_ended().await?;
        if !self.proof.load(Ordering::Acquire) {
            return Err(error(
                Kind::CleanupFailed,
                "execution exited without runner cleanup proof; task retained",
            ));
        }
        if let Some(sender) = self.world.upgrade() {
            crate::services::finish_task(sender, handle.clone()).await?;
        }
        handle.finish_children().await?;
        handle.retry_cleanups().await?;
        if !self.tasks.complete_cleanup(&self.id, handle, None) && !handle.is_cleanup_complete() {
            return Err(error(
                Kind::CleanupFailed,
                "task has pending child or retry cleanup",
            ));
        }
        Ok(())
    }
    fn respond(&self, result: Result<(), ToolError>) {
        if let Err(failure) = &result {
            self.handle.set_error(failure.clone());
        }
        let _ = self.reply.send(result);
    }
    async fn supervise(self) {
        let _gate = self.gate.lock().await;
        self.respond(self.cleanup().await);
    }
}

struct ToolLaunchGuard {
    slot: Arc<Mutex<Option<ToolExecutionContext>>>,
    handle: ToolTaskHandle,
    armed: bool,
}
impl ToolLaunchGuard {
    fn new(context: ToolExecutionContext) -> Self {
        Self {
            handle: context.handle.clone(),
            slot: Arc::new(Mutex::new(Some(context))),
            armed: true,
        }
    }

    fn fail(&mut self, failure: ToolError) {
        self.armed = false;
        if let Some(mut context) = self
            .slot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            complete_reply(&mut context, Err(failure.clone()));
            context.cleanup_proven.store(true, Ordering::Release);
            context
                .tasks
                .complete_cleanup(&context.request.id, &context.handle, Some(failure));
        } else {
            let _ = self.handle.return_result(Err(failure.clone()));
            self.handle.set_error(failure);
            self.handle.cancel();
        }
    }
}
impl Drop for ToolLaunchGuard {
    fn drop(&mut self) {
        if self.armed {
            self.fail(error(
                Kind::SubmitFailed,
                "tool launch failed before supervisor handoff",
            ));
        }
    }
}
async fn launch_tool(mut launch: ToolLaunchGuard) {
    // Keep the guard outside the unwind boundary so Drop cannot race error handling.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handoff_tool(&launch))) {
        Ok(Ok(())) => launch.armed = false,
        Ok(Err(failure)) => launch.fail(failure),
        Err(_) => launch.fail(error(Kind::SubmitFailed, "tool launch panicked")),
    }
}

fn handoff_tool(launch: &ToolLaunchGuard) -> Result<(), ToolError> {
    let slot = launch.slot.clone();
    // Do not let the supervisor claim its context until the registered handle
    // owns the real task, including on a failed attach.
    let (start, started) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        if started.await.is_err() {
            return;
        }
        let context = slot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(context) = context {
            supervise_tool(context).await;
        }
    });
    launch.handle.attach_task(task)?;
    start
        .send(())
        .map_err(|_| error(Kind::SubmitFailed, "tool supervisor dropped before start"))
}

fn complete_reply(
    context: &mut ToolExecutionContext,
    result: Result<tool_core::ToolExecuteResponse, ToolError>,
) {
    let _ = context.handle.return_result(result);
}

async fn supervise_tool(mut context: ToolExecutionContext) {
    let handle = context.handle.clone();
    let result = std::panic::AssertUnwindSafe(async {
        let entry = context.tool_entry.clone();
        let wrapper_path = context.wrapper_path.clone();
        let path_entry = context.path_entry;
        let (program, wrapper_script, definition) = tokio::task::spawn_blocking(move || {
            let definition = if path_entry {
                Some(
                    tool_resource_core::read_tool(&entry.script_path)
                        .map_err(|failure| error(Kind::ReadFailed, failure.to_string()))?,
                )
            } else {
                None
            };
            let program = match &definition {
                Some(input) => input.program.clone(),
                None => read_program(&entry.script_path)?,
            };
            let wrapper_script = wrapper_path
                .map(|path| {
                    read_wrapper(&path, &WrapperReadLimits::default())
                        .map(|input| input.origin)
                        .map_err(|failure| error(Kind::ReadFailed, failure.to_string()))
                })
                .transpose()?;
            Ok::<_, ToolError>((program, wrapper_script, definition))
        })
        .await
        .map_err(|_| error(Kind::TaskPanicked, "tool resource reader failed"))??;
        if let Some(input) = definition {
            context.tool_entry.description = input.description;
            context.tool_entry.input_schema = input.input_schema;
            context.tool_entry.script_path = input.script_path;
        }
        let canonical = tokio::fs::canonicalize(&context.tool_entry.script_path)
            .await
            .map_err(|failure| error(Kind::ReadFailed, failure.to_string()))?;
        context.tool_entry.script_path = canonical.clone();
        *context
            .trusted_path
            .lock()
            .unwrap_or_else(|failure| failure.into_inner()) = canonical;
        validate_arguments(&context.tool_entry.input_schema, &context.request.arguments)?;
        if context.handle.cancel_token().is_cancelled() {
            return Err(error(
                Kind::Cancelled,
                "tool task cancelled before runner start",
            ));
        }
        let temporary = tempfile::Builder::new()
            .prefix("margatroid-tool-task-")
            .tempdir()
            .map_err(|_| {
                error(
                    Kind::RunnerStartFailed,
                    "tool temporary directory creation failed",
                )
            })?;
        let request = RunnerRequest {
            protocol_version: RunnerRequest::VERSION,
            program,
            arguments: context.request.arguments.clone(),
            binding: context.tool_entry.binding.clone(),
            context: ToolContext {
                agent_name: context.agent_name.clone(),
                agent_address: context.agent_address.clone(),
                workspace: context.workspace.clone(),
                owner_agent: context.tool_entry.owner_agent.clone(),
                turn: context.request.turn.clone(),
                source_origin: context
                    .tool_entry
                    .script_path
                    .to_string_lossy()
                    .into_owned(),
                task_id: context.request.id.clone(),
                call_id: context.request.call_id.clone(),
                alias: context.request.alias.clone(),
                owner_task_id: context.tool_entry.owner_task_id.clone(),
                resource_dir: resource_dir(&context.tool_entry.script_path)?.to_owned(),
                project_root: context.project_root.clone(),
                temp_dir: temporary.path().to_owned(),
            },
            limits: context.limits.clone(),
        };
        #[cfg(test)]
        if context
            .request
            .arguments
            .get("__test_supervisor_panic")
            .and_then(Value::as_str)
            == Some("before")
        {
            panic!("before runner");
        }
        let result = run_runner(&mut context, request, wrapper_script).await;
        #[cfg(test)]
        if context
            .request
            .arguments
            .get("__test_supervisor_panic")
            .and_then(Value::as_str)
            == Some("after")
        {
            panic!("after runner");
        }
        if let Err(failure) = &result {
            report_host_failure(&mut context, failure).await;
            complete_reply(&mut context, Err(failure.clone()));
            context.handle.set_error(failure.clone());
        }
        let temporary_path = temporary.path().to_owned();
        if temporary.close().is_err() {
            loop {
                record_cleanup_failure(
                    &mut context,
                    "tool temporary directory cleanup pending; supervision retained",
                );
                match tokio::fs::remove_dir_all(&temporary_path).await {
                    Ok(()) => break,
                    Err(failure) if failure.kind() == std::io::ErrorKind::NotFound => break,
                    Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        }
        result
    })
    .catch_unwind()
    .await;
    // A normal return from the supervised future confirms all cleanup paths,
    // even when the original execution error itself was CleanupFailed.
    let cleanup_confirmed = result.is_ok();
    let outcome = result.unwrap_or_else(|_| {
        Err(error(
            Kind::CleanupFailed,
            "tool supervisor panicked before cleanup confirmation",
        ))
    });
    let outcome = match outcome {
        Ok(()) if !handle.has_returned() => {
            Err(error(Kind::MissingReturn, "tool ended without task_return"))
        }
        other => other,
    };
    if let Err(failure) = &outcome {
        report_host_failure(&mut context, failure).await;
        complete_reply(&mut context, Err(failure.clone()));
    }
    if let Err(failure) = cleanup_owner(&context).await {
        handle.set_error(failure.clone());
        complete_reply(&mut context, Err(failure));
        return;
    }
    if !cleanup_confirmed {
        handle.set_error(
            outcome
                .err()
                .unwrap_or_else(|| error(Kind::CleanupFailed, "runner cleanup unconfirmed")),
        );
        return;
    }
    context.cleanup_proven.store(true, Ordering::Release);
    drop(context);
    // The independently supervised cleanup waits for this execution task to return.
    let _completion = handle.finish();
}

fn validate_arguments(schema: &Value, arguments: &Value) -> Result<(), ToolError> {
    let validator = jsonschema::options()
        .with_retriever(NoExternalSchema)
        .build(schema)
        .map_err(|_| error(Kind::InvalidDefinition, "tool input schema is invalid"))?;
    if !validator.is_valid(arguments) {
        return Err(error(
            Kind::InvalidArguments,
            "arguments do not match tool schema",
        ));
    }
    Ok(())
}

fn resource_dir(path: &Path) -> Result<&Path, ToolError> {
    path.parent()
        .ok_or_else(|| error(Kind::ReadFailed, "tool script has no resource directory"))
}

fn read_program(path: &Path) -> Result<String, ToolError> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)
        .map_err(|failure| error(Kind::ReadFailed, failure.to_string()))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|failure| error(Kind::ReadFailed, failure.to_string()))?;
    String::from_utf8(bytes).map_err(|_| error(Kind::ReadFailed, "tool program is not UTF-8"))
}

type ToolReply<T> = Reply<Result<T, ToolError>>;
type Definitions = (
    Option<String>,
    Vec<(
        tool_resource_core::InjectedToolDefinition,
        String,
        Value,
        PathBuf,
    )>,
);
type Services = (
    lua_runtime_core::LuaServices,
    lua_runtime_core::LuaExecutionIdentity,
);
struct Caller(Entity, String, ToolTaskHandle);
impl Caller {
    fn check(&self, world: &World) -> Result<(), ToolError> {
        ensure_invocation(world, self.0, &self.1, &self.2)
    }
}
struct HostEvent(Mutex<Option<HostRequest>>);
impl Event for HostEvent {}
enum HostRequest {
    Check(Caller, ToolReply<()>),
    Register(
        Caller,
        Definitions,
        std::sync::Weak<RuntimeEventSender>,
        ToolReply<()>,
    ),
    Revoke(Entity, String, RegistrationId),
    Revoked(ToolReply<()>),
    Agents(Caller, ToolReply<Value>),
    Target(
        Caller,
        TaskReference,
        Option<String>,
        ToolReply<ToolTaskHandle>,
    ),
    Read(Caller, TaskReference, Option<String>, ToolReply<Value>),
    Send(
        Caller,
        TaskReference,
        Value,
        bool,
        Option<String>,
        ToolReply<Value>,
    ),
    Services(Caller, ToolReply<Services>),
    Message(Caller, String, ToolReply<crate::services::MessageRoute>),
    Logs(String, ToolReply<Vec<(AgentStorage, Value)>>),
}
pub(crate) fn install_host_requests(app: &mut core_plugin::App) {
    app.add_system(
        app_runtime_plugin::RuntimePlugin::PRE_UPDATE,
        core_plugin::system(host_requests)
            .on::<HostEvent>()
            .on::<CleanupToolTask>(),
    );
}
fn host_requests(world: &mut World) {
    let requests = world
        .event_reader::<HostEvent>()
        .into_iter()
        .filter_map(|e| e.0.lock().unwrap().take())
        .collect::<Vec<_>>();
    for request in requests {
        match request {
            HostRequest::Check(c, r) => {
                let _ = r.send(c.check(world));
            }
            HostRequest::Register(Caller(source, id, handle), defs, weak, r) => {
                let _ = r.send(publish_registration(world, source, id, handle, defs, weak));
            }
            HostRequest::Revoke(target, alias, id) => {
                if let Some(tools) = world.get_component_mut::<Tools>(target) {
                    tools.revoke(&alias, id);
                }
            }
            HostRequest::Revoked(r) => {
                let _ = r.send(Ok(()));
            }
            HostRequest::Agents(Caller(source, id, handle), r) => {
                let _ = r.send(list_agents(world, source, id, handle));
            }
            HostRequest::Target(c, t, expected, r) => {
                let _ = r.send(c.check(world).and_then(|_| {
                    task_target(world, c.0, &t, TaskAccess::Finish, expected.as_deref())
                }));
            }
            HostRequest::Read(c, t, expected, r) => {
                let _ = r.send(
                    c.check(world)
                        .and_then(|_| {
                            task_target(world, c.0, &t, TaskAccess::Read, expected.as_deref())?
                                .read()
                                .map_err(ToolError::at_task_target)
                        })
                        .and_then(|v| {
                            serde_json::to_value(v).map_err(|_| {
                                error(Kind::RunnerProtocolFailed, "task read serialization failed")
                            })
                        }),
                );
            }
            HostRequest::Send(c, t, v, with_source, expected, r) => {
                let result = c.check(world).and_then(|_| {
                    let handle =
                        task_target(world, c.0, &t, TaskAccess::Send, expected.as_deref())?;
                    let source = if with_source {
                        let address =
                            world
                                .get_component::<address::Address>(c.0)
                                .ok_or_else(|| {
                                    error(Kind::InvalidRequest, "task source needs an address")
                                })?;
                        Some(tool_core::TaskSource {
                            agent: address.as_str().into(),
                            task_id: c.1,
                            execution_id: c.2.execution_id().into(),
                        })
                    } else {
                        None
                    };
                    send_input(&handle, v, source)
                });
                let _ = r.send(result);
            }
            HostRequest::Services(Caller(source, id, handle), r) => {
                let _ = r.send(resolve_services(world, source, id, handle));
            }
            HostRequest::Message(Caller(source, id, handle), expected, r) => {
                let route =
                    resolve_services(world, source, id, handle).and_then(|(_, identity)| {
                        let route = crate::services::message_route(world, identity)
                            .map_err(|e| error(Kind::ExecutionFailed, e.to_string()))?;
                        if world.get_component::<address::Address>(route.2).map(|a| a.as_str()) != Some(expected.as_str()) {
                            return Err(error(Kind::ExecutionFailed, "different Agent target"));
                        }
                        Ok(route)
                    });
                let _ = r.send(route);
            }
            HostRequest::Logs(execution, r) => {
                let _ = r.send(Ok(
                    crate::services::log_targets(world, &execution).unwrap_or_default()
                ));
            }
        }
    }
    for task in world.event_reader::<CleanupToolTask>() {
        let runtime = world.get_resource::<AsyncRuntimeHandle>().unwrap();
        if let Err(e) = runtime.spawn(task.clone().supervise()) {
            task.respond(Err(error(Kind::CleanupFailed, e.to_string())));
        }
    }
}
async fn host_request<T: Send + 'static>(
    sender: &std::sync::Weak<RuntimeEventSender>,
    build: impl FnOnce(ToolReply<T>) -> HostRequest,
) -> Result<T, ToolError> {
    let sender = sender
        .upgrade()
        .ok_or_else(|| error(Kind::CleanupFailed, "tool World is no longer available"))?;
    let (reply, receiver) = Reply::channel();
    sender.send_event(HostEvent(Mutex::new(Some(build(reply)))));
    drop(sender);
    receiver
        .await
        .map_err(|_| error(Kind::CleanupFailed, "tool World action reply lost"))?
}

pub(crate) fn workspace_of(
    world: &World,
    source: core_plugin::Entity,
) -> Result<core_plugin::Entity, ToolError> {
    if let Some(agent) = world.get_component::<Agent>(source) {
        return Ok(agent.workspace());
    }
    if world.contains_component::<Workspace>(source) {
        return Ok(source);
    }
    world
        .get_component::<tool_core::LuaExecutionTask>(source)
        .map(|task| task.workspace)
        .ok_or_else(|| error(Kind::AgentMissing, "execution Workspace missing"))
}

fn resolve_agent(
    world: &World,
    source: core_plugin::Entity,
    address: Option<&str>,
) -> Result<core_plugin::Entity, ToolError> {
    let source_workspace = workspace_of(world, source)?;
    let target = if let Some(address) = address {
        let address = address::Address::validate(address)
            .map_err(|failure| error(Kind::InvalidRequest, failure.to_string()))?;
        world
            .entity_by_address(address)
            .map_err(|_| error(Kind::AgentMissing, "target Agent address is missing"))?
    } else {
        source
    };
    let agent = world
        .get_component::<Agent>(target)
        .ok_or_else(|| error(Kind::AgentMissing, "target is not an Agent"))?;
    if agent.workspace() != source_workspace || matches!(agent.state(), AgentState::Closing) {
        return Err(error(
            Kind::InvalidRequest,
            "target Agent is not available in this Workspace",
        ));
    }
    Ok(target)
}
fn ensure_invocation(
    world: &World,
    agent: core_plugin::Entity,
    task_id: &str,
    expected: &ToolTaskHandle,
) -> Result<(), ToolError> {
    let handle = world
        .get_component::<ToolTasks>(agent)
        .ok_or_else(|| error(Kind::TaskMissing, "Agent tasks missing"))?
        .get(task_id)?;
    if !handle.same_task(expected)
        || handle.cancel_token().is_cancelled()
        || handle.is_cleanup_complete()
    {
        return Err(error(Kind::Cancelled, "tool invocation is closed"));
    }
    Ok(())
}
pub(crate) fn resolve_task_entity(
    world: &World,
    source: core_plugin::Entity,
    address: &str,
    operation_target: bool,
) -> Result<core_plugin::Entity, ToolError> {
    let target = {
        let address = address::Address::validate(address)
            .map_err(|e| error(Kind::InvalidRequest, e.to_string()))?;
        world.entity_by_address(address).map_err(|_| {
            let missing = error(Kind::TaskMissing, "task target entity missing");
            if operation_target {
                missing.at_task_target()
            } else {
                missing
            }
        })?
    };
    if !world.contains_component::<ToolTasks>(target) {
        return Err(error(Kind::TaskMissing, "target task collection missing"));
    }
    if target != source && workspace_of(world, target)? != workspace_of(world, source)? {
        return Err(error(Kind::InvalidRequest, "task target outside Workspace"));
    }
    Ok(target)
}

pub(crate) fn send_input(
    handle: &ToolTaskHandle,
    value: Value,
    source: Option<tool_core::TaskSource>,
) -> Result<Value, ToolError> {
    match source {
        Some(source) => handle.send_from(value, source),
        None => handle.send(value),
    }
    .map_err(ToolError::at_task_target)?;
    Ok(Value::Null)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskAccess {
    Send,
    Wait,
    Read,
    Finish,
}

pub(crate) fn task_target(
    world: &World,
    source: Entity,
    target: &TaskReference,
    access: TaskAccess,
    expected: Option<&str>,
) -> Result<ToolTaskHandle, ToolError> {
    let agent = resolve_task_entity(world, source, &target.agent, true)?;
    if agent != source && matches!(access, TaskAccess::Read | TaskAccess::Finish) {
        return Err(error(
            Kind::InvalidRequest,
            "task output and cleanup are local to the source",
        ));
    }
    let handle = world
        .get_component::<ToolTasks>(agent)
        .ok_or_else(|| error(Kind::TaskMissing, "target tasks missing"))?
        .get(&target.task_id)
        .map_err(ToolError::at_task_target)?;
    if expected.is_some_and(|id| id != handle.execution_id()) {
        return Err(error(Kind::TaskMissing, "target task was replaced").at_task_target());
    }
    Ok(handle)
}
pub(crate) async fn inject_tools(
    context: &ToolExecutionContext,
    registration: RegisterToolsRequest,
) -> Result<(), ToolError> {
    if context.configuration.is_none() {
        return Err(error(
            Kind::InvalidRequest,
            "tool configuration not confirmed",
        ));
    }
    register_from_execution(
        context.world.clone(),
        context.request.agent,
        context.request.id.clone(),
        context.handle.clone(),
        registration,
    )
    .await
}
pub(crate) async fn register_from_execution(
    weak: std::sync::Weak<RuntimeEventSender>,
    source: core_plugin::Entity,
    task_id: String,
    invocation: ToolTaskHandle,
    registration: RegisterToolsRequest,
) -> Result<(), ToolError> {
    // Load all explicit files before publication; the final World phase revalidates
    // the invocation, target and lifetime and publishes the entire batch atomically.
    let checked = invocation.clone();
    let checked_id = task_id.clone();
    host_request(&weak, |r| {
        HostRequest::Check(Caller(source, checked_id, checked), r)
    })
    .await?;
    let definitions = tokio::task::spawn_blocking(move || {
        let mut definitions = Vec::new();
        for mut definition in registration.tools {
            // Normalize before validation, without collapsing any `..` components.
            for path in std::iter::once(&mut definition.script_path)
                .chain(definition.description_path.iter_mut())
                .chain(definition.schema_path.iter_mut())
            {
                let text = path.to_str().ok_or_else(|| {
                    error(Kind::InvalidDefinition, "tool path must be valid UTF-8")
                })?;
                *path = host::path::native_separators(text);
            }
            let (description, input_schema) =
                tool_resource_core::read_injected_definition(&definition)
                    .map_err(|failure| error(Kind::InvalidDefinition, failure.to_string()))?;
            if !definition.script_path.is_absolute()
                || definition
                    .script_path
                    .components()
                    .any(|part| matches!(part, std::path::Component::ParentDir))
            {
                return Err(error(
                    Kind::InvalidDefinition,
                    "script_path must be absolute without traversal",
                ));
            }
            let script_path = std::fs::canonicalize(&definition.script_path)
                .map_err(|failure| error(Kind::InvalidDefinition, failure.to_string()))?;
            read_program(&script_path)?;
            definitions.push((definition, description, input_schema, script_path));
        }
        Ok::<_, ToolError>((registration.agent, definitions))
    })
    .await
    .map_err(|_| error(Kind::TaskPanicked, "tool registration reader failed"))??;
    let dispatch = weak.clone();
    host_request(&dispatch, |r| {
        HostRequest::Register(Caller(source, task_id, invocation), definitions, weak, r)
    })
    .await
}
fn publish_registration(
    world: &mut World,
    source: Entity,
    task_id: String,
    invocation: ToolTaskHandle,
    definitions: Definitions,
    weak: std::sync::Weak<RuntimeEventSender>,
) -> Result<(), ToolError> {
    ensure_invocation(world, source, &task_id, &invocation)?;
    let target = resolve_agent(world, source, definitions.0.as_deref())?;
    let mut entries = Vec::new();
    let mut registrations = Vec::new();
    for (definition, description, input_schema, script_path) in definitions.1 {
        let mut owner_task_id = None;
        let mut owner_agent = None;
        if let Some(owner) = definition.lifetime {
            let agent = resolve_task_entity(world, source, &owner.agent, false)?;
            let handle = world
                .get_component::<ToolTasks>(agent)
                .ok_or_else(|| error(Kind::TaskMissing, "lifetime task collection missing"))?
                .get(&owner.task_id)?;
            if handle.cancel_token().is_cancelled() || handle.is_cleanup_complete() {
                return Err(error(Kind::InvalidRequest, "lifetime task is closed"));
            }
            owner_agent = Some(
                world
                    .get_component::<address::Address>(agent)
                    .ok_or_else(|| error(Kind::AgentMissing, "lifetime Agent address missing"))?
                    .as_str()
                    .to_owned(),
            );
            owner_task_id = Some(owner.task_id);
            let id = RegistrationId::fresh();
            let alias = definition.alias.clone();
            let sender = weak.clone();
            let guard = handle.registration_scope().bind(move || {
                if let Some(sender) = sender.upgrade() {
                    sender.send_event(HostEvent(Mutex::new(Some(HostRequest::Revoke(
                        target, alias, id,
                    )))));
                }
            })?;
            registrations.push((
                definition.alias.clone(),
                id,
                Box::new(guard) as Box<dyn Send + Sync>,
                handle.registration_scope().availability(),
            ));
        }
        entries.push((
            definition.alias,
            ToolEntry {
                description,
                input_schema,
                script_path,
                owner_task_id,
                owner_agent,
                binding: definition.binding,
            },
        ));
    }
    world
        .get_component_mut::<Tools>(target)
        .ok_or_else(|| error(Kind::AgentMissing, "target Tools missing"))?
        .insert_registered_batch(entries, registrations)
        .map_err(|failure| error(Kind::InvalidDefinition, failure.to_string()))
}

async fn cleanup_owner(context: &ToolExecutionContext) -> Result<(), ToolError> {
    context.handle.cancel();
    // The same typed queue preserves revocation order before acknowledgement.
    host_request(&context.world, HostRequest::Revoked).await
}
async fn workspace_agents(context: &ToolExecutionContext) -> Result<Value, ToolError> {
    let source = context.request.agent;
    let task_id = context.request.id.clone();
    let invocation = context.handle.clone();
    host_request(&context.world, |r| {
        HostRequest::Agents(Caller(source, task_id, invocation), r)
    })
    .await
}
fn list_agents(
    world: &World,
    source: Entity,
    task_id: String,
    invocation: ToolTaskHandle,
) -> Result<Value, ToolError> {
    ensure_invocation(world, source, &task_id, &invocation)?;
    let workspace = workspace_of(world, source)?;
    let agents=world.query_with::<Agent>().result().into_iter().filter_map(|entity|{let agent=world.get_component::<Agent>(entity)?;if agent.workspace()!=workspace{return None;}let address=world.get_component::<address::Address>(entity)?;Some(json!({"address":address.as_str(),"name":world.get_component::<address::Address>(entity).map(|a|a.as_str().rsplit('/').next().unwrap_or("")),"state":format!("{:?}",agent.state()).to_lowercase()}))}).collect::<Vec<_>>();
    Ok(json!(agents))
}

impl jsonschema::Retrieve for NoExternalSchema {
    fn retrieve(
        &self,
        _: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        Err("external schema references are forbidden".into())
    }
}

async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Option<Vec<u8>>, ToolError> {
    let mut bytes = Vec::new();
    let count = reader
        .read_until(b'\n', &mut bytes)
        .await
        .map_err(|_| error(Kind::RunnerProtocolFailed, "runner pipe read failed"))?;
    if count == 0 {
        return Ok(None);
    }
    if bytes.last() != Some(&b'\n') {
        return Err(error(
            Kind::RunnerProtocolFailed,
            "runner frame lacks delimiter",
        ));
    }
    Ok(Some(bytes))
}

async fn read_json<T: DeserializeOwned, R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<Option<T>, ToolError> {
    read_line(reader)
        .await?
        .map(|line| {
            serde_json::from_slice(&line)
                .map_err(|_| error(Kind::RunnerProtocolFailed, "invalid runner protocol frame"))
        })
        .transpose()
}

async fn write_json<T: Serialize, W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &T,
) -> Result<(), ToolError> {
    let mut bytes = serde_json::to_vec(value)
        .map_err(|_| error(Kind::RunnerProtocolFailed, "protocol serialization failed"))?;
    bytes.push(b'\n');
    writer
        .write_all(&bytes)
        .await
        .map_err(|_| error(Kind::RunnerProtocolFailed, "runner pipe write failed"))?;
    writer
        .flush()
        .await
        .map_err(|_| error(Kind::RunnerProtocolFailed, "runner pipe flush failed"))
}

fn filtered_environment(command: &mut tokio::process::Command) {
    command.env_clear();
    for (name, value) in std::env::vars_os() {
        let upper = name.to_string_lossy().to_ascii_uppercase();
        if ["KEY", "PASSWORD", "SECRET", "TOKEN"]
            .iter()
            .any(|part| upper.contains(part))
            || [
                "LD_PRELOAD",
                "LD_LIBRARY_PATH",
                "DYLD_INSERT_LIBRARIES",
                "LUA_PATH",
                "LUA_CPATH",
                "BASH_ENV",
                "ENV",
            ]
            .contains(&upper.as_str())
        {
            continue;
        }
        command.env(name, value);
    }
    command
        .env("NO_COLOR", "1")
        .env("TERM", "dumb")
        .env("PAGER", "cat")
        .env("GIT_PAGER", "cat");
}

// Drain stderr with fixed memory while preserving the stdout protocol channel.
const WRAPPER_DIAGNOSTIC_BYTES: usize = 8192;
async fn diagnostic_drain<R: AsyncRead + Unpin>(mut pipe: R) -> Result<(), ToolError> {
    let mut chunk = [0u8; WRAPPER_DIAGNOSTIC_BYTES];
    loop {
        let count = pipe
            .read(&mut chunk)
            .await
            .map_err(|_| error(Kind::RunnerProtocolFailed, "runner diagnostics read failed"))?;
        if count == 0 {
            return Ok(());
        }
    }
}

#[cfg(windows)]
mod windows_job {
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::System::JobObjects::*;

    pub(super) struct Job(OwnedHandle);

    impl Job {
        // The trusted supervisor cannot spawn a worker until the host sends
        // RunnerRequest. Assign it first so all descendants join atomically.
        pub(super) fn attach(child: &tokio::process::Child) -> io::Result<Self> {
            let process = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("runner exited"))?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: unnamed, non-inheritable handle owned only by this host;
            // child and buffers are alive throughout these calls.
            unsafe {
                let raw = CreateJobObjectW(null(), null());
                if raw.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = Self(OwnedHandle::from_raw_handle(raw));
                if SetInformationJobObject(
                    raw,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    std::mem::size_of_val(&limits) as u32,
                ) == 0
                    || AssignProcessToJobObject(raw, process) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(job)
            }
        }

        pub(super) fn terminate_and_check(&self) -> io::Result<bool> {
            let mut stats = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            let handle = self.0.as_raw_handle();
            // SAFETY: both calls borrow the owned job and a correctly sized buffer.
            unsafe {
                if QueryInformationJobObject(
                    handle,
                    JobObjectBasicAccountingInformation,
                    std::ptr::from_mut(&mut stats).cast(),
                    std::mem::size_of_val(&stats) as u32,
                    null_mut(),
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                if stats.ActiveProcesses == 0 {
                    return Ok(true);
                }
                if TerminateJobObject(handle, 1) == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(false)
        }
    }
}

#[cfg(not(windows))]
fn signal_runner(pid: u32) {
    #[cfg(unix)]
    {
        let target = nix::unistd::Pid::from_raw(pid as i32);
        let _ = nix::sys::signal::kill(target, nix::sys::signal::Signal::SIGTERM);
        let _ = nix::sys::signal::kill(target, nix::sys::signal::Signal::SIGCONT);
    }
}

fn record_cleanup_failure(context: &mut ToolExecutionContext, message: &str) {
    let failure = error(Kind::CleanupFailed, message);
    context.handle.set_error(failure.clone());
    complete_reply(context, Err(failure));
}

async fn host_frame(
    context: &mut ToolExecutionContext,
    frame: RunnerFrame,
) -> Result<HostFrame, ToolError> {
    let (request_id, result) = match frame {
        RunnerFrame::Log {
            request_id,
            mut record,
        } => {
            record.source = AgentLogSource::Tool;
            let result = persist_log(context, record).await.map(|()| Value::Null);
            (request_id, result)
        }
        RunnerFrame::LuaDiagnostic {
            request_id,
            mut record,
        } => {
            context.diagnostic_received = true;
            record.source = AgentLogSource::Tool;
            let original = record.raw_error.clone();
            if let Err(failure) = persist_log(context, record).await {
                eprintln!(
                    "tool automatic diagnostic persistence failed: {failure}; original: {}",
                    original.as_deref().unwrap_or("unavailable")
                );
            }
            (request_id, Ok(Value::Null))
        }
        RunnerFrame::Return { request_id, value } => {
            let result = parse_tool_result(&value).and_then(|response| {
                context.handle.return_result(Ok(response))?;
                Ok(Value::Null)
            });
            (request_id, result)
        }
        RunnerFrame::Write { request_id, value } => (
            request_id,
            context.handle.write(value).map(|()| Value::Null),
        ),
        RunnerFrame::Replace { request_id, value } => (
            request_id,
            context.handle.replace(value).map(|()| Value::Null),
        ),
        RunnerFrame::Read {
            request_id,
            target,
            expected,
        } => {
            let source = context.request.agent;
            let task_id = context.request.id.clone();
            let invocation = context.handle.clone();
            let result = host_request(&context.world, |r| {
                HostRequest::Read(Caller(source, task_id, invocation), target, expected, r)
            })
            .await;
            (request_id, result)
        }
        RunnerFrame::Send {
            request_id,
            target,
            value,
            expected,
            with_source,
        } => {
            let source = context.request.agent;
            let task_id = context.request.id.clone();
            let invocation = context.handle.clone();
            let result = host_request(&context.world, |r| {
                HostRequest::Send(
                    Caller(source, task_id, invocation),
                    target,
                    value,
                    with_source,
                    expected,
                    r,
                )
            })
            .await;
            (request_id, result)
        }
        RunnerFrame::Inject {
            request_id,
            registration,
        } => {
            let result = inject_tools(context, registration)
                .await
                .map(|()| Value::Null);
            (request_id, result)
        }
        RunnerFrame::Host {
            request_id,
            method,
            arguments,
        } => {
            return call_host(
                context.world.clone(),
                context.request.agent,
                context.request.id.clone(),
                context.handle.clone(),
                request_id,
                method,
                arguments,
            )
            .await;
        }
        RunnerFrame::WorkspaceAgents { request_id } => {
            let result = workspace_agents(context).await;
            (request_id, result)
        }
        RunnerFrame::Finish {
            request_id,
            target,
            expected,
        } => {
            let source = context.request.agent;
            let task_id = context.request.id.clone();
            let invocation = context.handle.clone();
            let handle = host_request(&context.world, |r| {
                HostRequest::Target(Caller(source, task_id, invocation), target, expected, r)
            })
            .await;
            let result = match handle {
                Ok(handle) => {
                    // Request independent target cleanup before waiting. The target
                    // may own this invocation through a child Agent, so its cancel
                    // must be able to release this host request without dropping
                    // responsibility for the target's cleanup.
                    let finished = handle.finish();
                    let caller_cancel = context.handle.cancel_token();
                    tokio::select! {
                        biased;
                        () = caller_cancel.cancelled() => Err(error(Kind::Cancelled, "caller cancelled while finishing target task")),
                        result = finished => result.map(|()| Value::Null),
                    }
                }
                Err(error) => Err(error),
            };
            (request_id, result)
        }
        _ => {
            return Err(error(
                Kind::RunnerProtocolFailed,
                "invalid worker host request",
            ));
        }
    };
    Ok(HostFrame::Response { request_id, result })
}

async fn call_host(
    weak: std::sync::Weak<RuntimeEventSender>,
    source: core_plugin::Entity,
    id: String,
    expected: ToolTaskHandle,
    request_id: String,
    method: String,
    arguments: Value,
) -> Result<HostFrame, ToolError> {
    let (services, identity) = host_request(&weak, |r| {
        HostRequest::Services(Caller(source, id, expected), r)
    })
    .await?;
    let result = services
        .call(identity, method, arguments)
        .await
        .map_err(|failure| error(Kind::ExecutionFailed, failure.to_string()));
    Ok(HostFrame::Response { request_id, result })
}
fn resolve_services(
    world: &World,
    source: Entity,
    id: String,
    expected: ToolTaskHandle,
) -> Result<Services, ToolError> {
    ensure_invocation(world, source, &id, &expected)?;
    let workspace = workspace_of(world, source)?;
    let address = world
        .get_component::<address::Address>(source)
        .ok_or_else(|| error(Kind::InvalidRequest, "host operation needs an address"))?
        .as_str()
        .to_owned();
    let services = world
        .get_resource::<lua_runtime_core::LuaServices>()
        .ok_or_else(|| error(Kind::InvalidRequest, "Lua services unavailable"))?
        .clone();
    Ok((
        services,
        lua_runtime_core::LuaExecutionIdentity {
            source,
            workspace,
            address,
            instance: expected.execution_id().into(),
            cancel: expected.cancel_token(),
        },
    ))
}

async fn run_runner(
    context: &mut ToolExecutionContext,
    request: RunnerRequest,
    wrapper_script: Option<PathBuf>,
) -> Result<(), ToolError> {
    let cancel = context.handle.cancel_token();
    let mut command = tokio::process::Command::new(&context.runner_path);
    command.arg("--margatroid-tool-supervisor");
    if let Some(script) = wrapper_script {
        command.arg("--wrapper").arg(script);
    }
    filtered_environment(&mut command);
    command.current_dir(if request.context.project_root.as_os_str().is_empty() {
        &request.context.temp_dir
    } else {
        &request.context.project_root
    });
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    unsafe {
        command.pre_exec(|| {
            if nix::libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command
        .spawn()
        .map_err(|_| error(Kind::RunnerStartFailed, "tool runner could not start"))?;
    #[cfg(windows)]
    let job = match windows_job::Job::attach(&child) {
        Ok(job) => job,
        Err(e) => {
            drop(child.stdin.take());
            let _ = child.start_kill();
            while child.wait().await.is_err() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            return Err(error(
                Kind::RunnerStartFailed,
                format!("cannot assign runner to Windows job: {e}"),
            ));
        }
    };
    #[cfg(not(windows))]
    let pid = child.id().expect("spawned runner has a process id");
    let mut stdin = child.stdin.take().expect("runner stdin piped");
    let mut stdout = BufReader::new(child.stdout.take().expect("runner stdout piped"));
    let stderr = child.stderr.take().expect("runner stderr piped");
    let diagnostics = tokio::spawn(diagnostic_drain(stderr));
    let (host, mut outgoing) = mpsc::unbounded_channel::<HostFrame>();
    let writer = tokio::spawn(async move {
        write_json(&mut stdin, &request).await?;
        while let Some(frame) = outgoing.recv().await {
            write_json(
                &mut stdin,
                &HostWire {
                    protocol_version: 1,
                    frame,
                },
            )
            .await?;
        }
        stdin
            .shutdown()
            .await
            .map_err(|_| error(Kind::RunnerProtocolFailed, "runner stdin shutdown failed"))
    });
    let lifetime = context.handle.clone();
    let messages = message::Session::new(context);
    let mut pending_messages = futures_util::stream::FuturesUnordered::new();
    #[cfg(not(windows))]
    let mut proven = false;
    let mut result = {
        let exchange = async {
            let mut input_ready = true;
            let mut pending_hosts = futures_util::stream::FuturesUnordered::new();
            loop {
                tokio::select! {
                    biased;
                    () = lifetime.lifetime_expired() => {
                        lifetime.cancel();
                        return Err(error(Kind::Timeout, "tool task lifetime exceeded"));
                    },
                    () = cancel.cancelled() => return Err(error(Kind::Cancelled, "tool task cancellation requested")),
                    frame = read_json::<RunnerWire, _>(&mut stdout) => {
                        let frame = frame?.ok_or_else(|| error(Kind::RunnerProtocolFailed, "runner exited without cleanup proof"))?;
                        if frame.protocol_version != 1 { return Err(error(Kind::RunnerProtocolFailed, "runner protocol version mismatch")); }
                        if let RunnerFrame::Configured { configuration } = frame.frame {
                            if context.configuration.is_some() { return Err(error(Kind::RunnerProtocolFailed, "duplicate tool configuration")); }
                            if let Some(message) = host::api_version_warning(configuration.api_version) {
                                warn_version(context, message).await;
                            }
                            context.handle.configure_lifetime(configuration.timeout_ms)?;
                            context.configuration = Some(ToolConfiguration { timeout_ms: configuration.timeout_ms });
                            host.send(HostFrame::Configured).map_err(|_| error(Kind::RunnerProtocolFailed, "configuration acknowledgement failed"))?;
                            continue;
                        }
                        if matches!(frame.frame, RunnerFrame::InputConsumed) { input_ready = true; continue; }
                        #[cfg(windows)]
                        if let RunnerFrame::Done { result } = frame.frame { return result; }
                        #[cfg(not(windows))]
                        if let RunnerFrame::Stopped { result, cleanup_proven } = frame.frame {
                            if cleanup_proven { proven = true; return result; }
                            if let Err(failure) = result {
                                complete_reply(context, Err(failure.clone()));
                                context.handle.set_error(failure);
                            }
                            record_cleanup_failure(context, "supervisor descendant cleanup incomplete");
                            continue;
                        }
                        if context.configuration.is_none() && !matches!(frame.frame, RunnerFrame::LuaDiagnostic { .. }) { return Err(error(Kind::RunnerProtocolFailed, "worker request before configuration")); }
                        if let RunnerFrame::Host { request_id, method, arguments } = frame.frame {
                            if method == message::METHOD {
                                if pending_messages.len() >= message::MAX_HANDLES {
                                    return Err(error(Kind::RunnerProtocolFailed, "too many pending message requests"));
                                }
                                pending_messages.push(messages.respond(request_id, arguments));
                                continue;
                            }
                            pending_hosts.push(call_host(context.world.clone(),context.request.agent,context.request.id.clone(),context.handle.clone(),request_id,method,arguments));
                            continue;
                        }
                        let response = host_frame(context, frame.frame).await?;
                        host.send(response).map_err(|_| error(Kind::RunnerProtocolFailed, "runner input closed"))?;
                    }
                    Some(response) = pending_messages.next(), if !pending_messages.is_empty() => {
                        host.send(response).map_err(|_|error(Kind::RunnerProtocolFailed,"runner input closed"))?;
                    }
                    response = pending_hosts.next(), if !pending_hosts.is_empty() => {
                        let response = response.expect("nonempty pending host requests")?;
                        host.send(response).map_err(|_|error(Kind::RunnerProtocolFailed,"runner input closed"))?;
                    }
                    value = context.input.recv_from(), if input_ready && context.configuration.is_some() => {
                        let Some((value,source)) = value else { return Err(error(Kind::InputClosed, "task input channel closed")); };
                        host.send(HostFrame::Input { value,source }).map_err(|_| error(Kind::RunnerProtocolFailed, "runner input closed"))?;
                        input_ready = false;
                    }
                }
            }
        };
        std::panic::AssertUnwindSafe(exchange)
            .catch_unwind()
            .await
            .unwrap_or_else(|_| {
                Err(error(
                    Kind::TaskPanicked,
                    "tool host exchange panicked; reclaiming runner",
                ))
            })
    };
    messages.close();
    while pending_messages.next().await.is_some() {}
    drop(pending_messages);
    drop(messages);
    if let Err(failure) = &result {
        report_host_failure(context, failure).await;
        complete_reply(context, Err(failure.clone()));
        context.handle.set_error(failure.clone());
    }
    if let Err(failure) = cleanup_owner(context).await {
        result = Err(failure);
    }
    #[cfg(windows)]
    loop {
        match job.terminate_and_check() {
            Ok(true) => break,
            Ok(false) => (),
            Err(_) => record_cleanup_failure(context, "Windows job cleanup pending"),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    #[cfg(not(windows))]
    if !proven {
        signal_runner(pid);
        if result
            .as_ref()
            .is_err_and(|failure| failure.kind != Kind::Cancelled)
        {
            record_cleanup_failure(context, "runner cleanup pending; supervision retained");
        }
        loop {
            let cleanup = async {
                while let Some(frame) = read_json::<RunnerWire, _>(&mut stdout).await? {
                    if frame.protocol_version == 1 {
                        if let RunnerFrame::Stopped { cleanup_proven, .. } = frame.frame {
                            if cleanup_proven {
                                return Ok::<_, ToolError>(());
                            }
                            record_cleanup_failure(
                                context,
                                "supervisor descendant cleanup incomplete",
                            );
                        }
                    }
                }
                Err(error(
                    Kind::CleanupFailed,
                    "runner did not prove descendant cleanup",
                ))
            };
            match cleanup.await {
                Ok(()) => {
                    proven = true;
                    break;
                }
                _ => {
                    record_cleanup_failure(
                        context,
                        "runner cleanup remains unproven; supervision retained",
                    );
                    signal_runner(pid);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
    }
    drop(host);
    while child.wait().await.is_err() {
        record_cleanup_failure(context, "runner has not exited; supervision retained");
        #[cfg(not(windows))]
        signal_runner(pid);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Reap both pipe tasks before propagating any pipe error.
    let writer_result = writer
        .await
        .map_err(|_| error(Kind::RunnerProtocolFailed, "runner input task failed"));
    let diagnostic_result = diagnostics
        .await
        .map_err(|_| error(Kind::RunnerProtocolFailed, "runner diagnostic task failed"));
    writer_result??;
    diagnostic_result??;
    #[cfg(not(windows))]
    if !proven {
        result = Err(error(Kind::CleanupFailed, "runner cleanup unproven"));
    }
    result
}

#[cfg(target_os = "linux")]
fn descendants() -> std::io::Result<Vec<i32>> {
    let mut parents = std::collections::BTreeMap::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
        else {
            continue;
        };
        let stat = match std::fs::read_to_string(entry.path().join("stat")) {
            Ok(stat) => stat,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(nix::libc::ESRCH) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let Some((_, suffix)) = stat.rsplit_once(") ") else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid proc stat",
            ));
        };
        let ppid = suffix
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<i32>().ok())
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid proc parent")
            })?;
        parents.insert(pid, ppid);
    }
    let root = std::process::id() as i32;
    Ok(parents
        .keys()
        .copied()
        .filter(|pid| {
            let mut current = *pid;
            for _ in 0..parents.len() {
                match parents.get(&current) {
                    Some(parent) if *parent == root => return true,
                    Some(parent) => current = *parent,
                    None => break,
                }
            }
            false
        })
        .collect())
}
#[cfg(target_os = "linux")]
async fn cleanup_descendants() -> bool {
    loop {
        let children = match descendants() {
            Ok(children) => children,
            Err(error) => {
                eprintln!("supervisor descendant scan failed: {error}");
                return false;
            }
        };
        for pid in children {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
        loop {
            match nix::sys::wait::waitpid(
                nix::unistd::Pid::from_raw(-1),
                Some(nix::sys::wait::WaitPidFlag::WNOHANG),
            ) {
                Err(nix::errno::Errno::ECHILD) => return descendants().is_ok_and(|p| p.is_empty()),
                Ok(nix::sys::wait::WaitStatus::StillAlive) => break,
                Ok(_) => continue,
                Err(nix::errno::Errno::EINTR) => continue,
                Err(_) => return false,
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// Linux proves the adopted descendant tree empty. Darwin manages observed identities
// and the worker process group; rapidly reparented descendants retain the documented
// platform tracking race. No PID is signalled after its unique identity changes.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct SupervisorProcesses {
    #[cfg(target_os = "macos")]
    tracker: MacProcessTracker,
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
impl SupervisorProcesses {
    fn new() -> std::io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            nix::sys::prctl::set_child_subreaper(true).map_err(std::io::Error::from)?;
            Ok(Self {})
        }
        #[cfg(target_os = "macos")]
        {
            Ok(Self {
                tracker: MacProcessTracker::new()?,
            })
        }
    }
    fn started(&mut self, pid: i32) -> std::io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            self.tracker.group = Some(pid);
            self.tracker.poll()
        }
        #[cfg(target_os = "linux")]
        {
            let _ = pid;
            Ok(())
        }
    }
    fn poll(&mut self) -> std::io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            self.tracker.poll()
        }
        #[cfg(target_os = "linux")]
        {
            Ok(())
        }
    }
    async fn cleanup(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        {
            cleanup_descendants().await
        }
        #[cfg(target_os = "macos")]
        {
            self.tracker.cleanup().await
        }
    }
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct MacUniqueProcess {
    uuid: [u8; 16],
    unique: u64,
    parent_unique: u64,
    version: i32,
    original_parent_version: i32,
    reserved: [u64; 2],
}
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct MacShortProcess {
    pid: u32,
    parent: u32,
    group: u32,
    status: u32,
    command: [u8; 16],
    flags: u32,
    uid: u32,
    gid: u32,
    real_uid: u32,
    real_gid: u32,
    saved_uid: u32,
    saved_gid: u32,
    reserved: u32,
}
#[cfg(target_os = "macos")]
#[link(name = "proc")]
unsafe extern "C" {
    fn proc_listallpids(buffer: *mut nix::libc::c_void, size: i32) -> i32;
    fn proc_pidinfo(
        pid: i32,
        flavor: i32,
        arg: u64,
        buffer: *mut nix::libc::c_void,
        size: i32,
    ) -> i32;
}
#[cfg(target_os = "macos")]
fn mac_process(pid: i32) -> std::io::Result<Option<(MacUniqueProcess, MacShortProcess)>> {
    let mut unique = MacUniqueProcess::default();
    let mut short = MacShortProcess::default();
    for (flavor, pointer, size) in [
        (
            17,
            (&mut unique as *mut MacUniqueProcess).cast(),
            std::mem::size_of::<MacUniqueProcess>(),
        ),
        (
            13,
            (&mut short as *mut MacShortProcess).cast(),
            std::mem::size_of::<MacShortProcess>(),
        ),
    ] {
        let read = unsafe { proc_pidinfo(pid, flavor, 0, pointer, size as i32) };
        if read != size as i32 {
            let failure = std::io::Error::last_os_error();
            return match failure.raw_os_error() {
                Some(nix::libc::ESRCH | nix::libc::ENOENT) => Ok(None),
                _ => Err(failure),
            };
        }
    }
    let mut verified = MacUniqueProcess::default();
    let size = std::mem::size_of::<MacUniqueProcess>();
    let read = unsafe {
        proc_pidinfo(
            pid,
            17,
            0,
            (&mut verified as *mut MacUniqueProcess).cast(),
            size as i32,
        )
    };
    if read != size as i32 {
        let failure = std::io::Error::last_os_error();
        return match failure.raw_os_error() {
            Some(nix::libc::ESRCH | nix::libc::ENOENT) => Ok(None),
            _ => Err(failure),
        };
    }
    if verified.unique != unique.unique || short.pid != pid as u32 {
        return Ok(None);
    }
    Ok(Some((verified, short)))
}
#[cfg(target_os = "macos")]
struct MacProcessTracker {
    queue: std::os::fd::OwnedFd,
    owner: i32,
    group: Option<i32>,
    identities: std::collections::BTreeMap<u64, i32>,
}
#[cfg(target_os = "macos")]
impl MacProcessTracker {
    fn new() -> std::io::Result<Self> {
        use std::os::fd::FromRawFd;
        let queue = unsafe { nix::libc::kqueue() };
        if queue == -1 {
            return Err(std::io::Error::last_os_error());
        }
        let queue = unsafe { std::os::fd::OwnedFd::from_raw_fd(queue) };
        use std::os::fd::AsRawFd;
        if unsafe { nix::libc::fcntl(queue.as_raw_fd(), nix::libc::F_SETFD, nix::libc::FD_CLOEXEC) }
            == -1
        {
            return Err(std::io::Error::last_os_error());
        }
        let owner = std::process::id() as i32;
        let (identity, _) = mac_process(owner)?
            .ok_or_else(|| std::io::Error::other("supervisor identity unavailable"))?;
        let mut tracker = Self {
            queue,
            owner,
            group: None,
            identities: Default::default(),
        };
        tracker.remember(owner, identity.unique)?;
        Ok(tracker)
    }
    fn remember(&mut self, pid: i32, identity: u64) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        if self.identities.contains_key(&identity) {
            return Ok(());
        }
        let event = nix::libc::kevent {
            ident: pid as usize,
            filter: nix::libc::EVFILT_PROC,
            flags: nix::libc::EV_ADD | nix::libc::EV_CLEAR,
            fflags: nix::libc::NOTE_FORK | nix::libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let result = unsafe {
            nix::libc::kevent(
                self.queue.as_raw_fd(),
                &event,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if result == -1 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(nix::libc::ESRCH) {
                return Err(error);
            }
        }
        self.identities.insert(identity, pid);
        Ok(())
    }
    fn poll(&mut self) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;
        let mut events = [nix::libc::kevent {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        }; 64];
        let zero = nix::libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        loop {
            let count = unsafe {
                nix::libc::kevent(
                    self.queue.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    events.as_mut_ptr(),
                    events.len() as i32,
                    &zero,
                )
            };
            if count < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
            if count < events.len() as i32 {
                break;
            }
        }
        let size = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
        if size <= 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut ids = vec![0i32; size as usize + 256];
        let count = unsafe { proc_listallpids(ids.as_mut_ptr().cast(), (ids.len() * 4) as i32) };
        if count < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if count as usize >= ids.len() {
            return Err(std::io::Error::other(
                "process snapshot changed during scan",
            ));
        }
        let mut observed = Vec::new();
        for pid in ids.into_iter().take(count as usize).filter(|pid| *pid > 0) {
            match mac_process(pid) {
                Ok(Some(value)) => observed.push((pid, value)),
                Ok(None) => (),
                Err(error)
                    if matches!(
                        error.raw_os_error(),
                        Some(nix::libc::EPERM | nix::libc::EACCES)
                    ) && !self.identities.values().any(|known| *known == pid) => {}
                Err(error) => return Err(error),
            }
        }
        loop {
            // A numeric PGID is an ownership hint only while a live, already-known
            // identity anchors that group. After the group disappears its number
            // may be reused by an unrelated process.
            let mut group_owned = false;
            if let Some(group) = self.group {
                for (unique, pid) in &self.identities {
                    if *pid == self.owner {
                        continue;
                    }
                    if let Some((identity, process)) = mac_process(*pid)? {
                        if identity.unique == *unique
                            && process.status != 5
                            && process.group as i32 == group
                        {
                            group_owned = true;
                            break;
                        }
                    }
                }
            }
            let mut added = false;
            for (pid, (identity, process)) in &observed {
                if !self.identities.contains_key(&identity.unique)
                    && (self.identities.contains_key(&identity.parent_unique)
                        || (group_owned && self.group == Some(process.group as i32)))
                {
                    self.remember(*pid, identity.unique)?;
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
        Ok(())
    }
    fn alive(&self) -> std::io::Result<Vec<i32>> {
        let mut alive = Vec::new();
        for (unique, pid) in &self.identities {
            if *pid == self.owner {
                continue;
            }
            if let Some((identity, process)) = mac_process(*pid)? {
                // Darwin SZOMB=5: execution has ended; the real parent owns reaping.
                if identity.unique == *unique && process.status != 5 {
                    alive.push(*pid);
                }
            }
        }
        Ok(alive)
    }
    async fn cleanup(&mut self) -> bool {
        loop {
            if let Err(error) = self.poll() {
                eprintln!("supervisor process scan failed: {error}");
                return false;
            }
            let processes = match self.alive() {
                Ok(value) => value,
                Err(error) => {
                    eprintln!("supervisor identity check failed: {error}");
                    return false;
                }
            };
            if processes.is_empty() {
                return true;
            }
            // Recheck each unique identity immediately before signalling to exclude reused PIDs.
            for signal in [nix::libc::SIGSTOP, nix::libc::SIGKILL] {
                if signal == nix::libc::SIGKILL && self.poll().is_err() {
                    return false;
                }
                for (unique, pid) in &self.identities {
                    if *pid == self.owner {
                        continue;
                    }
                    match mac_process(*pid) {
                        Ok(Some((identity, process)))
                            if identity.unique == *unique && process.status != 5 =>
                        {
                            let result = unsafe { nix::libc::kill(*pid, signal) };
                            if result == -1
                                && std::io::Error::last_os_error().raw_os_error()
                                    != Some(nix::libc::ESRCH)
                            {
                                return false;
                            }
                        }
                        Ok(_) => (),
                        Err(_) => return false,
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn shutdown_signal() -> std::io::Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hangup = signal(SignalKind::hangup())?;
    tokio::select! { _ = term.recv() => {}, _ = interrupt.recv() => {}, _ = hangup.recv() => {} }
    Ok(())
}

#[cfg(windows)]
async fn shutdown_signal() -> std::io::Result<()> {
    tokio::signal::ctrl_c().await
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
async fn supervisor_main(args: Vec<std::ffi::OsString>) -> i32 {
    let wrapper = match args.as_slice() {
        [] => None,
        [mode] if mode == "--margatroid-tool-supervisor" => None,
        [mode, flag, script] if mode == "--margatroid-tool-supervisor" && flag == "--wrapper" => {
            Some(script)
        }
        _ => return 2,
    };
    #[cfg(not(windows))]
    let Ok(mut processes) = SupervisorProcesses::new() else {
        return 3;
    };
    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    let mut input = BufReader::new(tokio::io::stdin());
    let request = tokio::select! {
        request = read_json::<RunnerRequest, _>(&mut input) => request,
        _ = &mut shutdown => return 3,
    };
    let Ok(Some(request)) = request else {
        return 2;
    };
    if request.protocol_version != RunnerRequest::VERSION || request.limits.validate().is_err() {
        return 2;
    }

    let Ok(executable) = std::env::current_exe() else {
        return 3;
    };
    if wrapper.is_some_and(|script| !Path::new(script).is_file()) {
        #[cfg(windows)]
        return send_windows_result(
            &mut tokio::io::stdout(),
            Err(error(Kind::RunnerStartFailed, "wrapper unavailable")),
        )
        .await;
        #[cfg(not(windows))]
        {
            let frame = RunnerWire {
                protocol_version: 1,
                frame: RunnerFrame::Stopped {
                    result: Err(error(
                        Kind::RunnerStartFailed,
                        "restricted worker could not start",
                    )),
                    cleanup_proven: true,
                },
            };
            let _ = write_json(&mut tokio::io::stdout(), &frame).await;
            return 0;
        }
    }
    let mut command = if let Some(script) = wrapper {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let Some(root) = std::env::var_os("SystemRoot") else {
                return 3;
            };
            let mut cmd =
                tokio::process::Command::new(PathBuf::from(root).join(r"System32\cmd.exe"));
            // The command line is constant. Expand quoted paths once, with
            // delayed expansion and AutoRun disabled, even for % and ! in names.
            let Some(path) = Path::new(script).to_str() else {
                return 3;
            };
            let path = path
                .strip_prefix(r"\\?\")
                .filter(|p| p.as_bytes().get(1) == Some(&b':'))
                .unwrap_or(path);
            cmd.env("MARGATROID_WRAPPER", path)
                .env("MARGATROID_WORKER", &executable)
                .env("MARGATROID_TASK_TEMP", &request.context.temp_dir);
            cmd.as_std_mut().raw_arg(r#"/d /v:off /s /c ""%MARGATROID_WRAPPER%" "%MARGATROID_WORKER%" --margatroid-tool-worker""#);
            cmd
        }
        #[cfg(not(windows))]
        {
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.arg(script)
                .arg(&executable)
                .arg("--margatroid-tool-worker");
            cmd
        }
    } else {
        let mut cmd = tokio::process::Command::new(&executable);
        cmd.arg("--margatroid-tool-worker");
        cmd
    };
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(target_os = "macos")]
    unsafe {
        command.pre_exec(|| {
            if nix::libc::setpgid(0, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut output = tokio::io::stdout();
    let mut configuration: Option<ToolConfiguration> = None;
    let result = match command.spawn() {
        Err(_) => Err(error(
            Kind::RunnerStartFailed,
            "restricted worker could not start",
        )),
        Ok(mut worker) => {
            #[cfg(not(windows))]
            if let Some(pid) = worker.id() {
                // A failed first sample is retried by the active tracker and cleanup loop.
                if let Err(failure) = processes.started(pid as i32) {
                    eprintln!("supervisor process registration failed: {failure}");
                }
            }
            let mut worker_input = worker.stdin.take().expect("worker stdin piped");
            let diagnostics = tokio::spawn(diagnostic_drain(
                worker.stderr.take().expect("worker stderr piped"),
            ));
            let mut worker_output =
                BufReader::new(worker.stdout.take().expect("worker stdout piped"));
            let exchange = async {
                write_json(&mut worker_input, &request).await?;
                let mut acknowledged = false;
                loop {
                    tokio::select! {
                        frame = read_json::<RunnerWire, _>(&mut worker_output) => {
                            let frame = frame?.ok_or_else(|| {
                                #[cfg(windows)]
                                if wrapper.is_some() && configuration.is_none() {
                                    return error(Kind::RunnerStartFailed, "CMD wrapper exited before configuration; check the wrapper and sandbox dependencies");
                                }
                                error(Kind::ExecutionFailed, "worker exited without terminal frame")
                            })?;
                            if frame.protocol_version != 1 { return Err(error(Kind::RunnerProtocolFailed, "worker protocol version mismatch")); }
                            match frame.frame {
                                RunnerFrame::Configured { configuration: value } => {
                                    if configuration.is_some() { return Err(error(Kind::RunnerProtocolFailed, "duplicate worker configuration")); }
                                    let value = ToolConfiguration { timeout_ms: value.timeout_ms };
                                    value.validate()?;
                                    configuration = Some(value);
                                    write_json(&mut output, &frame).await?;
                                }
                                RunnerFrame::Done { result } => return result,
                                RunnerFrame::Stopped { .. } => return Err(error(Kind::RunnerProtocolFailed, "worker cannot claim descendant cleanup")),
                                RunnerFrame::LuaDiagnostic { .. } => write_json(&mut output, &frame).await?,
                                _ if acknowledged => write_json(&mut output, &frame).await?,
                                _ => return Err(error(Kind::RunnerProtocolFailed, "worker request before configuration acknowledgement")),
                            }
                        }
                        frame = read_json::<HostWire, _>(&mut input) => {
                            let frame = frame?.ok_or_else(|| error(Kind::Cancelled, "supervisor host input closed"))?;
                            if frame.protocol_version != 1 { return Err(error(Kind::RunnerProtocolFailed, "host protocol version mismatch")); }
                            if matches!(frame.frame, HostFrame::Configured) {
                                if acknowledged { return Err(error(Kind::RunnerProtocolFailed, "duplicate configuration acknowledgement")); }
                                configuration.ok_or_else(|| error(Kind::RunnerProtocolFailed, "configuration acknowledgement before configuration"))?;
                                acknowledged = true;
                            } else if !acknowledged && !matches!(frame.frame, HostFrame::Response { .. }) { return Err(error(Kind::RunnerProtocolFailed, "host frame before configuration acknowledgement")); }
                            write_json(&mut worker_input, &frame).await?;
                        }
                    }
                }
            };
            #[cfg(windows)]
            let result = tokio::select! {
                result = exchange => result,
                _ = &mut shutdown => Err(error(Kind::Cancelled, "supervisor shutdown requested")),
            };
            #[cfg(not(windows))]
            let result = {
                tokio::pin!(exchange);
                loop {
                    tokio::select! {
                        result = &mut exchange => break result,
                        _ = &mut shutdown => break Err(error(Kind::Cancelled, "supervisor shutdown requested")),
                        _ = tokio::time::sleep(Duration::from_millis(20)) => {
                            if let Err(failure) = processes.poll() {
                                eprintln!("supervisor process tracking failed: {failure}");
                                break Err(error(Kind::CleanupFailed, "supervisor process tracking failed"));
                            }
                        }
                    }
                }
            };
            drop(worker_input);
            #[cfg(windows)]
            {
                // The host owns the job, including this supervisor. Tell it
                // the result before it drains the job and both host pipes.
                diagnostics.abort();
                let _ = diagnostics.await;
                result
            }
            #[cfg(not(windows))]
            {
                while !processes.cleanup().await {
                    let frame = RunnerWire {
                        protocol_version: 1,
                        frame: RunnerFrame::Stopped {
                            result: Err(error(Kind::CleanupFailed, "supervisor cleanup pending")),
                            cleanup_proven: false,
                        },
                    };
                    let _ = write_json(&mut output, &frame).await;
                }
                let _ = worker.wait().await;
                let _ = tokio::io::copy(&mut worker_output, &mut tokio::io::sink()).await;
                let _ = diagnostics.await;
                result
            }
        }
    };
    #[cfg(windows)]
    {
        send_windows_result(&mut output, result).await
    }
    #[cfg(not(windows))]
    {
        while !processes.cleanup().await {
            let frame = RunnerWire {
                protocol_version: 1,
                frame: RunnerFrame::Stopped {
                    result: Err(error(Kind::CleanupFailed, "supervisor cleanup pending")),
                    cleanup_proven: false,
                },
            };
            let _ = write_json(&mut output, &frame).await;
        }
        let frame = RunnerWire {
            protocol_version: 1,
            frame: RunnerFrame::Stopped {
                result,
                cleanup_proven: true,
            },
        };
        if write_json(&mut output, &frame).await.is_ok() {
            0
        } else {
            3
        }
    }
}

#[cfg(windows)]
async fn send_windows_result(output: &mut tokio::io::Stdout, result: Result<(), ToolError>) -> i32 {
    let frame = RunnerWire {
        protocol_version: 1,
        frame: RunnerFrame::Done { result },
    };
    if write_json(output, &frame).await.is_ok() {
        0
    } else {
        3
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
async fn supervisor_main(_: Vec<std::ffi::OsString>) -> i32 {
    3
}

pub async fn runner_main() -> i32 {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args != [std::ffi::OsString::from("--margatroid-tool-worker")] {
        return supervisor_main(args).await;
    }
    let mut input = BufReader::new(tokio::io::stdin());
    let Ok(Some(request)) = read_json::<RunnerRequest, _>(&mut input).await else {
        return 2;
    };
    if request.protocol_version != RunnerRequest::VERSION || request.limits.validate().is_err() {
        return 2;
    }

    let result = run_tool_worker(request, input).await;
    let frame = RunnerWire {
        protocol_version: 1,
        frame: RunnerFrame::Done { result },
    };
    if write_json(&mut tokio::io::stdout(), &frame).await.is_ok() {
        0
    } else {
        3
    }
}

impl WorkerBridge {
    async fn call(&self, frame: impl FnOnce(String) -> RunnerFrame) -> Result<Value, ToolError> {
        let request_id = self.sequence.fetch_add(1, Ordering::Relaxed).to_string();
        let (sender, receiver) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .insert(request_id.clone(), sender);
        let sent = write_json(
            &mut *self.output.lock().await,
            &RunnerWire {
                protocol_version: 1,
                frame: frame(request_id.clone()),
            },
        )
        .await;
        let result = match sent {
            Err(error) => Err(error),
            Ok(()) => receiver
                .await
                .map_err(|_| error(Kind::InputClosed, "task host connection closed"))
                .and_then(|result| result),
        };
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&request_id);
        result
    }
}

async fn worker_host_input<R: AsyncBufRead + Unpin>(
    mut reader: R,
    bridge: SharedBridge,
    input: mpsc::Sender<(Value, Option<tool_core::TaskSource>)>,
) {
    let result = async {
        while let Some(frame) = read_json::<HostWire, _>(&mut reader).await? {
            if frame.protocol_version != 1 {
                return Err(error(Kind::RunnerProtocolFailed, "host version mismatch"));
            }
            match frame.frame {
                HostFrame::Configured => {
                    return Err(error(
                        Kind::RunnerProtocolFailed,
                        "duplicate configuration acknowledgement",
                    ));
                }
                HostFrame::Input { value, source } => {
                    input.try_send((value, source)).map_err(|err| {
                        let message = match err {
                            mpsc::error::TrySendError::Closed(_) => "Lua input closed",
                            mpsc::error::TrySendError::Full(_) => "previous Lua input not consumed",
                        };
                        error(Kind::RunnerProtocolFailed, message)
                    })?
                }
                HostFrame::Response { request_id, result } => {
                    if let Some(reply) = bridge
                        .pending
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .remove(&request_id)
                    {
                        let _ = reply.send(result);
                    }
                }
            }
        }
        Ok::<(), ToolError>(())
    }
    .await;
    let failure = result
        .err()
        .unwrap_or_else(|| error(Kind::InputClosed, "task host connection closed"));
    let pending = std::mem::take(
        &mut *bridge
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner()),
    );
    for (_, sender) in pending {
        let _ = sender.send(Err(failure.clone()));
    }
}

async fn run_tool_worker<R: AsyncBufRead + Unpin + Send + 'static>(
    request: RunnerRequest,
    input: R,
) -> Result<(), ToolError> {
    request.limits.validate()?;
    let mut input = input;
    let (lua, host) = lua_runtime_core::create_environment(
        host::HostDefinition {
            kind: host::HostKind::Tool,
            context: request
                .context
                .public_value()
                .map_err(|_| error(Kind::InvalidRequest, "invalid tool context"))?,
        },
        request.limits.lua_vm_memory_bytes,
    )
    .map_err(lua_failure)?;
    let deadline = Arc::new(Mutex::new(None::<Instant>));
    let hook_deadline = deadline.clone();
    lua.set_global_hook(
        HookTriggers::new().every_nth_instruction(1000),
        move |_, _| {
            if hook_deadline
                .lock()
                .unwrap_or_else(|failure| failure.into_inner())
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                return Err(mlua::Error::external(error(
                    Kind::Timeout,
                    "Lua execution deadline exceeded",
                )));
            }
            Ok(VmState::Continue)
        },
    )
    .map_err(lua_failure)?;
    let globals = lua.globals();
    // Configuration runs with only the metadata API; execution capabilities are
    // installed after the host accepts the configuration.
    let execution_globals = lua_runtime_core::configuration_globals(&lua).map_err(lua_failure)?;
    // Registering async userdata methods may load the coroutine library in mlua.
    globals
        .set("coroutine", LuaValue::Nil)
        .map_err(lua_failure)?;
    let loaded = lua_runtime_core::load_program(
        &lua,
        &request.program,
        Path::new(&request.context.source_origin),
    );
    if let Err(failure) = loaded {
        return Err(report_startup_failure(
            &request,
            &mut input,
            "load",
            failure,
            Kind::InvalidDefinition,
        )
        .await);
    }
    let configure = match globals.get::<mlua::Function>("configure") {
        Ok(configure) => configure,
        Err(failure) => {
            return Err(report_startup_failure(
                &request,
                &mut input,
                "configure",
                failure,
                Kind::InvalidDefinition,
            )
            .await);
        }
    };
    let inputs = host::entry_arguments(&lua, &request.arguments, request.binding.as_ref())
        .map_err(lua_failure)?;
    let configured: LuaValue = match configure.call(inputs) {
        Ok(value) => value,
        Err(failure) => {
            return Err(report_startup_failure(
                &request,
                &mut input,
                "configure",
                failure,
                Kind::InvalidDefinition,
            )
            .await);
        }
    };
    let (configuration, lifetime) = match parse_configuration(configured) {
        Ok(value) => value,
        Err(failure) => {
            return Err(report_startup_failure(
                &request,
                &mut input,
                "configure",
                mlua::Error::external(failure),
                Kind::InvalidDefinition,
            )
            .await);
        }
    };
    write_json(
        &mut tokio::io::stdout(),
        &RunnerWire {
            protocol_version: 1,
            frame: RunnerFrame::Configured { configuration },
        },
    )
    .await?;
    let acknowledgement = read_json::<HostWire, _>(&mut input).await?;
    if !matches!(
        acknowledgement,
        Some(HostWire {
            protocol_version: 1,
            frame: HostFrame::Configured
        })
    ) {
        return Err(error(
            Kind::RunnerProtocolFailed,
            "expected tool configuration acknowledgement",
        ));
    }
    let execution_deadline = lifetime.timeout().map(|timeout| Instant::now() + timeout);
    *deadline
        .lock()
        .unwrap_or_else(|failure| failure.into_inner()) = execution_deadline;
    lua_runtime_core::enable_execution(&lua, execution_globals).map_err(lua_failure)?;
    // The host waits for InputConsumed before forwarding another value.
    let (sender, receiver) = mpsc::channel(1);
    let finish = CancellationToken::new();
    let bridge = Arc::new(WorkerBridge {
        output: tokio::sync::Mutex::new(tokio::io::stdout()),
        pending: Mutex::new(BTreeMap::new()),
        input: tokio::sync::Mutex::new(receiver),
        sequence: AtomicU64::new(1),
        finish: finish.clone(),
    });
    let host_reader = tokio::spawn(worker_host_input(input, bridge.clone(), sender));
    globals
        .set(
            "print",
            lua.create_function(|_, values: mlua::MultiValue| {
                eprintln!(
                    "{}",
                    values
                        .into_iter()
                        .map(|value| match value {
                            LuaValue::String(value) => value.to_string_lossy(),
                            value => format!("{value:?}"),
                        })
                        .collect::<Vec<_>>()
                        .join("\t")
                );
                Ok(())
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let io: mlua::Table = globals.get("io").map_err(lua_failure)?;
    let diagnostic: LuaValue = io.get("stderr").map_err(lua_failure)?;
    io.get::<mlua::Function>("output")
        .map_err(lua_failure)?
        .call::<()>(diagnostic.clone())
        .map_err(lua_failure)?;
    io.set("stdout", diagnostic).map_err(lua_failure)?;
    io.set(
        "popen",
        lua.create_function(|_, _: mlua::MultiValue| {
            Err::<(), _>(mlua::Error::external(error(
                Kind::InvalidRequest,
                "use margatroid.process:start for subprocesses",
            )))
        })
        .map_err(lua_failure)?,
    )
    .map_err(lua_failure)?;
    let os: mlua::Table = globals.get("os").map_err(lua_failure)?;
    os.set(
        "execute",
        lua.create_function(|_, _: mlua::MultiValue| {
            Err::<(), _>(mlua::Error::external(error(
                Kind::InvalidRequest,
                "use margatroid.process:start for subprocesses",
            )))
        })
        .map_err(lua_failure)?,
    )
    .map_err(lua_failure)?;
    os.set(
        "exit",
        lua.create_function(|_, _: mlua::MultiValue| {
            Err::<(), _>(mlua::Error::external(error(
                Kind::InvalidRequest,
                "use margatroid.task:finish for task exit",
            )))
        })
        .map_err(lua_failure)?,
    )
    .map_err(lua_failure)?;
    let callbacks = lua.create_table().map_err(lua_failure)?;
    install_log_callback(&lua, &callbacks, bridge.clone(), request.context.clone())
        .map_err(lua_failure)?;
    let task_bridge = bridge.clone();
    callbacks
        .set(
            "task_append_output",
            lua.create_async_function(move |lua, value: LuaValue| {
                let bridge = task_bridge.clone();
                async move {
                    let value = lua.from_value::<Value>(value)?;
                    bridge
                        .call(|request_id| RunnerFrame::Write { request_id, value })
                        .await
                        .map_err(mlua::Error::external)?;
                    Ok(())
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let task_bridge = bridge.clone();
    callbacks
        .set(
            "task_replace_output",
            lua.create_async_function(move |lua, value: LuaValue| {
                let bridge = task_bridge.clone();
                async move {
                    let value = lua.from_value::<Value>(value)?;
                    bridge
                        .call(|request_id| RunnerFrame::Replace { request_id, value })
                        .await
                        .map_err(mlua::Error::external)?;
                    Ok(())
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let peer_bridge = bridge.clone();
    host::install_peer_operations(&lua, &callbacks, move |method, arguments| {
        let bridge = peer_bridge.clone();
        async move {
            bridge
                .call(|request_id| RunnerFrame::Host {
                    request_id,
                    method: method.into(),
                    arguments,
                })
                .await
                .map_err(mlua::Error::external)
        }
    })
    .map_err(lua_failure)?;
    for method in ["agent_create", "agent_info", "agent_data_dir", "wait"] {
        let bridge = bridge.clone();
        callbacks
            .set(
                method,
                lua.create_async_function(move |lua, value: LuaValue| {
                    let bridge = bridge.clone();
                    async move {
                        let arguments = host::data::from_lua(&lua, value)?;
                        let result = bridge
                            .call(|request_id| RunnerFrame::Host {
                                request_id,
                                method: method.into(),
                                arguments,
                            })
                            .await
                            .map_err(mlua::Error::external)?;
                        host::data::to_lua(&lua, result)
                    }
                })
                .map_err(lua_failure)?,
            )
            .map_err(lua_failure)?;
    }
    let stop_bridge = bridge.clone();
    callbacks
        .set(
            "agent_stop",
            lua.create_async_function(move |lua, target: String| {
                let bridge = stop_bridge.clone();
                async move {
                    let value = bridge
                        .call(|request_id| RunnerFrame::Host {
                            request_id,
                            method: "agent_stop".into(),
                            arguments: serde_json::json!(target),
                        })
                        .await
                        .map_err(mlua::Error::external)?;
                    data::to_lua(&lua, value)
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let workspace_bridge = bridge.clone();
    callbacks
        .set(
            "workspace_agents",
            lua.create_async_function(move |lua, ()| {
                let bridge = workspace_bridge.clone();
                async move {
                    let value = bridge
                        .call(|request_id| RunnerFrame::WorkspaceAgents { request_id })
                        .await
                        .map_err(mlua::Error::external)?;
                    data::to_lua(&lua, value)
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let inject_bridge = bridge.clone();
    callbacks
        .set(
            "tools_register",
            lua.create_async_function(move |lua, value: LuaValue| {
                let bridge = inject_bridge.clone();
                async move {
                    let registration = lua.from_value::<RegisterToolsRequest>(value)?;
                    bridge
                        .call(|request_id| RunnerFrame::Inject {
                            request_id,
                            registration,
                        })
                        .await
                        .map_err(mlua::Error::external)?;
                    Ok(())
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let task_bridge = bridge.clone();
    callbacks
        .set(
            "task_return_result",
            lua.create_async_function(move |lua, value: LuaValue| {
                let bridge = task_bridge.clone();
                async move {
                    let value = lua.from_value::<Value>(value)?;
                    parse_tool_result(&value).map_err(mlua::Error::external)?;
                    bridge
                        .call(|request_id| RunnerFrame::Return { request_id, value })
                        .await
                        .map_err(mlua::Error::external)?;
                    Ok(())
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let task_bridge = bridge.clone();
    callbacks
        .set(
            "task_list",
            lua.create_async_function(move |lua, arguments: mlua::MultiValue| {
                let bridge = task_bridge.clone();
                async move {
                    let arguments = host::task_list_arguments(arguments)?;
                    let value = bridge
                        .call(|request_id| RunnerFrame::Host {
                            request_id,
                            method: "task_list".into(),
                            arguments,
                        })
                        .await
                        .map_err(mlua::Error::external)?;
                    data::to_lua(&lua, value)
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let task_bridge = bridge.clone();
    let own_id = request.context.task_id.clone();
    let own_agent = request.context.agent_address.clone();
    callbacks
        .set(
            "task_read_output",
            lua.create_async_function(move |lua, values: mlua::MultiValue| {
                let bridge = task_bridge.clone();
                let own_id = own_id.clone();
                let own_agent = own_agent.clone();
                async move {
                    let (target, expected) = task_reference(&lua, values, &own_agent, &own_id)?;
                    let value = bridge
                        .call(|request_id| RunnerFrame::Read {
                            request_id,
                            target,
                            expected,
                        })
                        .await
                        .map_err(mlua::Error::external)?;
                    data::to_lua(&lua, value)
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let task_bridge = bridge.clone();
    callbacks
        .set(
            "task_send",
            lua.create_async_function(move |lua, args: mlua::MultiValue| {
                let bridge = task_bridge.clone();
                async move {
                    let mut args = host::send_arguments(&lua, args)?;
                    let target = crate::services::task_reference(args["target"].take())
                        .map_err(mlua::Error::external)?;
                    let value = args["value"].take();
                    let with_source = args["with_source"]
                        .as_bool()
                        .ok_or_else(|| mlua::Error::runtime("missing source selection"))?;
                    let expected = serde_json::from_value(args["expected"].take())
                        .map_err(mlua::Error::external)?;
                    bridge
                        .call(|request_id| RunnerFrame::Send {
                            request_id,
                            target,
                            value,
                            with_source,
                            expected,
                        })
                        .await
                        .map_err(mlua::Error::external)?;
                    Ok(())
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let task_bridge = bridge.clone();
    let own_id = request.context.task_id.clone();
    let own_agent = request.context.agent_address.clone();
    callbacks
        .set(
            "task_finish",
            lua.create_async_function(move |lua, values: mlua::MultiValue| {
                let bridge = task_bridge.clone();
                let own_id = own_id.clone();
                let own_agent = own_agent.clone();
                async move {
                    let (target, expected) = task_reference(&lua, values, &own_agent, &own_id)?;
                    if expected.is_none() && target.task_id == own_id && target.agent == own_agent {
                        bridge.finish.cancel();
                        return std::future::pending::<mlua::Result<()>>().await;
                    }
                    bridge
                        .call(|request_id| RunnerFrame::Finish {
                            request_id,
                            target,
                            expected,
                        })
                        .await
                        .map_err(mlua::Error::external)?;
                    Ok(())
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let task_bridge = bridge.clone();
    callbacks
        .set(
            "task_receive",
            lua.create_async_function(move |lua, args: mlua::MultiValue| {
                let bridge = task_bridge.clone();
                async move {
                    let [] = host::args(args)?;
                    let (value, source) =
                        bridge.input.lock().await.recv().await.ok_or_else(|| {
                            mlua::Error::external(error(Kind::InputClosed, "task input closed"))
                        })?;
                    let consumed = bridge.clone();
                    tokio::spawn(async move {
                        let mut output = consumed.output.lock().await;
                        let _ = write_json(
                            &mut *output,
                            &RunnerWire {
                                protocol_version: 1,
                                frame: RunnerFrame::InputConsumed,
                            },
                        )
                        .await;
                    });
                    let source = host::peer_value(
                        &lua,
                        serde_json::to_value(source).map_err(mlua::Error::external)?,
                    )?;
                    Ok((data::to_lua(&lua, value)?, source))
                }
            })
            .map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    callbacks
        .set("time_sleep", host::install_sleep(&lua).map_err(lua_failure)?)
        .map_err(lua_failure)?;
    callbacks
        .set(
            "wait_any",
            host::install_wait_any(&lua).map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let http = host::http::HttpContext::new(finish.clone(), execution_deadline)
        .map_err(|failure| error(Kind::ExecutionFailed, failure.to_string()))?;
    callbacks
        .set(
            "http_request",
            host::http::install_http(&lua, http.clone()).map_err(lua_failure)?,
        )
        .map_err(lua_failure)?;
    let (processes, process_start) =
        process::install_process(&lua, request.context.project_root.clone())
            .map_err(lua_failure)?;
    callbacks
        .set("process_start", process_start)
        .map_err(lua_failure)?;
    data::install(&lua, &callbacks, request.context.project_root.clone()).map_err(lua_failure)?;
    if request.context.project_root.as_os_str().is_empty() {
        for method in [
            "process_start",
            "files_read",
            "files_write",
            "files_list",
            "files_info",
            "files_create_directory",
        ] {
            callbacks
                .set(
                    method,
                    lua.create_function(|_, _: mlua::MultiValue| -> mlua::Result<()> {
                        Err(mlua::Error::external(error(
                            Kind::InvalidRequest,
                            "this invocation has no working directory capability",
                        )))
                    })
                    .map_err(lua_failure)?,
                )
                .map_err(lua_failure)?;
        }
    }
    message::install(&lua, &callbacks, bridge.clone()).map_err(lua_failure)?;
    host::Margatroid::enable(&host, callbacks).map_err(lua_failure)?;
    let execution = async {
        if let Some(execute) = globals.get::<Option<mlua::Function>>("execute")? {
            let inputs = host::entry_arguments(&lua, &request.arguments, request.binding.as_ref())?;
            execute.call_async::<LuaValue>(inputs).await?;
        }
        Ok::<(), mlua::Error>(())
    };
    let result = tokio::select! {
        biased;
        () = finish.cancelled() => Ok(()),
        result = execution => match result {
            Ok(()) => Ok(()),
            Err(failure) => {
                let brief = lua_failure(failure.clone());
                if should_diagnose(&brief) {
                    let record = diagnostic_record(&request.context, "execute", &failure, &brief);
                    if let Err(log_failure) = bridge.call(|request_id| RunnerFrame::LuaDiagnostic { request_id, record }).await {
                        eprintln!("tool diagnostic transport failed: {log_failure}; original: {failure}");
                    }
                }
                Err(brief)
            }
        },
        _ = wait_deadline(execution_deadline.map(tokio::time::Instant::from_std)) => Err(error(Kind::Timeout, "Lua execution deadline exceeded")),
    };
    http.close_and_wait().await;
    host_reader.abort();
    let _ = host_reader.await;
    processes
        .cleanup()
        .await
        .map_err(|failure| error(Kind::CleanupFailed, failure.to_string()))?;
    result
}

async fn wait_deadline(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn parse_configuration(
    value: LuaValue,
) -> Result<(host::LuaConfiguration, ToolConfiguration), ToolError> {
    let parsed = host::parse_configuration(value)
        .map_err(|message| error(Kind::InvalidDefinition, message))?;
    let configuration = ToolConfiguration {
        timeout_ms: parsed.timeout_ms,
    };
    configuration.validate()?;
    Ok((parsed, configuration))
}

#[cfg(test)]
#[cfg(test)]
fn test_tasks() -> tool_core::ToolTasks {
    let mut app = core_plugin::App::new();
    let _owner = app.world_mut().spawn();
    tool_core::ToolTasks::new()
}

#[cfg(test)]
fn test_agent_context() -> agent_core::AgentUpdateContext {
    agent_core::AgentUpdateContext::new(|_, _, _| Vec::new(), |_, _| {})
}

fn task_reference(
    lua: &Lua,
    values: mlua::MultiValue,
    agent: &str,
    id: &str,
) -> mlua::Result<(TaskReference, Option<String>)> {
    let mut args = host::task_target_arguments(lua, values, (agent, id, None))?;
    let target =
        crate::services::task_reference(args["target"].take()).map_err(mlua::Error::external)?;
    let expected =
        serde_json::from_value(args["expected"].take()).map_err(mlua::Error::external)?;
    Ok((target, expected))
}

#[cfg(test)]
mod world_sender_tests {
    use super::*;
    use tool_resource_core::InjectedToolDefinition;
    async fn inject_test(
        context: &ToolExecutionContext,
        tools: Vec<InjectedToolDefinition>,
    ) -> Result<(), ToolError> {
        inject_tools(context, RegisterToolsRequest { agent: None, tools }).await
    }
    fn snapshot(world: &World, agent: core_plugin::Entity) -> Vec<(String, ToolEntry)> {
        world
            .get_component::<Tools>(agent)
            .unwrap()
            .iter()
            .map(|(alias, entry)| (alias.clone(), entry.clone()))
            .collect()
    }
    use app_runtime_plugin::RuntimePlugin;
    use async_runtime_plugin::AsyncRuntimePlugin;
    use core_plugin::App;
    use tool_core::ToolExecutionLimits;
    use workspace_core::WorkspaceState;

    struct TestStorageDirectory {
        _directory: tempfile::TempDir,
    }
    impl core_plugin::Resource for TestStorageDirectory {}

    #[test]
    fn tool_api_version_rejects_non_integer_types_before_execution() {
        let lua = Lua::new();
        for invalid in ["'1'", "true", "1.0", "1.5", "{}", "function() end"] {
            let value = lua
                .load(format!("return {{timeout_ms=0, api_version={invalid}}}"))
                .eval()
                .unwrap();
            let Err(error) = parse_configuration(value) else {
                panic!("accepted {invalid}");
            };
            assert_eq!(error.kind, Kind::InvalidDefinition);
            assert!(error.message.contains("api_version"));
        }
    }

    #[tokio::test]
    async fn tool_api_version_warning_survives_unbound_startup_and_agent_creation() {
        let (_app, _sender, mut context) = injection_fixture();
        let storage = context.storage.take().unwrap();
        let message = host::api_version_warning(Some(12)).unwrap();
        warn_version(&context, message.clone()).await;
        let record = context.version_warning.get().unwrap().clone();
        crate::services::persist_driver_warning(storage.clone(), record, &json!("/demo/child"))
            .await;
        let logs = storage_core::read_agent_logs(&storage, None, 10).unwrap();
        assert_eq!(logs.len(), 1);
        let record = &logs[0].record;
        assert_eq!(record.source, AgentLogSource::Driver);
        assert_eq!(record.level, AgentLogLevel::Warn);
        assert_eq!(record.stage, "configure");
        assert_eq!(record.message, message);
        assert_eq!(
            record.context_json.as_ref().unwrap()["agent"],
            "/demo/child"
        );
    }

    #[tokio::test]
    async fn ancestor_finish_releases_cancelled_caller_while_target_cleanup_continues() {
        let (mut app, _sender, mut context) = injection_fixture();
        let caller_cancel = context.handle.cancel_token();
        let caller_exited = Arc::new(tokio::sync::Notify::new());
        let target_finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let exit = caller_exited.clone();
        let finished = target_finished.clone();
        let finish: tool_core::TaskFinish = Arc::new(move |_| {
            let cancel = caller_cancel.clone();
            let exit = exit.clone();
            let finished = finished.clone();
            let (tx, rx) = oneshot::channel();
            tokio::spawn(async move {
                // Closing the ancestor cancels this child but cannot finish until
                // the child's blocked Host call has unwound.
                cancel.cancel();
                exit.notified().await;
                finished.store(true, Ordering::Release);
                let _ = tx.send(Ok(()));
            });
            Box::pin(async move { rx.await.unwrap() })
        });
        let (tx, _rx) = oneshot::channel();
        let (target, _input) = ToolTaskHandle::new(
            &ToolExecutionLimits::default(),
            "ancestor".into(),
            "driver".into(),
            tx,
            context.tasks.update_context(),
            None,
            finish,
        )
        .unwrap();
        context.tasks.register("ancestor".into(), target).unwrap();
        let request = host_frame(
            &mut context,
            RunnerFrame::Finish {
                request_id: "finish".into(),
                expected: None,
                target: TaskReference {
                    agent: "/agents/test/source-dev".into(),
                    task_id: "ancestor".into(),
                },
            },
        );
        tokio::pin!(request);
        let deadline = tokio::time::sleep(Duration::from_secs(2));
        tokio::pin!(deadline);
        let response = loop {
            app.tick();
            tokio::select! {
                result = &mut request => break result.unwrap(),
                () = &mut deadline => panic!("ancestor finish deadlocked on its cancelled child"),
                () = tokio::time::sleep(Duration::from_millis(1)) => {},
            }
        };
        assert!(matches!(
            response,
            HostFrame::Response {
                result: Err(ToolError {
                    kind: Kind::Cancelled,
                    ..
                }),
                ..
            }
        ));
        assert!(!target_finished.load(Ordering::Acquire));
        caller_exited.notify_one();
        tokio::time::timeout(Duration::from_secs(1), async {
            while !target_finished.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn supervisor_panics_before_and_after_runner_cannot_complete_unproven_tasks() {
        use std::os::unix::fs::PermissionsExt;
        for stage in ["before", "after"] {
            let (mut app, _sender, mut context) = injection_fixture();
            let directory = tempfile::tempdir().unwrap();
            std::fs::write(directory.path().join("description.md"), "test").unwrap();
            std::fs::write(directory.path().join("main.lua"), "function execute() end").unwrap();
            let runner = directory.path().join("fake-runner.py");
            std::fs::write(
                &runner,
                r#"#!/usr/bin/python3
import json,sys
json.loads(sys.stdin.readline())
def emit(frame):
 print(json.dumps({'protocol_version':1,'frame':frame}),flush=True)
emit({'type':'configured','configuration':{'timeout_ms':1000}})
json.loads(sys.stdin.readline())
emit({'type':'return','request_id':'result','value':'done'})
json.loads(sys.stdin.readline())
emit({'type':'stopped','result':{'Ok':None},'cleanup_proven':True})
"#,
            )
            .unwrap();
            std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o700)).unwrap();
            context.tool_entry.script_path = directory.path().join("main.lua");
            context.tool_entry.input_schema = json!({});
            context.runner_path = runner;
            context.project_root = directory.path().to_path_buf();
            context.request.arguments = json!({"__test_supervisor_panic":stage});
            context.configuration = None;
            let proof = context.cleanup_proven.clone();
            let handle = context.handle.clone();
            let tasks = context.tasks.clone();
            let supervised = supervise_tool(context);
            tokio::pin!(supervised);
            let deadline = tokio::time::sleep(Duration::from_secs(3));
            tokio::pin!(deadline);
            loop {
                app.tick();
                tokio::select! {
                    () = &mut supervised => break,
                    () = &mut deadline => panic!("panic cleanup did not return"),
                    () = tokio::time::sleep(Duration::from_millis(1)) => {},
                }
            }
            assert!(
                !proof.load(Ordering::Acquire),
                "{stage}: unwind cannot prove cleanup"
            );
            assert!(!handle.is_cleanup_complete());
            assert!(tasks.get("caller").is_ok());
            assert_eq!(
                handle.read().unwrap().error.unwrap().kind,
                Kind::CleanupFailed
            );
        }
    }

    fn injection_fixture() -> (App, Arc<RuntimeEventSender>, ToolExecutionContext) {
        use app_runtime_plugin::WorldEventExt;

        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default());
        super::install_host_requests(&mut app);
        let workspace = app.world_mut().spawn();
        let address = app
            .world_mut()
            .register_address(workspace, "/workspace-test-unit-dev")
            .unwrap();
        app.world_mut().insert_component(workspace, address);
        let agent = app.world_mut().spawn();
        app.world_mut().insert_component(
            agent,
            crate::test_support::agent(
                "test".into(),
                workspace,
                AgentState::Running,
                Some("turn".into()),
                test_agent_context(),
            ),
        );
        let address = app
            .world_mut()
            .register_address(agent, "/agents/test/source-dev")
            .unwrap();
        app.world_mut().insert_component(agent, address);
        let tasks = test_tasks();
        let (reply, _) = oneshot::channel();
        let (handle, input) = ToolTaskHandle::new(
            &ToolExecutionLimits::default(),
            "call".into(),
            "source".into(),
            reply,
            tasks.update_context(),
            None,
            crate::test_support::finish(),
        )
        .unwrap();
        tasks.register("caller".into(), handle.clone()).unwrap();
        app.world_mut().insert_component(agent, tasks.clone());
        app.world_mut().insert_component(agent, Tools::new());
        let sender = Arc::new(app.world().event_sender());
        let storage_root = tempfile::tempdir().unwrap();
        let storage = storage_core::open_storage(
            &storage_root.path().join("agent.sqlite"),
            &storage_root.path().join("agent.toml"),
            "",
        )
        .unwrap();
        std::fs::write(storage_root.path().join("description.md"), "test").unwrap();
        std::fs::write(storage_root.path().join("input.schema.json"), "{}").unwrap();
        std::fs::write(
            storage_root.path().join("main.lua"),
            "function execute() end",
        )
        .unwrap();
        app.world_mut().insert_resource(TestStorageDirectory {
            _directory: storage_root,
        });
        let context = ToolExecutionContext {
            version_warning: Default::default(),
            driver_bound: Default::default(),
            storage: Some(storage.clone()),
            agent_name: "test".into(),
            agent_address: "/agents/test/source-dev".into(),
            workspace: json!({"address":"/workspace-test-unit-dev","name":"test","project_root":"/project"}),
            diagnostic_received: false,
            path_entry: false,
            cleanup_proven: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            trusted_path: Arc::new(Mutex::new(PathBuf::from("/resource/main.lua"))),
            request: crate::types::ToolInvocation {
                id: "caller".into(),
                agent,
                turn: Some("turn".into()),
                alias: "source".into(),
                call_id: "call".into(),
                arguments: serde_json::json!({}),
            },
            tool_entry: ToolEntry {
                owner_agent: None,
                description: "source".into(),
                input_schema: json!({}),
                script_path: storage.settings_path().parent().unwrap().join("main.lua"),
                owner_task_id: None,
                binding: None,
            },
            world: Arc::downgrade(&sender),
            wrapper_path: None,
            project_root: PathBuf::from("/project"),
            runner_path: PathBuf::from("/runner"),
            limits: ToolExecutionLimits::default(),
            configuration: Some(ToolConfiguration { timeout_ms: 0 }),
            handle,
            tasks,
            input,
        };
        (app, sender, context)
    }

    async fn world_action<T>(app: &mut App, action: impl std::future::Future<Output = T>) -> T {
        tokio::pin!(action);
        loop {
            if let Some(result) = action.as_mut().now_or_never() {
                return result;
            }
            app.tick();
            tokio::task::yield_now().await;
        }
    }

    fn definition(
        context: &ToolExecutionContext,
        alias: &str,
        owner: Option<&str>,
    ) -> InjectedToolDefinition {
        InjectedToolDefinition {
            alias: alias.into(),
            description: Some("injected".into()),
            input_schema: Some(json!({})),
            description_path: None,
            schema_path: None,
            script_path: context.tool_entry.script_path.clone(),
            lifetime: owner.map(|id| TaskReference {
                agent: context.agent_address.clone(),
                task_id: id.into(),
            }),
            binding: Some(serde_json::json!({"method": "echo"})),
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn mixed_verbatim_registration_paths_still_reject_parent_traversal() {
        let (mut app, _sender, context) = injection_fixture();
        let script = context.tool_entry.script_path.canonicalize().unwrap();
        let root = script.parent().unwrap().display();
        let mut valid = definition(&context, "mixed", None);
        valid.script_path = format!("{root}/main.lua").into();
        let dir = script.parent().unwrap();
        std::fs::write(dir.join("description.md"), "mixed paths").unwrap();
        std::fs::write(dir.join("schema.json"), r#"{"type":"object"}"#).unwrap();
        valid.description = None;
        valid.description_path = Some(format!("{root}/description.md").into());
        valid.input_schema = None;
        valid.schema_path = Some(format!("{root}/schema.json").into());
        let mut invalid = valid.clone();
        invalid.script_path = format!("{root}/sub/../main.lua").into();
        let failure = world_action(&mut app, inject_test(&context, vec![invalid]))
            .await
            .unwrap_err();
        assert_eq!(failure.kind, Kind::InvalidDefinition);
        assert!(failure.message.contains("traversal"));
        world_action(&mut app, inject_test(&context, vec![valid]))
            .await
            .unwrap();
        world_action(&mut app, cleanup_owner(&context)).await.unwrap();
    }

    #[tokio::test]
    async fn static_injection_survives_caller_cleanup() {
        let (mut app, _sender, context) = injection_fixture();
        let omitted: InjectedToolDefinition = serde_json::from_value(serde_json::json!({
            "alias": "static", "description": "static", "input_schema": {}, "script_path": context.tool_entry.script_path,
            "binding": {"method": "echo"}
        }))
        .unwrap();
        assert_eq!(omitted.lifetime, None);
        world_action(&mut app, inject_test(&context, vec![omitted]))
            .await
            .unwrap();
        world_action(&mut app, cleanup_owner(&context))
            .await
            .unwrap();
        let entry = app
            .world()
            .get_component::<Tools>(context.request.agent)
            .unwrap()
            .get("static")
            .unwrap();
        assert_eq!(entry.owner_task_id, None);
        assert_eq!(entry.script_path, context.tool_entry.script_path);
        assert_eq!(entry.binding, Some(serde_json::json!({"method": "echo"})));
        assert!(context.handle.cancel_token().is_cancelled());
    }

    #[tokio::test]
    async fn explicit_other_owner_controls_record_cleanup_without_cancelling_calls() {
        let (mut app, _sender, mut context) = injection_fixture();
        let caller = context.handle.clone();
        let (reply, _) = oneshot::channel();
        let (owner, _) = ToolTaskHandle::new(
            &context.limits,
            "owner-call".into(),
            "owner-alias".into(),
            reply,
            context.tasks.update_context(),
            None,
            crate::test_support::finish(),
        )
        .unwrap();
        context
            .tasks
            .register("other".into(), owner.clone())
            .unwrap();
        world_action(
            &mut app,
            inject_test(&context, vec![definition(&context, "owned", Some("other"))]),
        )
        .await
        .unwrap();
        world_action(&mut app, cleanup_owner(&context))
            .await
            .unwrap();
        assert_eq!(
            app.world()
                .get_component::<Tools>(context.request.agent)
                .unwrap()
                .get("owned")
                .unwrap()
                .owner_task_id
                .as_deref(),
            Some("other")
        );
        // The accepted caller is an independent task even if its tool record is owned.
        let (reply, _) = oneshot::channel();
        let (accepted, _) = ToolTaskHandle::new(
            &context.limits,
            "accepted-call".into(),
            "owned".into(),
            reply,
            context.tasks.update_context(),
            None,
            crate::test_support::finish(),
        )
        .unwrap();
        context
            .tasks
            .register("accepted".into(), accepted.clone())
            .unwrap();
        context.request.id = "other".into();
        context.handle = owner.clone();
        world_action(&mut app, cleanup_owner(&context))
            .await
            .unwrap();
        assert!(app
            .world()
            .get_component::<Tools>(context.request.agent)
            .unwrap()
            .get("owned")
            .is_none());
        assert!(owner.cancel_token().is_cancelled());
        assert!(caller.cancel_token().is_cancelled());
        assert!(!accepted.cancel_token().is_cancelled());
        assert!(!accepted.has_returned());
    }

    #[tokio::test]
    async fn invalid_owner_or_alias_collision_rejects_the_whole_batch() {
        let (mut app, _sender, context) = injection_fixture();
        world_action(
            &mut app,
            inject_test(&context, vec![definition(&context, "existing", None)]),
        )
        .await
        .unwrap();
        let original = snapshot(app.world(), context.request.agent);
        for (bad, kind) in [
            (
                definition(&context, "missing", Some("missing-owner")),
                Kind::TaskMissing,
            ),
            (
                definition(&context, "existing", Some("caller")),
                Kind::InvalidDefinition,
            ),
        ] {
            let failure = world_action(
                &mut app,
                inject_test(&context, vec![definition(&context, "new", None), bad]),
            )
            .await
            .unwrap_err();
            assert_eq!(failure.kind, kind);
            assert_eq!(snapshot(app.world(), context.request.agent), original);
        }
        let (reply, _) = oneshot::channel();
        let (cancelled_owner, _) = ToolTaskHandle::new(
            &context.limits,
            "cancelled".into(),
            "owner".into(),
            reply,
            context.tasks.update_context(),
            None,
            crate::test_support::finish(),
        )
        .unwrap();
        context
            .tasks
            .register("cancelled".into(), cancelled_owner.clone())
            .unwrap();
        cancelled_owner.cancel();
        let failure = world_action(
            &mut app,
            inject_test(
                &context,
                vec![
                    definition(&context, "new", None),
                    definition(&context, "cancelled-owned", Some("cancelled")),
                ],
            ),
        )
        .await
        .unwrap_err();
        assert_eq!(failure.kind, Kind::InvalidRequest);
        assert_eq!(snapshot(app.world(), context.request.agent), original);
        context.handle.cancel();
        let failure = world_action(
            &mut app,
            inject_test(&context, vec![definition(&context, "new", None)]),
        )
        .await
        .unwrap_err();
        assert_eq!(failure.kind, Kind::Cancelled);
        assert_eq!(snapshot(app.world(), context.request.agent), original);
    }

    #[test]
    fn dropping_accepted_launch_before_handoff_retires_registration() {
        let (_app, _sender, context) = injection_fixture();
        let tasks = context.tasks.clone();
        let handle = context.handle.clone();
        drop(launch_tool(ToolLaunchGuard::new(context)));
        assert!(handle.has_returned());
        assert!(handle.is_cleanup_complete());
        assert!(tasks.list().is_empty());
    }

    #[test]
    fn launch_panic_compensates_once_without_a_world_update() {
        let (_app, _sender, context) = injection_fixture();
        let tasks = context.tasks.clone();
        let handle = context.handle.clone();
        // Poll outside Tokio so spawning the supervisor panics.
        launch_tool(ToolLaunchGuard::new(context))
            .now_or_never()
            .unwrap();
        assert!(handle.has_returned());
        assert!(handle.is_cleanup_complete());
        assert!(tasks.list().is_empty());
        assert!(!handle.cancel_token().is_cancelled());
    }

    #[tokio::test]
    async fn attach_failure_compensates_once_without_a_world_update() {
        let (_app, _sender, context) = injection_fixture();
        let tasks = context.tasks.clone();
        let handle = context.handle.clone();
        handle.attach_task(tokio::spawn(async {})).unwrap();
        handle.wait_execution_ended().await.unwrap();
        launch_tool(ToolLaunchGuard::new(context)).await;
        assert!(handle.has_returned());
        assert!(handle.is_cleanup_complete());
        assert!(tasks.list().is_empty());
        assert!(!handle.cancel_token().is_cancelled());
    }

    #[test]
    fn draining_rejects_tool_launch_and_releases_its_reply() {
        let mut app = App::new();
        app.add_plugin(RuntimePlugin::default())
            .add_plugin(AsyncRuntimePlugin)
            .add_plugin(ToolPlugin::new());
        let root = tempfile::tempdir().unwrap();
        let workspace = app.world_mut().spawn();
        let agent = app.world_mut().spawn();
        let address = app
            .world_mut()
            .register_address(agent, "/agents/test/source-dev")
            .unwrap();
        app.world_mut().insert_component(agent, address);
        let address = app
            .world_mut()
            .register_address(workspace, "/workspace-test-unit-dev")
            .unwrap();
        app.world_mut().insert_component(workspace, address);
        let storage = storage_core::open_storage(
            &root.path().join("agent.sqlite"),
            &root.path().join("agent.toml"),
            "",
        )
        .unwrap();
        app.world_mut().insert_component(agent, storage);
        app.world_mut().insert_component(
            agent,
            crate::test_support::agent(
                "test".into(),
                workspace,
                AgentState::Running,
                Some("turn".into()),
                test_agent_context(),
            ),
        );
        app.world_mut().insert_component(
            workspace,
            crate::test_support::workspace(
                "test".into(),
                root.path().join("workspace.yaml"),
                root.path().to_owned(),
                WorkspaceState::Running,
            ),
        );
        let mut tools = Tools::new();
        tools
            .insert(
                "test".into(),
                ToolEntry {
                    owner_agent: None,
                    description: "test".into(),
                    input_schema: json!({}),
                    script_path: root.path().join("main.lua"),
                    owner_task_id: None,
                    binding: None,
                },
            )
            .unwrap();
        app.world_mut().insert_component(agent, tools);
        let tasks = test_tasks();
        app.world_mut().insert_component(agent, tasks.clone());
        let sender = Arc::downgrade(&app.world().get_resource::<crate::ToolRuntime>().unwrap().0);
        let (reply, mut receiver) = oneshot::channel();
        app.world_mut()
            .get_resource_mut::<async_runtime_plugin::AsyncRuntimeHandle>()
            .unwrap()
            .begin_drain();
        handle_tool_execute(
            app.world_mut(),
            ToolExecuteRequest::Registered {
                id: "queued".into(),
                agent,
                turn: Some("turn".into()),
                alias: "test".into(),
                call_id: "call".into(),
                arguments: serde_json::json!({}),
                reply: Arc::new(Mutex::new(Some(reply))),
            },
        );
        assert!(tasks.list().is_empty());
        drop(app);
        assert!(sender.upgrade().is_none());
        assert_eq!(
            receiver.try_recv().unwrap().unwrap_err().kind,
            Kind::SubmitFailed
        );
        assert!(tasks.list().is_empty());
    }

    #[test]
    fn optional_context_markers_are_lua_nil_and_present_markers_survive_the_wire() {
        let lua = Lua::new();
        let mut context = ToolContext {
            agent_address: "/agents/test/source-dev".into(),
            workspace: serde_json::json!({"address":"/workspace-test-unit-dev","name":"test","project_root":"/project"}),
            owner_agent: None,
            agent_name: "test".into(),
            turn: Some("turn".into()),
            source_origin: "/resource/main.lua".into(),
            task_id: "task".into(),
            call_id: "call".into(),
            alias: "alias".into(),
            owner_task_id: None,
            resource_dir: PathBuf::from("/resource"),
            project_root: PathBuf::from("/project"),
            temp_dir: PathBuf::from("/temp"),
        };
        let wire = serde_json::to_vec(&context).unwrap();
        let received: ToolContext = serde_json::from_slice(&wire).unwrap();
        let public_context = received.public_value().unwrap();
        assert!(public_context.get("data_dir").is_none());
        assert!(public_context.get("temp_dir").is_none());
        let LuaValue::Table(table) = data::to_lua(&lua, public_context.clone()).unwrap() else {
            panic!("context table");
        };
        assert!(matches!(
            table.get::<LuaValue>("owner_task_id").unwrap(),
            LuaValue::Nil
        ));
        assert!(matches!(
            table.get::<LuaValue>("binding").unwrap(),
            LuaValue::Nil
        ));
        assert!(matches!(
            table.get::<LuaValue>("owner_agent").unwrap(),
            LuaValue::Nil
        ));
        context.owner_agent = Some("/agents/test/lifetime-dev".into());
        context.owner_task_id = Some("owner".into());
        let wire = serde_json::to_vec(&context).unwrap();
        let received: ToolContext = serde_json::from_slice(&wire).unwrap();
        let public_context = received.public_value().unwrap();
        let LuaValue::Table(table) = data::to_lua(&lua, public_context.clone()).unwrap() else {
            panic!("context table");
        };
        assert!(!table.contains_key("arguments").unwrap());
        assert!(!table.contains_key("binding").unwrap());
        assert_eq!(table.get::<String>("project_root").unwrap(), "/project");
        assert_eq!(
            table.get::<String>("owner_agent").unwrap(),
            "/agents/test/lifetime-dev"
        );
        host::Margatroid::install(
            &lua,
            host::HostDefinition {
                kind: host::HostKind::Tool,
                context: public_context,
            },
        )
        .unwrap();
        lua.load(
            r#"
            assert(margatroid.context.kind == "tool")
            assert(margatroid.context.agent_info.name == "test")
            assert(margatroid.context.project_root == "/project")
            assert(margatroid.context.arguments == nil and margatroid.context.binding == nil)
            assert(not pcall(function() margatroid.context = {} end))
            local context = margatroid.context
            context.agent_info.name = "changed"
            assert(margatroid.context.agent_info.name == "test")
            assert(margatroid.arguments == nil)
            assert(margatroid.version == nil)
            assert(margatroid.null == nil)
            "#,
        )
        .exec()
        .unwrap();
        assert_eq!(table.get::<String>("owner_task_id").unwrap(), "owner");
    }

    #[test]
    fn program_reads_the_explicit_script_without_a_byte_limit() {
        let root = tempfile::tempdir().unwrap();
        let manifest = root.path().join("main.lua");
        // Neither a manifest nor a registration schema is needed at execution time.
        let program = format!("-- {}\nreturn 1", "x".repeat(1024 * 1024));
        std::fs::write(root.path().join("main.lua"), &program).unwrap();
        assert_eq!(resource_dir(&manifest).unwrap(), root.path());
        assert_eq!(read_program(&manifest).unwrap(), program);
        std::fs::write(root.path().join("main.lua"), [0xff]).unwrap();
        assert_eq!(read_program(&manifest).unwrap_err().kind, Kind::ReadFailed);
        assert_eq!(
            read_program(&root.path().join("missing/main.lua"))
                .unwrap_err()
                .kind,
            Kind::ReadFailed
        );
    }
}
