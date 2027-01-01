use crate::gateway::{Outcome, Work};
use address::{ParsedAddress, ResourceRoots, resolve_file};
use agent_core::{Agent, WorldAgentExt};
use sekaio::{Entity, World};
use sekaio_runtime_core::WorldEventExt;
use futures_util::FutureExt;
use inference_core::{ActiveInference, AgentInferenceConfig, ModelRoutes};
use execution_core::{HostAction, HostOutput, MessageFailure as Failure};
use wrapper_resource_core::{ImportWrapper, Wrappers, SelectedWrapper, WorldWrapperResourceExt};
use std::sync::{Arc, Mutex};
use storage_core::AgentStorage;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tool_resource_core::{ImportTool, Tools};

fn failed(e: impl ToString) -> Failure {
    Failure::new("StateRejected", e.to_string())
}
fn ok() -> HostOutput {
    HostOutput::Value(true.into())
}
fn ready(value: HostOutput) -> Work {
    std::future::ready(Ok(value)).boxed()
}

/// Returns a turn completion request to the World after matching inference cleanup.
#[derive(sekaio::Event)]
pub(crate) struct FinishTurnRequest {
    target: Entity,
    turn: String,
    cancel: CancellationToken,
    reply: sekaio_async_runtime_core::Reply<Outcome>,
}
/// Checks cancellation, finishes the requested turn if allowed, and replies to the supervisor.
pub(crate) fn finish_turns(world: &mut World) {
    let requests = world
        .event_reader::<FinishTurnRequest>()
        .into_iter()
        .map(|f| (f.target, f.turn.clone(), f.cancel.clone(), f.reply.clone()))
        .collect::<Vec<_>>();
    for (target, turn, cancel, reply) in requests {
        let result = if cancel.is_cancelled() {
            Err(Failure::new("Cancelled", "turn finish cancelled"))
        } else {
            world
                .agent_finish_turn(target, &turn)
                .map(|_| ok())
                .map_err(failed)
        };
        let _ = reply.send(result);
    }
}

