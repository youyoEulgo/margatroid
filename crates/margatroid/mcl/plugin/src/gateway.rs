use crate::{evaluate_storage, handler, types::QueueUnlocked};
use agent_core::{Agent, AgentError, AgentErrorKind, OperationMode, OperationPermit};
use app_runtime_plugin::WorldEventExt;
use async_runtime_plugin::AsyncRuntimeHandle;
use core_plugin::{App, Entity, World};
use futures_util::{FutureExt, future::BoxFuture};
use margatroid_message::Message;
use mcl_core::{EffectStep, MclSource, MessageAction, MessageCall, MessageFailure, MessageGateway};
use std::{
    collections::{BTreeSet, VecDeque},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
};
use storage_core::{AgentStorage, HistoryRecord, StorageOperation};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

type Outcome = Result<Message, MessageFailure>;
type Work = BoxFuture<'static, Outcome>;
pub(crate) struct Incoming(Mutex<Option<MessageCall>>);
impl core_plugin::Event for Incoming {}

pub(crate) fn install(app: &mut App) {
    let events = app.world().event_sender();
    app.world_mut()
        .insert_resource(MessageGateway::new(move |call| {
            events.send_event(Incoming(Mutex::new(Some(call))));
        }));
}

struct Pending {
    call: MessageCall,
    permit: OperationPermit,
    _identity: Arc<()>,
}
#[derive(Default)]
struct Waiting(VecDeque<Pending>);
impl core_plugin::Component for Waiting {}

fn validate(world: &World, call: &MessageCall) -> Result<CancellationToken, MessageFailure> {
    if call.cancel.is_cancelled() || call.reply.is_closed() {
        return Err(MessageFailure::new("Cancelled", "caller stopped"));
    }
    let token = handler::validate_identity(world, call.target, &call.source)
        .map_err(|e| MessageFailure::new(format!("{:?}", e.kind), e.message))?
        .ok_or_else(|| MessageFailure::new("SourceInvalid", "missing execution instance"))?;
    if token.is_cancelled() {
        return Err(MessageFailure::new("Cancelled", "execution stopped"));
    }
    if let MclSource::Entity { entity, .. } = &call.source {
        let workspace = world
            .get_component::<Agent>(call.target)
            .unwrap()
            .workspace();
        if *entity != workspace
            && world
                .get_component::<Agent>(*entity)
                .is_none_or(|a| a.workspace() != workspace)
        {
            return Err(MessageFailure::new(
                "SourceInvalid",
                "target belongs to another workspace",
            ));
        }
    }
    Ok(token)
}

pub(crate) fn accept(world: &mut World, targets: &mut BTreeSet<Entity>) {
    let calls: Vec<_> = world
        .event_reader::<Incoming>()
        .into_iter()
        .filter_map(|v| v.0.lock().unwrap().take())
        .collect();
    for call in calls {
        let target = call.target;
        let identity = Arc::new(());
        let admitted = validate(world, &call).and_then(|_| {
            world
                .get_component::<Agent>(target)
                .unwrap()
                .operations()
                .admit(&call.id, &identity)
                .map_err(|e| MessageFailure::new(format!("{:?}", e.kind), e.message))
        });
        let permit = match admitted {
            Ok(v) => v,
            Err(e) => {
                let _ = call.reply.send(Err(e));
                continue;
            }
        };
        if !world.contains_component::<Waiting>(target) {
            world.insert_component(target, Waiting::default());
        }
        world
            .get_component_mut::<Waiting>(target)
            .unwrap()
            .0
            .push_back(Pending {
                call,
                permit,
                _identity: identity,
            });
        targets.insert(target);
    }
}

fn settle(reply: oneshot::Sender<Outcome>, permit: OperationPermit, outcome: Outcome) {
    let cleanup = outcome
        .as_ref()
        .err()
        .filter(|e| matches!(e.kind.as_str(), "CleanupFailed" | "CommitUnknown"))
        .map(|e| AgentError::new(AgentErrorKind::CleanupFailed, e.message.clone()));
    let _ = reply.send(outcome);
    permit.finish(cleanup);
}

