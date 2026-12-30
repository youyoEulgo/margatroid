use address::Address;
use agent_core::{Agent, AgentState};
use app_runtime_plugin::{RuntimeEventSender, WorldEventExt};
use core_plugin::{Entity, World};
use execution_core::*;
use futures_util::FutureExt;
use inference_core::{
    AgentInferenceConfig, InferenceMessage, InferenceRequest, InferenceResponse, InferenceToolCall,
};
use lua_runtime_core::DriverLuaVm;
use margatroid_message::{AgentMessage, Media, MessageSequence, TokenUsage, ToolCall};
use serde_json::Value;
use std::collections::BTreeSet;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tool_core::ToolExecuteRequest;

fn error(kind: ExecutionErrorKind, message: impl Into<String>) -> ExecutionError {
    ExecutionError::new(kind, message)
}

pub(crate) fn validate_identity(
    world: &World,
    target: Entity,
    source: &ExecutionSource,
) -> Result<Option<CancellationToken>, ExecutionError> {
    let agent = world.get_component::<Agent>(target).ok_or_else(|| {
        error(
            ExecutionErrorKind::TargetMissing,
            "execution target Agent is missing",
        )
    })?;
    if !matches!(agent.state(), AgentState::Starting | AgentState::Running) {
        return Err(error(
            ExecutionErrorKind::Closed,
            "Agent is not accepting commands",
        ));
    }
    let (source, source_address, source_instance) = match source {
        ExecutionSource::Entity {
            entity,
            address,
            instance,
        } => (*entity, address, instance),
        ExecutionSource::External { identity, cancel } => {
            if identity.trim().is_empty()
                || identity.len() > 512
                || identity.chars().any(char::is_control)
            {
                return Err(error(
                    ExecutionErrorKind::SourceInvalid,
                    "external execution source identity is invalid",
                ));
            }
            if cancel.is_cancelled() {
                return Err(error(
                    ExecutionErrorKind::SourceInvalid,
                    "external execution source is closed",
                ));
            }
            return Ok(Some(cancel.clone()));
        }
    };
    if !world.is_alive(source) {
        return Err(error(
            ExecutionErrorKind::SourceInvalid,
            "execution source is missing",
        ));
    }
    if !world
        .get_component::<Address>(source)
        .is_some_and(|address| address.as_str() == source_address)
    {
        return Err(error(
            ExecutionErrorKind::SourceInvalid,
            "execution source address does not match its caller",
        ));
    }
    if let Some(instance) = source_instance {
        if instance.starts_with("task-instance:") {
            let tasks = world
                .get_component::<tool_core::ToolTasks>(source)
                .ok_or_else(|| error(ExecutionErrorKind::SourceInvalid, "source tasks missing"))?;
            let handle = tasks
                .list()
                .into_iter()
                .map(|(_, handle)| handle)
                .find(|handle| handle.execution_id() == instance)
                .ok_or_else(|| {
                    error(
                        ExecutionErrorKind::SourceInvalid,
                        "source execution is stale",
                    )
                })?;
            if handle.cancel_token().is_cancelled() || handle.is_cleanup_complete() {
                return Err(error(
                    ExecutionErrorKind::SourceInvalid,
                    "source task closed",
                ));
            }
            return Ok(Some(handle.cancel_token()));
        }
        let vm = world.get_component::<DriverLuaVm>(source).ok_or_else(|| {
            error(
                ExecutionErrorKind::SourceInvalid,
                "Driver source VM is missing",
            )
        })?;
        if vm.instance.owner != source || vm.instance.start_id != *instance {
            return Err(error(
                ExecutionErrorKind::SourceInvalid,
                "Driver source instance is stale",
            ));
        }
        return Ok(Some(vm.cancel.clone()));
    }
    Ok(None)
}

type PendingTool = (
    InferenceToolCall,
    Option<oneshot::Receiver<Result<tool_core::ToolExecuteResponse, tool_core::ToolError>>>,
    Option<String>,
);

struct Dispatch {
    prepare: Option<inference_core::InputPreparation>,
    events: RuntimeEventSender,
    config: Option<inference_core::InferenceParameters>,
}
fn submit_inference(
    dispatch: &Dispatch,
    id: String,
    agent: Entity,
    turn: Option<String>,
    tag: Option<Value>,
    messages: Vec<InferenceMessage>,
    cancel: CancellationToken,
) -> Result<
    oneshot::Receiver<Result<InferenceResponse, inference_core::InferenceError>>,
    ExecutionError,
