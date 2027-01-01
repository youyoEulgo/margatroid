use crate::{control, evaluate_storage, handler};
use agent_core::{Agent, AgentError, AgentErrorKind, OperationMode, OperationPermit};
use sekaio::{Entity, World};
use sekaio_async_runtime_core::AsyncRuntimeHandle;
use sekaio_runtime_core::WorldEventExt;
use execution_core::{ExecutionGateway, ExecutionSource, MessageAction, MessageCall, MessageFailure};
use execution_core::{HostAction, HostCall, HostOutput};
use futures_util::{FutureExt, future::BoxFuture};
use margatroid_message::MessageSequence;
use std::{
    collections::{BTreeSet, VecDeque},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex},
};
use storage_core::AgentStorage;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub(crate) type Outcome = Result<HostOutput, MessageFailure>;
pub(crate) type Work = BoxFuture<'static, Outcome>;
/// Signals that dispatch can retry a target's blocked operation queue.
#[derive(sekaio::Event)]
pub(crate) struct ExecutionQueueReady(pub Entity);
enum Action {
    Message(MessageAction),
    Host(HostAction),
}
enum Reply {
    Message(oneshot::Sender<Result<MessageSequence, MessageFailure>>),
    Host(oneshot::Sender<Outcome>),
}
impl Reply {
    fn is_closed(&self) -> bool {
        match self {
            Self::Message(r) => r.is_closed(),
            Self::Host(r) => r.is_closed(),
        }
    }
    fn send(self, result: Outcome) {
        match self {
            Self::Message(r) => {
                let _ = r.send(result.and_then(|v| match v {
                    HostOutput::Message(msg) => Ok(msg),
                    _ => Err(MessageFailure::new("InvalidMessage", "not a message")),
                }));
            }
            Self::Host(r) => {
                let _ = r.send(result);
            }
        }
    }
}
struct Call {
    id: String,
    source: ExecutionSource,
    target: Entity,
    cancel: CancellationToken,
    action: Action,
    reply: Reply,
}
/// Transfers one message or host call from the gateway to the World for admission.
#[derive(sekaio::Event)]
pub(crate) struct ExecutionRequest(Mutex<Option<Call>>);
pub fn execution_gateway(world: &World) -> ExecutionGateway {
    let events = world.event_sender();
    let host = events.clone();
    ExecutionGateway::new(
        move |MessageCall {
                  id,
                  source,
                  target,
                  cancel,
                  action,
                  reply,
              }| {
            events.send_event(ExecutionRequest(Mutex::new(Some(Call {
                id,
                source,
                target,
                cancel,
                action: Action::Message(action),
                reply: Reply::Message(reply),
            }))))
        },
    )
    .with_host(
        move |HostCall {
                  id,
                  source,
                  target,
                  cancel,
                  action,
                  reply,
              }| {
            host.send_event(ExecutionRequest(Mutex::new(Some(Call {
                id,
                source,
                target,
                cancel,
                action: Action::Host(action),
                reply: Reply::Host(reply),
            }))))
        },
    )
}
struct Pending {
    call: Call,
    permit: OperationPermit,
    _identity: Arc<()>,
}
/// Holds admitted calls and their operation permits in dispatch order for one target.
#[derive(Default, sekaio::Component)]
struct Waiting(VecDeque<Pending>);

fn validate(world: &World, call: &Call) -> Result<CancellationToken, MessageFailure> {
    if call.cancel.is_cancelled() || call.reply.is_closed() {
        return Err(MessageFailure::new("Cancelled", "caller stopped"));
    }
    let token = handler::validate_identity(world, call.target, &call.source)
        .map_err(|e| MessageFailure::new(format!("{:?}", e.kind), e.message))?
        .ok_or_else(|| MessageFailure::new("SourceInvalid", "missing execution instance"))?;
    if token.is_cancelled() {
        return Err(MessageFailure::new("Cancelled", "execution stopped"));
    }
    if let ExecutionSource::Entity { entity, .. } = &call.source {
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
        .event_reader::<ExecutionRequest>()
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
                call.reply.send(Err(e));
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

fn settle(reply: Reply, permit: OperationPermit, outcome: Outcome) {
    let cleanup = outcome
        .as_ref()
        .err()
        .filter(|e| matches!(e.kind.as_str(), "CleanupFailed" | "CommitUnknown"))
        .map(|e| AgentError::new(AgentErrorKind::CleanupFailed, e.message.clone()));
    reply.send(outcome);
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
            Action::Message(MessageAction::Execute(..))
            | Action::Host(HostAction::FinishTurn(_)) => OperationMode::Concurrent,
            _ => OperationMode::Serial,
        };
        let wake = events.clone();
        if !front
            .permit
            .try_start(mode, move || wake.send_event(ExecutionQueueReady(target)))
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
        let Call {
            id,
            source,
            action,
            reply,
            cancel: caller,
            ..
        } = call;
        let (tx, rx) = oneshot::channel::<(Result<Work, MessageFailure>, Reply, OperationPermit)>();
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
        let (handoff, ready) = if matches!(action, Action::Host(HostAction::Invoke { .. })) {
            let (send, recv) = oneshot::channel();
            (Some(send), Some(recv))
        } else {
            (None, None)
        };
        let supervise = async move {
            let Ok((prepared, reply, mut permit)) = rx.await else {
                return;
            };
            let work = async {
                let mut task = prepared?;
                let job = async {
                    if let Some(ready) = ready {
                        tokio::select! {
                            biased;
                            Ok(()) = ready => permit.allow_concurrent(),
                            outcome=&mut task=>return outcome,
                        }
                    }
                    task.await
                };
                tokio::pin!(job);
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
            settle(reply, permit, outcome);
        };
        if let Err(error) = runtime.spawn_named("Execution supervisor", supervise) {
            settle(
                reply,
                permit,
                Err(MessageFailure::new("Closed", error.to_string())),
            );
            continue;
        }
        let work: Result<Work, MessageFailure> = match action {
            Action::Message(MessageAction::Evaluate(expr)) => world
                .get_resource::<address::ResourceRoots>()
                .cloned()
                .ok_or_else(|| MessageFailure::new("SourceInvalid", "message roots missing"))
                .map(|roots| {
                    async move {
                        evaluate_storage(expr, roots, Default::default(), cancel, storage)
                            .await
                            .map(HostOutput::Message)
                            .map_err(|e| MessageFailure::new(format!("{:?}", e.kind), e.message))
                    }
                    .boxed()
                }),
            Action::Host(HostAction::Invoke { step, input }) => Ok(handler::prepare_invocation(
                world,
                id,
                target,
                cancel,
                Arc::new(step),
                input,
                storage,
                handoff,
            )),
            Action::Host(action) => {
                control::prepare(world, target, storage, &source, cancel, action)
            }
            Action::Message(MessageAction::Execute(step, input)) => {
                Ok(handler::prepare_invocation(
                    world,
                    id,
                    target,
                    cancel,
                    step,
                    execution_core::MessageInput::Messages(input),
                    storage,
                    None,
                ))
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
