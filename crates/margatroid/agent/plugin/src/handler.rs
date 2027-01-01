use crate::types::{AgentCloseEvent, CloseControl, CloseStatus};
use address::{Address, WorldAddressExt};
use agent_core::{
    Agent, AgentCloseFuture, AgentError, AgentErrorKind, AgentHandle, AgentReply, AgentState,
    AgentUpdateContext, AgentUpdateKind, StartAgent, StopAgent, WorldAgentExt,
};
use futures_util::{future::join_all, FutureExt};
use inference_core::ActiveInference;
use sekaio::{Entity, World};
use sekaio_async_runtime_core::{AsyncRuntimeHandle, Reply};
use sekaio_runtime_core::{RuntimeEventSender, WorldEventExt};
use std::{panic::AssertUnwindSafe, sync::Arc};
use storage_core::AgentStorage;
use tool_core::{TaskChildBinding, ToolError, ToolErrorKind, ToolTaskHandle, ToolTasks};
use tool_resource_core::Tools;
use workspace_core::{Workspace, WorkspaceState};

fn error(kind: AgentErrorKind, message: impl std::fmt::Display) -> AgentError {
    AgentError::new(kind, message.to_string())
}
fn cleanup(message: impl std::fmt::Display) -> AgentError {
    error(AgentErrorKind::CleanupFailed, message)
}
fn task_close(handle: AgentHandle) -> tool_core::TaskChildClose {
    Arc::new(move || {
        let wait = handle.close();
        Box::pin(async move {
            wait.await
                .map_err(|e| ToolError::new(ToolErrorKind::CleanupFailed, e.to_string()))
        })
    })
}