> {
    let config = dispatch.config.clone().ok_or_else(|| {
        error(
            ExecutionErrorKind::EffectFailed,
            "Agent inference configuration is missing",
        )
    })?;
    let (sender, receiver) = oneshot::channel();
    dispatch.events.send_event(InferenceRequest {
        id,
        agent,
        turn,
        tag,
        messages,
        config,
        cancel,
        reply: Arc::new(Mutex::new(Some(sender))),
    });
    Ok(receiver)
}

fn submit_tools(
    dispatch: &Dispatch,
    agent: Entity,
    turn: Option<String>,
    task_prefix: String,
    calls: Vec<(InferenceToolCall, Option<String>)>,
) -> Vec<PendingTool> {
    let mut pending = Vec::with_capacity(calls.len());
    for (index, (mut call, failed)) in calls.into_iter().enumerate() {
        if let Some(failed) = failed {
            pending.push((call, None, Some(failed)));
            continue;
        }
        let (sender, receiver) = oneshot::channel();
        dispatch.events.send_event(ToolExecuteRequest::Registered {
            id: format!("tool:{task_prefix}:{index}"),
            agent,
            turn: turn.clone(),
            alias: call.name.clone(),
            call_id: call.id.clone(),
            arguments: call.arguments.take(),
            reply: Arc::new(Mutex::new(Some(sender))),
        });
        pending.push((call, Some(receiver), None));
    }
    pending
}

fn message_failure(failure: ExecutionError) -> MessageFailure {
    MessageFailure::new(format!("{:?}", failure.kind), failure.message)
}

fn inference_failure(failure: inference_core::InferenceError) -> MessageFailure {
    use inference_core::InferenceErrorKind::*;
    let retryable = match failure.kind {
        Timeout | RequestFailed | ResponseIncomplete => true,
        ResponseStatus | ProviderError => {
            failure
                .details
                .as_ref()
                .and_then(|details| details.get("retryable"))
                .and_then(Value::as_bool)
                == Some(true)
        }
        _ => false,
    };
    MessageFailure {
        request_id: None,
        kind: format!("{:?}", failure.kind),
        message: failure.message,
        retryable,
        details: failure.details,
    }
}

fn parse_arguments(arguments: &str) -> Result<Value, ExecutionError> {
    serde_json::from_str(arguments).map_err(|_| {
        error(
            ExecutionErrorKind::InvalidMessage,
            "tool call arguments are not JSON",
        )
    })
}

fn typed_calls(
    calls: &[ToolCall],
) -> Result<Vec<(InferenceToolCall, Option<String>)>, MessageFailure> {
    let mut unique = BTreeSet::new();
    calls
        .iter()
        .map(|call| {
            if call.id.trim().is_empty() || call.tool_name.trim().is_empty() {
                return Err(MessageFailure::new(
                    "InvalidMessage",
                    "tool call id and name must be nonempty",
                ));
            }
            if !unique.insert(&call.id) {
                return Err(MessageFailure::new(
                    "InvalidMessage",
                    "duplicate tool call id",
                ));
            }
            let (arguments, failed) = match parse_arguments(&call.arguments) {
                Ok(arguments) => (arguments, None),
                Err(failed) => (Value::Null, Some(failed.to_string())),
            };
            Ok((
                InferenceToolCall {
                    id: call.id.clone(),
                    name: call.tool_name.clone(),
                    arguments,
                },
                failed,
            ))
        })
        .collect()
}

fn inference_images(data: Vec<Media>) -> Vec<inference_core::InferenceImage> {
    data.into_iter()
        .map(|image| inference_core::InferenceImage {
            media_type: image.media_type,
            data: image.data,
        })
        .collect()
}

fn project_message(message: AgentMessage) -> Result<InferenceMessage, MessageFailure> {
    Ok(match message {
        AgentMessage::System {
            content, extension, ..
        } => InferenceMessage::System { content, extension },
        AgentMessage::User {
            content,
            extension,
            data,
            ..
        } => InferenceMessage::User {
            content,
            extension,
            images: inference_images(data),
        },
        AgentMessage::Assistant {
            reasoning,
            content,
            extension,
            tool_calls,
            ..
        } => InferenceMessage::Assistant {
            reasoning,
            content,
            extension,
            tool_calls: typed_calls(&tool_calls)?
                .into_iter()
                .map(|(call, failed)| match failed {
                    Some(message) => Err(MessageFailure::new("InvalidMessage", message)),
                    None => Ok(call),
                })
                .collect::<Result<_, _>>()?,
        },
        AgentMessage::ToolCall {
            tool_call_id,
            content,
            extension,
            data,
            failed,
            ..
        } => {
            if tool_call_id.trim().is_empty() {
                return Err(MessageFailure::new(
                    "InvalidMessage",
                    "tool message call id is missing",
                ));
            }
            InferenceMessage::Tool {
                call_id: tool_call_id,
                content,
                extension,
                images: inference_images(data),
                failed,
            }
        }
    })
}