pub(crate) fn prepare(
    world: &mut World,
    target: Entity,
    storage: AgentStorage,
    source: &execution_core::ExecutionSource,
    cancel: CancellationToken,
    action: HostAction,
) -> Result<Work, Failure> {
    let agent = world
        .get_component::<Agent>(target)
        .ok_or_else(|| failed("Agent missing"))?;
    let creator = || {
        let (parent, task) = agent.task_owner();
        let handle = world
            .get_component::<tool_core::ToolTasks>(parent)
            .ok_or_else(|| failed("creator tasks missing"))?
            .get(task)
            .map_err(failed)?;
        if agent.creator_execution_id() != Some(handle.execution_id())
            || handle.cancel_token().is_cancelled()
            || handle.is_cleanup_complete()
        {
            return Err(failed("creator task is stale"));
        }
        Ok(handle)
    };
    if matches!(
        action,
        HostAction::SetSyncPayload(_) | HostAction::Notify(_)
    ) {
        let handle = creator()?;
        if !matches!(source, execution_core::ExecutionSource::Entity{entity,instance:Some(id),..} if *entity==agent.parent() && id==handle.execution_id())
        {
            return Err(Failure::new(
                "SourceInvalid",
                "only the creating Driver may publish a sync payload or send notifications",
            ));
        }
    }
    match action {
        HostAction::Ready => world.agent_ready(target).map_err(failed)?,
        HostAction::StartTurn => {
            return Ok(ready(HostOutput::Value(
                world.agent_start_turn(target).map_err(failed)?.into(),
            )));
        }
        HostAction::SetSyncPayload(payload) => world
            .agent_set_sync_payload(target, payload)
            .map_err(failed)?,
        HostAction::Notify(value) => world.agent_notify(target, value).map_err(failed)?,
        action @ (HostAction::Send(_) | HostAction::DriverSend(_)) => {
            if !matches!(agent.state(), agent_core::AgentState::Running) {
                return Err(failed("Driver is not running"));
            }
            let handle = creator()?;
            return Ok(async move {
                tokio::task::spawn_blocking(move || {
                    let batch = match action {
                        HostAction::DriverSend(value) => vec![value],
                        HostAction::Send(messages) => {
                            if !messages.is_materialized()
                                || messages.empty()
                                || !messages.items().iter().all(|m| {
                                    matches!(
                                        m.as_ref(),
                                        margatroid_message::AgentMessage::User { .. }
                                    )
                                })
                            {
                                return Err(failed("expected user messages"));
                            }
                            messages
                                .items()
                                .iter()
                                .map(serde_json::to_value)
                                .collect::<Result<Vec<_>, _>>()
                                .map_err(failed)?
                        }
                        _ => unreachable!(),
                    };
                    if cancel.is_cancelled() {
                        return Err(Failure::new("Cancelled", "input cancelled"));
                    }
                    handle
                        .send_batch(batch)
                        .map_err(|e| Failure::new(format!("{:?}", e.kind), e.message))?;
                    Ok(ok())
                })
                .await
                .map_err(|e| Failure::new("CommitUnknown", e.to_string()))?
            }
            .boxed());
        }
        HostAction::FinishTurn(expected) => {
            if let Some(handle) = world
                .get_component::<ActiveInference>(target)
                .and_then(|a| a.current.clone())
                .filter(|h| h.turn.as_ref() == Some(&expected))
            {
                let events = world.event_sender();
                return Ok(async move {
                    handle
                        .wait_finished()
                        .await
                        .map_err(|e| Failure::new("CleanupFailed", e.to_string()))?;
                    let (reply, rx) = sekaio_async_runtime_core::Reply::channel();
                    events.send_event(FinishTurnRequest {
                        target,
                        turn: expected,
                        cancel,
                        reply,
                    });
                    rx.await
                        .map_err(|_| Failure::new("CleanupFailed", "turn reply lost"))?
                }
                .boxed());
            }
            world.agent_finish_turn(target, &expected).map_err(failed)?;
        }
        HostAction::SetModel(value) => {
            let parameters: inference_core::InferenceParameters =
                serde_json::from_value(value).map_err(failed)?;
            parameters.validate().map_err(failed)?;
            let routes = world
                .get_resource::<ModelRoutes>()
                .cloned()
                .ok_or_else(|| failed("ModelRoutes missing"))?;
            routes
                .get(&parameters.model)
                .ok_or_else(|| failed("model route missing"))?;
            if let Some(config) = world.get_component_mut::<AgentInferenceConfig>(target) {
                config.set(parameters, &routes)
            } else {
                let observer = world
                    .get_resource::<inference_core::ModelObserverFactory>()
                    .ok_or_else(|| failed("model binding missing"))?
                    .for_owner(target);
                let config = AgentInferenceConfig::new(parameters, observer);
                config.publish_current(&routes);
                world.insert_component(target, config);
            }
        }
        HostAction::SetWrapper(alias) => {
            if let Some(name) = alias.as_deref() {
                world
                    .wrapper_path(target, name)
                    .map_err(|e| Failure::new("AliasMissing", e.to_string()))?;
            }
            if !world.contains_component::<Wrappers>(target)
                || !world.contains_component::<SelectedWrapper>(target)
            {
                let (entries, selected) = world
                    .get_resource::<wrapper_resource_core::WrapperObserverFactory>()
                    .ok_or_else(|| failed("wrapper observer missing"))?
                    .for_owner(target);
                if !world.contains_component::<Wrappers>(target) {
                    world.insert_component(target, Wrappers::new(entries));
                }
                if !world.contains_component::<SelectedWrapper>(target) {
                    world.insert_component(target, SelectedWrapper::new(None, selected));
                }
            }
            world.wrapper_select(target, alias).map_err(failed)?;
        }
        HostAction::ImportTool { address, alias } => {
            return import(world, target, address, alias, false, cancel);
        }
        HostAction::ImportWrapper { address, alias } => {
            return import(world, target, address, alias, true, cancel);
        }
        action => {
            let notify = world
                .get_resource::<agent_core::AgentUpdateContext>()
                .map(|context| agent.memory_notifier(target, context));
            return Ok(async move {
                let (output, changed) = tokio::task::spawn_blocking(move || {
                    if cancel.is_cancelled() {
                        return Err(Failure::new("Cancelled", "operation cancelled"));
                    }
                    let mut changed = false;
                    let output = crate::data::execute(&storage, action, &mut changed, &cancel)?;
                    Ok((output, changed))
                })
                .await
                .map_err(|e| Failure::new("CommitUnknown", e.to_string()))??;
                if changed && let Some(publish) = notify {
                    publish();
                }
                Ok(output)
            }
            .boxed());
        }
    }
    Ok(ready(ok()))
}