pub(crate) fn handle_start_agent(world: &mut World, request: StartAgent<AgentStorage>) {
    let Some(reply) = request
        .reply
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    let sync = world
        .get_resource::<AgentUpdateContext>()
        .expect("AgentUpdateContext missing")
        .clone();
    let prepared = (|| {
        let workspace = world
            .get_component::<Workspace>(request.workspace)
            .ok_or_else(|| error(AgentErrorKind::InvalidRequest, "Workspace missing"))?;
        if workspace.state != WorkspaceState::Running {
            return Err(error(
                AgentErrorKind::StateRejected,
                "Workspace is not running",
            ));
        }
        let same_workspace = if world.contains_component::<Workspace>(request.parent) {
            request.parent == request.workspace
        } else {
            world
                .get_component::<Agent>(request.parent)
                .is_some_and(|a| {
                    a.workspace() == request.workspace && a.state() != AgentState::Closing
                })
        };
        if !same_workspace {
            return Err(error(
                AgentErrorKind::InvalidRequest,
                "parent does not belong to Workspace",
            ));
        }
        let parent_address = world
            .get_component::<Address>(request.parent)
            .ok_or_else(|| error(AgentErrorKind::InvalidRequest, "parent Address missing"))?;
        let address = Address::validate(&request.address)
            .map_err(|e| error(AgentErrorKind::InvalidRequest, e))?;
        let (parent, leaf) = request.address.rsplit_once('/').ok_or_else(|| {
            error(
                AgentErrorKind::InvalidRequest,
                "Agent address requires a parent",
            )
        })?;
        if leaf.is_empty() || parent != parent_address.as_str() {
            return Err(error(
                AgentErrorKind::InvalidRequest,
                "Agent address does not match actual parent",
            ));
        }
        if world
            .address_exists(address)
            .map_err(|e| error(AgentErrorKind::InvalidRequest, e))?
        {
            return Err(error(
                AgentErrorKind::StateRejected,
                "Agent address already exists",
            ));
        }
        if !request.project_root.is_absolute() || !request.ui_path.is_absolute() {
            return Err(error(
                AgentErrorKind::InvalidRequest,
                "Agent paths must be absolute",
            ));
        }
        if !request.persistence.is_open() {
            return Err(error(
                AgentErrorKind::InvalidRequest,
                "Agent storage is not open",
            ));
        }
        let tasks = world
            .get_component::<ToolTasks>(request.parent)
            .ok_or_else(|| error(AgentErrorKind::InvalidRequest, "parent ToolTasks missing"))?;
        if !tasks.is_accepting() {
            return Err(error(
                AgentErrorKind::StateRejected,
                "parent task admission is closed",
            ));
        }
        let task = tasks
            .get(&request.task_id)
            .map_err(|e| error(AgentErrorKind::StateRejected, e))?;
        if task.cancel_token().is_cancelled() || task.is_cleanup_complete() {
            return Err(error(
                AgentErrorKind::StateRejected,
                "creator task is closing",
            ));
        }
        let session = storage_core::read_session_state(&request.persistence)
            .map_err(|e| error(AgentErrorKind::StartFailed, e))?;
        Ok((address, task, session))
    })();
    let (address, parent_task, session) = match prepared {
        Ok(v) => v,
        Err(e) => {
            let _ = reply.send(Err(e));
            return;
        }
    };
    let entity = world.spawn();
    let address = match world.register_address(entity, address) {
        Ok(address) => address,
        Err(e) => {
            world.despawn(entity);
            let _ = reply.send(Err(error(AgentErrorKind::StateRejected, e)));
            return;
        }
    };
    let agent = Agent::new(
        request.workspace,
        request.parent,
        request.task_id,
        request.project_root,
    )
    .with_creator_execution_id(parent_task.execution_id().to_owned())
    .with_session_state(session.identity, session.extension, {
        let storage = request.persistence.clone();
        Arc::new(move |value| {
            storage_core::write_session_extension(&storage, value)
                .map_err(|e| error(AgentErrorKind::StateRejected, e))
        })
    });
    let ready = agent.ready_receiver();
    world.insert_component(entity, address);
    world.insert_component(entity, agent);
    world.insert_component(entity, Tools::new());
    world.insert_component(entity, ToolTasks::new());
    world.insert_component(entity, ActiveInference::default());
    world.insert_component(entity, request.persistence);
    let sender = world.event_sender();
    let control = CloseControl::new();
    let handle = AgentHandle::new(entity, ready, {
        let control = control.clone();
        move || request_close(sender.clone(), entity, control.clone())
    });
    let binding = match parent_task.bind_child(entity, task_close(handle.clone())) {
        Ok(binding) => binding,
        Err(e) => {
            retain_and_rollback(
                world
                    .get_resource::<AsyncRuntimeHandle>()
                    .expect("async runtime missing"),
                parent_task,
                handle,
                Some(reply),
                error(AgentErrorKind::StartFailed, e),
            );
            return;
        }
    };
    world.insert_component(entity, binding);
    let publication = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let mut waits = sync.notify(world, entity, AgentUpdateKind::Installed);
        waits.extend(sync.notify(
            world,
            entity,
            AgentUpdateKind::SourcesInstalled {
                ui_path: Some(request.ui_path),
            },
        ));
        waits
    }));
    match publication {
        Ok(waits) if waits.is_empty() => {}
        Ok(waits) => {
            control
                .observations
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend(waits);
            retain_and_rollback(
                world
                    .get_resource::<AsyncRuntimeHandle>()
                    .expect("async runtime missing"),
                parent_task,
                handle,
                Some(reply),
                cleanup("initial source installation returned pending cleanup"),
            );
            return;
        }
        Err(_) => {
            retain_and_rollback(
                world
                    .get_resource::<AsyncRuntimeHandle>()
                    .expect("async runtime missing"),
                parent_task,
                handle,
                Some(reply),
                cleanup("Agent source installation panicked"),
            );
            return;
        }
    }
    if let Err(Ok(handle)) = reply.send(Ok(handle)) {
        retain_and_rollback(
            world
                .get_resource::<AsyncRuntimeHandle>()
                .expect("async runtime missing"),
            parent_task,
            handle,
            None,
            error(
                AgentErrorKind::ReplyClosed,
                "Agent creation receiver closed",
            ),
        );
    }
}