impl Dispatch {
    fn capture(world: &World, target: Entity) -> Self {
        Self {
            prepare: world
                .get_resource::<inference_core::InputPreparation>()
                .copied(),
            events: world.event_sender(),
            config: world
                .get_component::<AgentInferenceConfig>(target)
                .map(|c| c.parameters.clone()),
        }
    }
}
pub(crate) fn prepare_invocation(
    world: &World,
    id: String,
    target: Entity,
    cancel: CancellationToken,
    step: Arc<Invocation>,
    input: MessageInput,
    storage: storage_core::AgentStorage,
    prepared: Option<oneshot::Sender<()>>,
) -> crate::gateway::Work {
    let dispatch = Dispatch::capture(world, target);
    let roots = world.get_resource::<address::ResourceRoots>().cloned();
    async move {
        let input = match input {
            MessageInput::Messages(input) => input,
            MessageInput::Expression(expr) => {
                let roots = roots
                    .ok_or_else(|| MessageFailure::new("SourceInvalid", "message roots missing"))?;
                crate::evaluate_storage(
                    expr,
                    roots,
                    Default::default(),
                    cancel.clone(),
                    storage.clone(),
                )
                .await
                .map_err(message_failure)?
            }
        };
        let job = tokio::task::spawn_blocking(move || {
            dispatch_invocation(dispatch, &id, target, cancel, step, input)
        })
        .await
        .map_err(|e| MessageFailure::new("CleanupFailed", e.to_string()))??;
        // The request has been handed off. Waiting for the reply must not block
        // tools from submitting commands to this same Agent.
        if let Some(prepared) = prepared {
            let _ = prepared.send(());
        }
        let result = job.await?;
        tokio::task::spawn_blocking(move || crate::data::save_invocation(&storage, result))
            .await
            .map_err(|e| MessageFailure::new("CommitUnknown", e.to_string()))?
            .map(HostOutput::Message)
            .map_err(|e| {
                if e.kind == "InvalidMessage" {
                    return e;
                }
                MessageFailure::new(
                    "CommitUnknown",
                    format!("effect completed but storage failed: {}", e.message),
                )
            })
    }
    .boxed()
}
fn dispatch_invocation(
    dispatch: Dispatch,
    id: &str,
    target: Entity,
    cancel: CancellationToken,
    step: Arc<Invocation>,
    input: MessageSequence,
) -> Result<
    futures_util::future::BoxFuture<'static, Result<MessageSequence, MessageFailure>>,
    MessageFailure,