pub(crate) fn dispatch(world: &mut World, target: Entity) {
    if !world.contains_component::<Waiting>(target) {
        return;
    }
    let events = world.event_sender();
    loop {
        let queue = &mut world.get_component_mut::<Waiting>(target).unwrap().0;
        let Some(front) = queue.front_mut() else {
            return;
        };
        let mode = match front.call.action {
            MessageAction::Evaluate(_) => OperationMode::Serial,
            MessageAction::Execute(..) => OperationMode::Concurrent,
        };
        let wake = events.clone();
        if !front
            .permit
            .try_start(mode, move || wake.send_event(QueueUnlocked(target)))
        {
            return;
        }
        let Pending { call, permit, .. } = queue.pop_front().unwrap();
        let source_cancel = match validate(world, &call) {
            Ok(v) => v,
            Err(e) => {
                settle(call.reply, permit, Err(e));
                continue;
            }
        };
        let cancel = permit.cancel_token();
        if cancel.is_cancelled() {
            settle(
                call.reply,
                permit,
                Err(MessageFailure::new("Cancelled", "Agent closing")),
            );
            continue;
        }
        let Some(storage) = world.get_component::<AgentStorage>(target).cloned() else {
            settle(
                call.reply,
                permit,
                Err(MessageFailure::new(
                    "StorageFailed",
                    "Agent storage missing",
                )),
            );
            continue;
        };
        let agent = world.get_component::<Agent>(target).unwrap();
        let instance = agent.instance().to_owned();
        let (name, turn) = match &call.action {
            MessageAction::Evaluate(_) => ("eval", agent.turn().clone()),
            MessageAction::Execute(step, _) => (
                step.name(),
                match step.as_ref() {
                    EffectStep::ToolCall { turn } | EffectStep::Inference { turn, .. } => {
                        turn.clone()
                    }
                },
            ),
        };
        let MessageCall {
            id,
            source,
            action,
            reply,
            cancel: caller,
            ..
        } = call;
        let (tx, rx) = oneshot::channel::<(
            Result<Work, MessageFailure>,
            oneshot::Sender<Outcome>,
            OperationPermit,
        )>();
        let storage_for_audit = storage.clone();
        let audit_id = id.clone();
        let token = cancel.clone();
        // Reserve supervision before emitting any irreversible domain work.
        let Some(runtime) = world.get_resource::<AsyncRuntimeHandle>() else {
            settle(
                reply,
                permit,
                Err(MessageFailure::new("Closed", "runtime missing")),
            );
            continue;
        };
        let supervise = async move {
            let Ok((prepared, reply, permit)) = rx.await else {
                return;
            };
            let work = async {
                let mut job = prepared?;
                tokio::select! {
                    biased;
                    _=caller.cancelled()=> {token.cancel();job.await},
                    _=source_cancel.cancelled()=>{token.cancel();job.await},
                    outcome=&mut job=>outcome,
                }
            };
            let outcome = AssertUnwindSafe(work)
                .catch_unwind()
                .await
                .unwrap_or_else(|_| {
                    Err(MessageFailure::new(
                        "CleanupFailed",
                        "message operation panicked",
                    ))
                });
            let record = HistoryRecord {
                source: Some(source.audit_identity().to_owned()),
                turn,
                kind: "mcl".into(),
                content: name.into(),
                payload: serde_json::json!({
                    "id":audit_id,"text":name,"operation":name,"source_instance":source.instance(),
                    "succeeded":outcome.is_ok(),"count":outcome.as_ref().ok().map(Message::len),
                    "error":outcome.as_ref().err().map(|e|&e.kind)
                }),
                created_at_ms: None,
            };
            let audit = tokio::task::spawn_blocking(move || {
                storage_core::execute_storage(
                    &storage_for_audit,
                    StorageOperation::AppendHistory {
                        records: vec![record],
                    },
                )
            })
            .await;
            let result = match audit {
                Ok(Ok(_)) => outcome,
                _ => Err(MessageFailure::new(
                    "CommitUnknown",
                    "operation executed but audit was not confirmed",
                )),
            };
            settle(reply, permit, result);
        };
        if let Err(error) = runtime.spawn(supervise) {
            settle(
                reply,
                permit,
                Err(MessageFailure::new("Closed", error.to_string())),
            );
            continue;
        }
        let work: Result<Work, MessageFailure> = match action {
            MessageAction::Evaluate(expr) => world
                .get_resource::<address::ResourceRoots>()
                .cloned()
                .ok_or_else(|| MessageFailure::new("SourceInvalid", "message roots missing"))
                .map(|roots| {
                    async move {
                        evaluate_storage(expr, roots, Default::default(), cancel, storage, instance)
                            .await
                            .map_err(|e| MessageFailure::new(format!("{:?}", e.kind), e.message))
                    }
                    .boxed()
                }),
            MessageAction::Execute(step, input) => {
                handler::prepare_message_effect(world, &id, target, cancel, step, input)
            }
        };
        if let Err((_, reply, permit)) = tx.send((work, reply, permit)) {
            settle(
                reply,
                permit,
                Err(MessageFailure::new(
                    "CleanupFailed",
                    "supervisor lost after dispatch",
                )),
            );
        }
    }
}