fn retain_and_rollback(
    runtime: &AsyncRuntimeHandle,
    parent: ToolTaskHandle,
    handle: AgentHandle,
    reply: Option<AgentReply>,
    failure: AgentError,
) {
    if let Err(e) = parent.retain_child_for_cleanup(handle.entity(), task_close(handle.clone())) {
        tracing::error!(%e,"could not retain failed Agent creation cleanup");
    }
    let reply = reply.map(Reply::new);
    let pending = reply.clone();
    let original = failure.clone();
    if let Err(error) = runtime.spawn_named("Rollback agent", async move {
        let result = handle.close().await;
        let failure = match result {
            Ok(()) => failure,
            Err(e) => cleanup(format!("{failure}; creation rollback: {e}")),
        };
        if let Some(reply) = reply {
            let _ = reply.send(Err(failure));
        }
    }) {
        let failure = cleanup(format!("{original}; creation rollback rejected: {error}"));
        if let Some(reply) = pending {
            let _ = reply.send(Err(failure));
        } else {
            tracing::error!(%failure);
        }
    }
}

pub(crate) fn handle_stop_agent(world: &mut World, request: StopAgent) {
    let Some(reply) = request
        .reply
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    let task = (|| {
        let agent = world
            .get_component::<Agent>(request.entity)
            .ok_or_else(|| error(AgentErrorKind::AgentMissing, "target is not an Agent"))?;
        let address = world
            .get_component::<Address>(request.entity)
            .ok_or_else(|| error(AgentErrorKind::AgentMissing, "Agent address missing"))?;
        let parent = world
            .get_component::<Address>(agent.parent())
            .ok_or_else(|| error(AgentErrorKind::StopFailed, "actual parent missing"))?;
        if address.as_str().rsplit_once('/').map(|v| v.0) != Some(parent.as_str()) {
            return Err(error(
                AgentErrorKind::StopFailed,
                "Agent parent address mismatch",
            ));
        }
        world
            .get_component::<ToolTasks>(agent.parent())
            .ok_or_else(|| error(AgentErrorKind::StopFailed, "parent tasks missing"))?
            .get(agent.task_id())
            .map_err(|e| error(AgentErrorKind::StopFailed, e))
    })();
    match task {
        Err(e) => {
            let _ = reply.send(Err(e));
        }
        Ok(task) => {
            let runtime = world
                .get_resource::<AsyncRuntimeHandle>()
                .expect("async runtime missing");
            let pending = Reply::new(reply);
            let reply = pending.clone();
            if let Err(error) = runtime.spawn_named("Stop agent", async move {
                let result = task.finish().await.map_err(cleanup);
                let _ = reply.send(result);
            }) {
                let _ = pending.send(Err(cleanup(error)));
            }
        }
    }
}

fn request_close(
    sender: RuntimeEventSender,
    entity: Entity,
    control: Arc<CloseControl>,
) -> AgentCloseFuture {
    let mut rx = control.result.subscribe();
    {
        let mut status = control.status.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*status, CloseStatus::Closed) {
            return Box::pin(async { Ok(()) });
        }
        if !matches!(*status, CloseStatus::Running) {
            *status = CloseStatus::Running;
            control.result.send_replace(CloseStatus::Running);
            sender.send_event(AgentCloseEvent::Begin {
                entity,
                control: control.clone(),
            });
        }
    }
    Box::pin(async move {
        loop {
            let status = rx.borrow_and_update().clone();
            match status {
                CloseStatus::Closed => return Ok(()),
                CloseStatus::Failed(e) => return Err(e),
                _ => {}
            }
            rx.changed()
                .await
                .map_err(|_| cleanup("Agent close supervisor disconnected"))?;
        }
    })
}

fn finish_close(control: &CloseControl, result: Result<(), AgentError>) {
    let state = match result {
        Ok(()) => CloseStatus::Closed,
        Err(e) => CloseStatus::Failed(e),
    };
    let mut phase = control.status.lock().unwrap_or_else(|e| e.into_inner());
    *phase = state.clone();
    control.result.send_replace(state);
}