> {
    if cancel.is_cancelled() {
        return Err(MessageFailure::new(
            "Cancelled",
            "effect cancelled before dispatch",
        ));
    }
    match Arc::unwrap_or_clone(step) {
        Invocation::Inference { turn, tag } => {
            let messages = input.try_map_loaded(
                |item| {
                    if cancel.is_cancelled() {
                        return Err(MessageFailure::new(
                            "Cancelled",
                            "inference projection cancelled",
                        ));
                    }
                    let mut message = project_message(Arc::unwrap_or_clone(item))?;
                    if let Some(prepare) = dispatch.prepare {
                        (prepare.0)(&mut message);
                    }
                    Ok(message)
                },
                |e| MessageFailure::new("StorageFailed", e),
            )?;
            if cancel.is_cancelled() {
                return Err(MessageFailure::new(
                    "Cancelled",
                    "inference projection cancelled",
                ));
            }
            let id = id.to_owned();
            let receiver = submit_inference(
                &dispatch,
                id.clone(),
                target,
                turn,
                tag.clone().map(Value::Object),
                messages,
                cancel.clone(),
            )
            .map_err(message_failure)?;
            Ok(async move {
                let response = receiver
                    .await
                    .map_err(|_| MessageFailure::new("CleanupFailed", "inference reply was lost"))?
                    .map_err(|failure| {
                        let mut err = inference_failure(failure);
                        err.request_id = Some(id.clone());
                        err
                    })?;
                // Ordinary turn abort freezes accepted text. Do not persist
                // the domain's Completed acknowledgement as a final answer.
                let stopped = cancel.is_cancelled() && response.tool_calls.is_empty();
                let tool_calls = response
                    .tool_calls
                    .into_iter()
                    .map(|call| ToolCall {
                        id: call.id,
                        tool_name: call.name,
                        arguments: call.arguments.to_string(),
                    })
                    .collect();
                Ok(MessageSequence::new(vec![AgentMessage::Assistant {
                    created_at_ms: None,
                    tag,
                    extension: response.extension,
                    request_id: Some(id),
                    reasoning: response.reasoning,
                    content: response.content,
                    tool_calls,
                    usage: response.usage.map(|usage| TokenUsage {
                        input_tokens: usage.input_tokens,
                        output_tokens: usage.output_tokens,
                        cache_hit_tokens: usage.cache_hit_tokens,
                    }),
                    stop_reason: (!stopped).then(|| response.stop_reason.as_str().to_owned()),
                }]))
            }
            .boxed())
        }
        Invocation::ToolCall { turn } => {
            if input.len() != 1 {
                return Err(MessageFailure::new(
                    "InvalidMessage",
                    "toolcall requires one assistant message",
                ));
            }
            let input = input
                .materialize()
                .map_err(|e| MessageFailure::new("StorageFailed", e))?;
            if cancel.is_cancelled() {
                return Err(MessageFailure::new(
                    "Cancelled",
                    "tool projection cancelled",
                ));
            }
            let calls = match input.items() {
                [item] => match item.as_ref() {
                    AgentMessage::Assistant { tool_calls, .. } => Some(tool_calls),
                    _ => None,
                },
                _ => None,
            }
            .ok_or_else(|| {
                MessageFailure::new("InvalidMessage", "toolcall requires one assistant message")
            })?;
            let pending = submit_tools(
                &dispatch,
                target,
                turn,
                tool_batch_prefix(),
                typed_calls(calls)?,
            );
            Ok(async move {
                // Do not short-circuit a batch while other tools still owe replies.
                let results =
                    futures_util::future::join_all(pending.into_iter().map(message_tool_reply))
                        .await;
                // Cleanup failure must reach the queue even if an earlier submission failed.
                if let Some(failure) = results
                    .iter()
                    .filter_map(|r| r.as_ref().err())
                    .find(|e| e.kind == "CleanupFailed")
                {
                    return Err(failure.clone());
                }
                results
                    .into_iter()
                    .collect::<Result<_, _>>()
                    .map(MessageSequence::new)
            }
            .boxed())
        }
    }
}

async fn message_tool_reply(
    (call, receiver, fallback): PendingTool,
) -> Result<AgentMessage, MessageFailure> {
    use tool_core::ToolErrorKind::*;
    let (content, images, failed) = match (receiver, fallback) {
        (None, Some(message)) => (message, Vec::new(), true),
        (Some(receiver), None) => match receiver.await {
            Ok(Ok(response)) => {
                if (!response.call_id.is_empty() && response.call_id != call.id)
                    || (!response.alias.is_empty() && response.alias != call.name)
                {
                    return Err(MessageFailure::new(
                        "EffectFailed",
                        "tool response association does not match request",
                    ));
                }
                (response.content, response.images, response.failed)
            }
            Ok(Err(failure)) => match failure.kind {
                TaskMissing if failure.is_missing_target() => {
                    (failure.to_string(), Vec::new(), true)
                }
                AliasMissing | InvalidArguments | InvalidDefinition | ExecutionFailed
                | OutputTooLarge | Timeout | MissingReturn | AlreadyReturned => {
                    (failure.to_string(), Vec::new(), true)
                }
                InvalidRequest | AgentMissing | TaskMissing | DuplicateTask | ReadFailed
                | Closed | SubmitFailed | WrapperUnavailable | RunnerStartFailed
                | RunnerProtocolFailed | Cancelled | TaskPanicked | CleanupFailed | InputClosed
                | InputFull | LogFailed => {
                    return Err(MessageFailure::new(
                        format!("{:?}", failure.kind),
                        failure.message,
                    ));
                }
            },
            Err(_) => {
                return Err(MessageFailure::new(
                    "CleanupFailed",
                    "tool call reply was lost",
                ));
            }
        },
        _ => unreachable!("each tool has either a receiver or a local failure"),
    };
    Ok(AgentMessage::ToolCall {
        created_at_ms: None,
        tag: None,
        extension: None,
        tool_call_id: call.id,
        tool_name: call.name,
        content,
        data: images
            .into_iter()
            .map(|image| Media {
                media_type: image.media_type,
                data: image.data,
            })
            .collect(),
        failed,
    })
}