fn import(
    world: &World,
    owner: Entity,
    address: String,
    alias: String,
    wrapper: bool,
    cancel: CancellationToken,
) -> Result<Work, Failure> {
    execution_core::validate_identifier(&alias).map_err(failed)?;
    let kind = if wrapper { "wrapper" } else { "tool" };
    if ParsedAddress::parse(&address).map_err(failed)?.kind != kind {
        return Err(Failure::new("ImportDenied", "wrong resource type"));
    }
    let root = world
        .get_resource::<ResourceRoots>()
        .ok_or_else(|| failed("resource roots missing"))?
        .root(kind)
        .map_err(failed)?
        .to_owned();
    if world
        .get_component::<Tools>(owner)
        .is_some_and(|t| t.get(&alias).is_some())
        || world
            .get_component::<Wrappers>(owner)
            .is_some_and(|s| s.get(&alias).is_some())
    {
        return Err(Failure::new("AliasConflict", "alias in use"));
    }
    let limits = world
        .get_resource::<wrapper_resource_core::WrapperImportConfig>()
        .map(|c| c.limits)
        .unwrap_or_default();
    let events = world.event_sender();
    Ok(async move {
        enum Material {
            Tool(tool_resource_core::ValidatedTool),
            Wrapper(wrapper_resource_core::ValidatedWrapper),
        }
        let checked = cancel.clone();
        let name = alias.clone();
        let material = tokio::task::spawn_blocking(move || {
            let path = resolve_file(&root, &address)
                .map_err(|e| Failure::new("ImportDenied", e.to_string()))?;
            if checked.is_cancelled() {
                return Err(Failure::new("Cancelled", "import cancelled"));
            }
            let denied = |e: String| Failure::new("ImportDenied", format!("alias {name}: {e}"));
            if wrapper {
                wrapper_resource_core::ValidatedWrapper::read(&path, &limits)
                    .map(Material::Wrapper)
                    .map_err(|e| denied(e.to_string()))
            } else {
                tool_resource_core::ValidatedTool::read(&path)
                    .map(Material::Tool)
                    .map_err(|e| denied(e.to_string()))
            }
        })
        .await
        .map_err(failed)??;
        if cancel.is_cancelled() {
            return Err(Failure::new("Cancelled", "import cancelled"));
        }
        let lost =
            |_: oneshot::error::RecvError| Failure::new("CleanupFailed", "import reply lost");
        match material {
            Material::Tool(material) => {
                let (tx, rx) = oneshot::channel();
                events.send_event(ImportTool {
                    owner,
                    alias,
                    material,
                    cancel,
                    reply: Arc::new(Mutex::new(Some(tx))),
                });
                rx.await
                    .map_err(lost)?
                    .map_err(|e| Failure::new("ImportDenied", e.to_string()))?;
            }
            Material::Wrapper(material) => {
                let (tx, rx) = oneshot::channel();
                events.send_event(ImportWrapper {
                    owner,
                    alias,
                    material,
                    cancel,
                    reply: Arc::new(Mutex::new(Some(tx))),
                });
                rx.await
                    .map_err(lost)?
                    .map_err(|e| Failure::new("ImportDenied", e.to_string()))?;
            }
        }
        Ok(ok())
    }
    .boxed())
}