pub(crate) fn handle_agent_close(world: &mut World, event: AgentCloseEvent) {
    match event {
        AgentCloseEvent::Begin { entity, control } => {
            let context = match prepare_close(world, entity) {
                Ok(context) => context,
                Err(error) => return finish_close(&control, Err(error)),
            };
            let sender = world.event_sender();
            let runtime = world
                .get_resource::<AsyncRuntimeHandle>()
                .expect("async runtime missing");
            let ctl = control.clone();
            if let Err(error) = runtime.spawn_named("Close agent", async move {
                let result = AssertUnwindSafe(close_agent(sender, entity, ctl.clone(), context))
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| Err(cleanup("Agent close supervisor panicked")));
                finish_close(&ctl, result);
            }) {
                finish_close(&control, Err(cleanup(error)));
            }
        }
        AgentCloseEvent::CloseSources { entity, reply } => {
            let waits = world
                .get_resource::<AgentUpdateContext>()
                .cloned()
                .ok_or_else(|| cleanup("Agent update context missing"))
                .map(|sync| sync.notify(world, entity, AgentUpdateKind::SourcesClosing));
            let _ = reply.send(waits);
        }
        AgentCloseEvent::Remove { entity, reply } => {
            if !world.contains_component::<Agent>(entity) {
                let _ = reply.send(Err(cleanup("Agent disappeared before removal")));
                return;
            }
            let binding = world.remove_component::<TaskChildBinding>(entity);
            agent_core::remove_agent(world, entity);
            if let Some(binding) = binding {
                binding.confirm_closed();
            }
            let _ = reply.send(Ok(()));
        }
    }
}

struct CloseContext {
    drain: agent_core::AgentQueue,
    tasks: ToolTasks,
    inference: Option<inference_core::InferenceHandle>,
    storage: AgentStorage,
}

fn prepare_close(world: &mut World, entity: Entity) -> Result<CloseContext, AgentError> {
    if !world.contains_component::<Agent>(entity) {
        return Err(cleanup("close target is no longer an Agent"));
    }
    world.agent_begin_close(entity)?;
    let drain = world
        .get_component::<Agent>(entity)
        .unwrap()
        .operations()
        .clone();
    let tasks = world
        .get_component::<ToolTasks>(entity)
        .ok_or_else(|| cleanup("Agent tasks missing"))?
        .clone();
    tasks.close_admission();
    for (_, task) in tasks.list() {
        task.cancel();
    }
    let inference = world
        .get_component::<ActiveInference>(entity)
        .and_then(|v| v.current.clone());
    if let Some(handle) = &inference {
        handle.retire_source();
        handle.cancel();
    }
    let storage = world
        .get_component::<AgentStorage>(entity)
        .ok_or_else(|| cleanup("Agent storage missing"))?
        .clone();
    Ok(CloseContext {
        drain,
        tasks,
        inference,
        storage,
    })
}

async fn close_agent(
    sender: RuntimeEventSender,
    entity: Entity,
    control: Arc<CloseControl>,
    context: CloseContext,
) -> Result<(), AgentError> {
    let CloseContext {
        drain,
        tasks,
        inference,
        storage,
    } = context;
    let mut errors = Vec::new();
    if let Err(e) = drain.drain().await {
        errors.push(e.to_string());
    }
    if let Some(handle) = inference {
        if let Err(e) = handle.wait_finished().await {
            errors.push(e.to_string());
        }
    }
    let results = join_all(
        tasks
            .list()
            .into_iter()
            .map(|(_, task)| async move { task.finish().await }),
    )
    .await;
    for result in results {
        if let Err(e) = result {
            errors.push(e.to_string());
        }
    }
    if !errors.is_empty() {
        return Err(cleanup(errors.join("; ")));
    }
    let (reply, rx) = Reply::channel();
    sender.send_event(AgentCloseEvent::CloseSources { entity, reply });
    let waits = rx
        .await
        .map_err(|_| cleanup("World close response lost"))??;
    control
        .observations
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend(waits);
    let waits = std::mem::take(
        &mut *control
            .observations
            .lock()
            .unwrap_or_else(|e| e.into_inner()),
    );
    for result in join_all(waits).await {
        if let Err(e) = result {
            errors.push(e.to_string());
        }
    }
    if !errors.is_empty() {
        return Err(cleanup(errors.join("; ")));
    }
    tokio::task::spawn_blocking(move || storage_core::close_storage(&storage))
        .await
        .map_err(cleanup)?
        .map_err(cleanup)?;
    let (reply, rx) = Reply::channel();
    sender.send_event(AgentCloseEvent::Remove { entity, reply });
    rx.await.map_err(|_| cleanup("World close response lost"))?
}