fn tool_batch_prefix() -> String {
    static NEXT_TOOL_BATCH: AtomicU64 = AtomicU64::new(1);
    format!(
        "{}:{}",
        std::process::id(),
        NEXT_TOOL_BATCH.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod invocation_tests {
    use super::*;
    use serde_json::json;
    fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        value.lock().unwrap()
    }
    use core_plugin::App;
    use tool_core::{ToolError, ToolErrorKind, ToolExecuteResponse};

    fn prepare_dispatch(
        world: &mut World,
        id: &str,
        target: Entity,
        cancel: CancellationToken,
        step: Arc<Invocation>,
        input: MessageSequence,
    ) -> Result<
        futures_util::future::BoxFuture<'static, Result<MessageSequence, MessageFailure>>,
        MessageFailure,
    > {
        dispatch_invocation(
            Dispatch::capture(world, target),
            id,
            target,
            cancel,
            step,
            input,
        )
    }
    fn app() -> App {
        let mut app = App::new();
        app.add_plugin(app_runtime_plugin::RuntimePlugin::default());
        app
    }

    fn assistant(calls: &[(&str, &str)]) -> MessageSequence {
        MessageSequence::new(vec![AgentMessage::Assistant {
            created_at_ms: None,
            request_id: None,
            reasoning: None,
            tag: None,
            extension: None,
            content: None,
            usage: None,
            stop_reason: None,
            tool_calls: calls
                .iter()
                .map(|&(id, arguments)| ToolCall {
                    id: id.into(),
                    tool_name: "lookup".into(),
                    arguments: arguments.into(),
                })
                .collect(),
        }])
    }

    #[tokio::test]
    async fn inference_dispatch_and_assistant_preserve_domain_fields() {
        let mut app = app();
        let world = app.world_mut();
        let target = world.spawn();
        world.insert_component(
            target,
            AgentInferenceConfig::new(
                inference_core::InferenceParameters {
                    model: "m".into(),
                    temperature: None,
                    top_p: None,
                    max_output_tokens: None,
                    stop: vec![],
                },
                Arc::new(|_| {}),
            ),
        );
        let tag = serde_json::Map::from_iter([("token".into(), json!(1))]);
        let input = MessageSequence::new(vec![AgentMessage::User {
            created_at_ms: None,
            tag: None,
            extension: Some(tag.clone()),
            content: "question".into(),
            data: vec![Media {
                media_type: "image/png".into(),
                data: "abc".into(),
            }],
        }]);
        let work = prepare_dispatch(
            world,
            "req",
            target,
            CancellationToken::new(),
            Arc::new(Invocation::Inference {
                turn: Some("turn".into()),
                tag: Some(tag.clone()),
            }),
            input,
        )
        .unwrap();
        world.advance_event_frame();
        let request = world
            .event_reader::<InferenceRequest>()
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(request.agent, target);
        assert_eq!(request.turn.as_deref(), Some("turn"));
        assert_eq!(request.tag, Some(json!({"token":1})));
        assert!(
            matches!(request.messages.as_slice(), [InferenceMessage::User { images, extension: Some(ext), .. }] if images[0].data == "abc" && ext == &tag)
        );
        let response = InferenceResponse {
            reasoning: Some("reason".into()),
            content: Some("answer".into()),
            stop_reason: inference_core::InferenceStopReason::ToolCalls,
            usage: Some(inference_core::InferenceUsage {
                input_tokens: 7,
                output_tokens: 4,
                cache_hit_tokens: Some(3),
            }),
            extension: Some(tag.clone()),
            tool_calls: vec![InferenceToolCall {
                id: "a".into(),
                name: "lookup".into(),
                arguments: json!({"q":1}),
            }],
            session_extension: None,
        };
        lock(&request.reply)
            .take()
            .unwrap()
            .send(Ok(response))
            .unwrap();
        let output = work.await.unwrap();
        let AgentMessage::Assistant {
            request_id,
            tag: actual,
            usage,
            stop_reason,
            extension,
            tool_calls,
            reasoning,
            ..
        } = output.items()[0].as_ref()
        else {
            panic!()
        };
        assert_eq!(request_id.as_deref(), Some("req"));
        assert_eq!(actual.as_ref(), Some(&tag));
        assert_eq!(extension, actual);
        assert_eq!(usage.as_ref().unwrap().cache_hit_tokens, Some(3));
        assert_eq!(stop_reason.as_deref(), Some("tool_calls"));
        assert_eq!(reasoning.as_deref(), Some("reason"));
        assert_eq!(tool_calls[0].arguments, r#"{"q":1}"#);
    }

    #[test]
    fn retry_advice_is_typed_and_details_survive() {
        use inference_core::InferenceErrorKind::*;
        for (kind, retryable) in [
            (ProviderError, true),
            (ResponseStatus, true),
            (Timeout, true),
            (ResponseInvalid, false),
        ] {
            let details = Some(json!({"retryable":true,"request_id":"r"}));
            let failure = inference_failure(inference_core::InferenceError {
                kind,
                message: "failed".into(),
                details: details.clone(),
            });
            assert_eq!(failure.retryable, retryable);
            assert_eq!(failure.details, details);
        }
    }

    #[tokio::test]
    async fn tool_batch_validates_before_dispatch_and_preserves_positions() {
        let mut app = app();
        let world = app.world_mut();
        let target = world.spawn();
        let step = Arc::new(Invocation::ToolCall {
            turn: Some("turn".into()),
        });
        let mut prepare = |input| {
            prepare_dispatch(
                world,
                "req",
                target,
                CancellationToken::new(),
                step.clone(),
                input,
            )
        };
        for input in [
            MessageSequence::new(vec![]),
            assistant(&[]).concat(&assistant(&[])),
            assistant(&[("a", "{}"), ("a", "{}")]),
            assistant(&[("a", "{}"), (" ", "{}")]),
        ] {
            assert!(prepare(input).is_err());
        }
        assert!(prepare(assistant(&[])).unwrap().await.unwrap().empty());
        let work = prepare(assistant(&[("a", "{}"), ("b", "{"), ("c", "{}")])).unwrap();
        world.advance_event_frame();
        let requests: Vec<_> = world
            .event_reader::<ToolExecuteRequest>()
            .into_iter()
            .map(|request| {
                let ToolExecuteRequest::Registered {
                    call_id,
                    turn,
                    reply,
                    ..
                } = request
                else {
                    panic!()
                };
                assert_eq!(turn.as_deref(), Some("turn"));
                (call_id.as_str(), lock(reply).take().unwrap())
            })
            .collect();
        let [("a", first), ("c", last)]: [_; 2] = requests.try_into().unwrap() else {
            panic!()
        };
        last.send(Err(ToolError::new(ToolErrorKind::InvalidArguments, "bad")))
            .unwrap();
        first
            .send(Ok(ToolExecuteResponse {
                call_id: "a".into(),
                alias: "lookup".into(),
                content: "done".into(),
                images: vec![],
                failed: false,
            }))
            .unwrap();
        let output = work.await.unwrap();
        let actual: Vec<_> = output
            .items()
            .iter()
            .map(|item| match item.as_ref() {
                AgentMessage::ToolCall {
                    tool_call_id,
                    failed,
                    ..
                } => (tool_call_id.as_str(), *failed),
                _ => panic!(),
            })
            .collect();
        assert_eq!(actual, [("a", false), ("b", true), ("c", true)]);
    }

    #[tokio::test]
    async fn infrastructure_failure_still_waits_for_all_replies() {
        let mut app = app();
        let world = app.world_mut();
        let target = world.spawn();
        let mut work = prepare_dispatch(
            world,
            "req",
            target,
            CancellationToken::new(),
            Arc::new(Invocation::ToolCall { turn: None }),
            assistant(&[("a", "{}"), ("b", "{}")]),
        )
        .unwrap();
        world.advance_event_frame();
        let mut replies = world
            .event_reader::<ToolExecuteRequest>()
            .into_iter()
            .map(|event| {
                let ToolExecuteRequest::Registered { reply, .. } = event else {
                    panic!()
                };
                lock(reply).take().unwrap()
            });
        replies
            .next()
            .unwrap()
            .send(Err(ToolError::new(ToolErrorKind::SubmitFailed, "closed")))
            .unwrap();
        assert!(futures_util::poll!(&mut work).is_pending());
        drop(replies.next().unwrap());
        assert_eq!(work.await.unwrap_err().kind, "CleanupFailed");
    }
}
