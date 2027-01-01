use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use address::Address;
use agent_core::{Agent, AgentState, WorldAgentExt};
use sekaio_async_runtime_core::{AsyncRuntimeHandle, Reply};
use sekaio_runtime_core::WorldEventExt;
use client_core::ClientFrame;
use sekaio::World;
use futures_util::{FutureExt, StreamExt};
use inference_core::{
    ActiveInference, DomainRequest, InferenceError, InferenceErrorKind as Kind, InferenceHandle,
    InferenceRequest, InferenceResponse, InferenceStopReason, InferenceToolDefinition, ModelRoute,
    ModelRoutes,
};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tool_resource_core::Tools;

use crate::types::*;

fn error(kind: Kind, message: impl Into<String>) -> InferenceError {
    InferenceError::new(kind, message)
}

fn read_model_config(path: &Path) -> Result<String, InferenceError> {
    let mut source = String::new();
    std::fs::File::open(path)
        .and_then(|file| {
            file.take(MAX_CONFIG_BYTES as u64 + 1)
                .read_to_string(&mut source)
        })
        .map_err(|_| {
            error(
                Kind::InvalidModelRoute,
                "model route configuration could not be read as UTF-8",
            )
        })?;
    if source.len() > MAX_CONFIG_BYTES {
        return Err(error(
            Kind::InvalidModelRoute,
            "model route configuration exceeds budget",
        ));
    }
    Ok(source)
}
pub(crate) fn load_model_routes(path: &Path) -> Result<ModelRoutes, InferenceError> {
    parse_model_routes(&read_model_config(path)?)
}
fn parse_model_routes(source: &str) -> Result<ModelRoutes, InferenceError> {
    let document: ModelRouteDocument = toml::from_str(source)
        .map_err(|_| error(Kind::InvalidModelRoute, "invalid model route configuration"))?;
    let mut entries = BTreeMap::new();
    for config in document.models {
        if config.id.trim().is_empty()
            || config.id.len() > 256
            || config.id.chars().any(char::is_control)
            || config.model.trim().is_empty()
        {
            return Err(error(
                Kind::InvalidModelRoute,
                "empty or invalid model route field",
            ));
        }
        let url = reqwest::Url::parse(&config.base_url)
            .map_err(|_| error(Kind::InvalidModelRoute, "invalid model base URL"))?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(error(
                Kind::InvalidModelRoute,
                "model base URL must be an HTTP API prefix without credentials, query or fragment",
            ));
        }
        build_adapter(
            config.provider,
            config.api_type,
            ProviderRouteInput {
                base_url: &url,
                api_key: &config.api_key,
                thinking: config.thinking.as_deref(),
                reasoning_effort: config.reasoning_effort.as_deref(),
                provider_config: config.provider_config.as_ref(),
            },
        )?;
        let context_window_tokens = parse_context_window(config.context_window.as_deref())?;
        let route = ModelRoute {
            model: config.model,
            provider: config.provider.as_str().into(),
            api_type: config.api_type.as_str().into(),
            base_url: config.base_url,
            api_key: config.api_key,
            context_window_tokens,
            thinking: config.thinking,
            reasoning_effort: config.reasoning_effort,
            provider_config: config.provider_config,
        };
        if entries.insert(config.id, route).is_some() {
            return Err(error(Kind::InvalidModelRoute, "duplicate model route id"));
        }
    }
    Ok(inference_core::ModelRoutes::new(entries))
}

fn parse_context_window(value: Option<&str>) -> Result<u64, InferenceError> {
    let value = value.unwrap_or("1m").trim().to_ascii_lowercase();
    let (number, multiplier) = if let Some(value) = value.strip_suffix('k') {
        (value, 1_000u64)
    } else if let Some(value) = value.strip_suffix('m') {
        (value, 1_000_000)
    } else if let Some(value) = value.strip_suffix('b') {
        (value, 1_000_000_000)
    } else if let Some(value) = value.strip_suffix('t') {
        (value, 1_000_000_000_000)
    } else {
        return Err(error(
            Kind::InvalidModelRoute,
            "context_window requires k, m, b or t suffix",
        ));
    };
    number
        .parse::<u64>()
        .ok()
        .and_then(|value| value.checked_mul(multiplier))
        .filter(|&value| value > 0 && value <= i64::MAX as u64)
        .ok_or_else(|| error(Kind::InvalidModelRoute, "invalid context_window"))
}

fn validate_execution_tag(tag: Option<&serde_json::Value>) -> Result<(), InferenceError> {
    if tag.is_some_and(|value| !value.is_object()) {
        return Err(error(Kind::InvalidParameters, "tag must be an object"));
    }
    Ok(())
}

pub(crate) fn handle_inference(world: &mut World, mut request: InferenceRequest) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    let Some(reply) = request
        .reply
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
    else {
        return;
    };
    if let Err(failure) = validate_execution_tag(request.tag.as_ref()) {
        let _ = reply.send(Err(failure));
        return;
    }
    let Some(agent) = world.get_component::<Agent>(request.agent) else {
        let _ = reply.send(Err(error(Kind::AgentMissing, "Agent entity missing")));
        return;
    };
    if !matches!(agent.state(), AgentState::Starting | AgentState::Running)
        || request.cancel.is_cancelled()
        || request.turn.as_ref().is_some_and(|turn| {
            turn.is_empty()
                || agent.state() != AgentState::Running
                || agent.turn().as_ref() != Some(turn)
        })
    {
        let _ = reply.send(Ok(InferenceResponse::empty_completed()));
        return;
    }
    let prepared = (|| {
        if request.id.trim().is_empty()
            || request.id.len() > 256
            || request.id.chars().any(char::is_control)
        {
            return Err(error(Kind::InvalidRequest, "invalid inference request id"));
        }
        let active = world
            .get_component::<ActiveInference>(request.agent)
            .ok_or_else(|| error(Kind::InvalidRequest, "ActiveInference not initialized"))?;
        if active
            .current
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            return Err(error(Kind::InferenceBusy, "an inference is already active"));
        }
        let agent = world.get_component::<Agent>(request.agent).unwrap();
        let mut session_identity = agent.session_identity().to_owned();
        let model_config = world
            .get_resource::<inference_core::ModelConfigFile>()
            .cloned();
        let mut tools: Vec<InferenceToolDefinition> = world
            .get_component::<Tools>(request.agent)
            .into_iter()
            .flat_map(Tools::iter)
            .map(|(alias, entry)| InferenceToolDefinition {
                name: alias.clone(),
                description: entry.description.clone(),
                input_schema: entry.input_schema.clone(),
            })
            .collect();
        let mut session_extension = world
            .get_component::<Agent>(request.agent)
            .unwrap()
            .session_extension()
            .map(str::to_owned);
        let mut session_source = None;
        let http_request = if model_config.is_none() {
            let route = world
                .get_resource::<ModelRoutes>()
                .and_then(|routes| routes.get(&request.config.model))
                .ok_or_else(|| error(Kind::ModelRouteMissing, "model route not found"))?;
            session_source = Some(SessionSource::from_route(route));
            Some(build_request(
                prepare_domain(
                    &mut request,
                    route,
                    std::mem::take(&mut tools),
                    std::mem::take(&mut session_identity),
                    session_extension.take(),
                )?,
                route,
            )?)
        } else {
            None
        };
        let agent_address = world
            .get_component::<Address>(request.agent)
            .ok_or_else(|| error(Kind::InvalidRequest, "Agent address missing"))?
            .as_str()
            .to_owned();
        let agent_instance = world
            .get_component::<Agent>(request.agent)
            .unwrap()
            .instance()
            .to_owned();
        let clients = world
            .get_resource::<client_core::Clients>()
            .expect("Clients resource missing")
            .clone();
        let runtime = world
            .get_resource::<HttpRuntime>()
            .expect("inference HTTP runtime missing");
        Ok((
            http_request,
            model_config,
            tools,
            session_extension,
            session_identity,
            session_source,
            agent_address,
            agent_instance,
            clients,
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
            runtime.client.clone(),
            Arc::downgrade(&runtime.world),
        ))
    })();
    let (
        http_request,
        model_config,
        tools,
        session_extension,
        session_identity,
        session_source,
        agent_address,
        agent_instance,
        clients,
        source_alive,
        client,
        world_access,
    ) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            let _ = reply.send(Err(error));
            return;
        }
    };
    let gate = Arc::new(Mutex::new(StreamGate::default()));
    let stop_stream = stream_stopper(&gate);
    let agent = request.agent;
    let request_id = request.id.clone();
    let turn = request.turn.clone();
    let cancel = request.cancel.clone();
    let cleanup = InferenceCleanupFinished {
        agent,
        request_id: request_id.clone(),
        source: source_alive.clone(),
        instance: agent_instance.clone(),
    };
    let events = world.event_sender();
    let context = InferenceContext {
        delivery: StreamDelivery {
            diagnostic_storage: world
                .get_component::<storage_core::AgentStorage>(agent)
                .cloned(),
            id: request_id.clone(),
            agent: agent_address,
            turn: turn.clone(),
            tag: request.tag.clone(),
            clients,
            source_alive: source_alive.clone(),
        },
        request,
        reply: Some(reply),
        http_request,
        model_config,
        tools,
        session_extension,
        session_identity,
        session_source,
        agent_instance,
        world: world_access,
        deadline,
        client,
        gate,
        #[cfg(test)]
        cleanup_gate: None,
    };
    let handle = InferenceHandle {
        request_id,
        turn,
        cancel,
        stop_stream,
        task: Arc::new(inference_core::InferenceTaskState::default()),
        source_alive,
    };
    world
        .get_component_mut::<ActiveInference>(agent)
        .expect("ActiveInference remains present")
        .current = Some(handle.clone());
    let launch = InferenceLaunchGuard {
        slot: Arc::new(Mutex::new(Some(context))),
        handle: handle.clone(),
        armed: true,
    };
    let rejected_cleanup = cleanup.clone();
    if let Err(failure) = world
        .get_resource::<AsyncRuntimeHandle>()
        .expect("inference async runtime missing")
        .spawn_named("Model inference", async move {
            launch_inference(launch).await;
            // Keep the runtime's tracked task alive through the supervisor join.
            notify_cleanup(handle, events, cleanup).await;
        })
    {
        // The rejected future drops the armed guard before spawn returns.
        tracing::error!(%failure, "inference launch rejected");
        world.send_event(rejected_cleanup);
    }
}

async fn notify_cleanup(
    handle: InferenceHandle,
    events: sekaio_runtime_core::RuntimeEventSender,
    cleanup: InferenceCleanupFinished,
) {
    if let Err(failure) = handle.wait_finished().await {
        tracing::error!(%failure, "inference task failed");
    }
    events.send_event(cleanup);
}

struct InferenceLaunchGuard {
    slot: Arc<Mutex<Option<InferenceContext>>>,
    handle: InferenceHandle,
    armed: bool,
}
impl InferenceLaunchGuard {
    fn fail(&mut self, failure: InferenceError) {
        self.armed = false;
        self.handle.fail_launch(failure.clone());
        if let Some(mut context) = self
            .slot
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
        {
            finish_inference(&mut context, Err(failure));
        }
    }
}
impl Drop for InferenceLaunchGuard {
    fn drop(&mut self) {
        if self.armed {
            self.fail(error(
                Kind::TaskPanicked,
                "inference launch failed before supervisor handoff",
            ));
        }
    }
}
async fn launch_inference(mut launch: InferenceLaunchGuard) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| attach_supervisor(&launch))) {
        Ok(Ok(())) => launch.armed = false,
        Ok(Err(failure)) => launch.fail(failure),
        Err(_) => launch.fail(error(Kind::TaskPanicked, "inference launch panicked")),
    }
}

fn attach_supervisor(launch: &InferenceLaunchGuard) -> Result<(), InferenceError> {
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
            supervise_inference(context).await;
        }
    });
    launch.handle.attach_task(task)?;
    let _ = start.send(());
    Ok(())
}

fn prepare_domain(
    request: &mut InferenceRequest,
    route: &ModelRoute,
    tools: Vec<InferenceToolDefinition>,
    session_identity: String,
    session_extension: Option<String>,
) -> Result<DomainRequest, InferenceError> {
    let mut config = request.config.clone();
    config.model = route.model.clone();
    let mut request = DomainRequest {
        session_identity,
        messages: std::mem::take(&mut request.messages),
        tools,
        config,
        session_extension,
    };
    normalize(&mut request)?;
    Ok(request)
}

async fn supervise_inference(mut context: InferenceContext) {
    let result = std::panic::AssertUnwindSafe(async {
        let deadline = context.deadline;
        if context.request.cancel.is_cancelled() || context.gate.lock().unwrap_or_else(|error| error.into_inner()).closed {
            return Ok(frozen_response(&context.gate));
        }
        if context.reply.as_ref().is_some_and(|reply| reply.is_closed()) { return Err(error(Kind::ReplyClosed, "inference reply receiver closed")); }
        if tokio::time::Instant::now() >= deadline { return Err(error(Kind::Timeout, "inference preparation exhausted deadline")); }
        if let Some(file)=context.model_config.take(){
            let routes=file.load().await?;
            if context.request.cancel.is_cancelled() || context.gate.lock().unwrap_or_else(|error|error.into_inner()).closed{return Ok(frozen_response(&context.gate));}
            if tokio::time::Instant::now()>=deadline{return Err(error(Kind::Timeout,"model configuration read exhausted inference deadline"));}
            let route=routes.get(&context.request.config.model).ok_or_else(||error(Kind::ModelRouteMissing,"model route not found"))?;
            context.http_request=Some(build_request(prepare_domain(&mut context.request,route,std::mem::take(&mut context.tools),std::mem::take(&mut context.session_identity),context.session_extension.take())?,route)?);
            context.session_source=Some(SessionSource::from_route(route));
        }
        let request = context.http_request.take().expect("inference HTTP request prepared before launch");
        let upstream = CancellationToken::new();
        let (sender, receiver) = mpsc::channel(FRAGMENT_CAPACITY);
        let provider = read_provider_with_diagnostics(context.client.clone(), request, upstream.clone(), sender,
            (Duration::from_secs(180), Duration::from_secs(60)),
            ProviderDiagnosticSink {
                storage: context.delivery.diagnostic_storage.clone(),
                context: json!({"agent":context.delivery.agent,"request_id":context.request.id,"turn":context.request.turn,"instance":context.agent_instance}),
            });
        #[cfg(test)]
        let cleanup_gate = context.cleanup_gate.clone();
        let (completed, mut completion) = tokio::sync::oneshot::channel();
        let mut worker = tokio::spawn(async move {
            let result = provider.await;
            let _ = completed.send(result.clone());
            #[cfg(test)]
            if let Some((entered, release)) = cleanup_gate {
                entered.notify_one();
                release.notified().await;
            }
            result
        });
        let received = {
            let stream = receive_stream(context.gate.clone(), context.request.cancel.clone(), &mut context.delivery, receiver);
            tokio::pin!(stream);
            tokio::select! {
                biased;
                () = context.request.cancel.cancelled() => Err(error(Kind::Cancelled, "inference cancelled")),
                () = context.reply.as_mut().expect("inference reply remains pending").closed() => Err(error(Kind::ReplyClosed, "inference reply receiver closed")),
                () = tokio::time::sleep_until(deadline) => Err(error(Kind::Timeout, "inference execution deadline exceeded")),
                result = &mut stream => result,
            }
        };
        context.gate.lock().unwrap_or_else(|error| error.into_inner()).close();
        upstream.cancel();
        // Failure delivery must not depend on cleanup. The supervisor remains the
        // active handle until the real worker joins, preventing overlapping work.
        let known_failure = received.as_ref().err().cloned().or_else(|| {
            completion.try_recv().ok().and_then(Result::err)
        });
        if let Some(failure) = known_failure.filter(|failure| failure.kind != Kind::Cancelled) {
            finish_inference(&mut context, Err(failure));
        }
        let joined = tokio::time::timeout(Duration::from_secs(3), &mut worker).await;
        let provider = match joined {
            Ok(result) => result.map_err(|_| error(Kind::TaskPanicked, "inference HTTP worker panicked"))?,
            Err(_) => {
                let failure = error(Kind::CleanupFailed, "inference HTTP worker cleanup exceeded budget");
                if context.reply.is_some() {
                    finish_inference(&mut context, Err(failure.clone()));
                } else {
                    tracing::warn!(reason=%failure,"inference cleanup exceeded budget after terminal response");
                }
                let _ = worker.await;
                return Err(failure);
            }
        };
        if received.as_ref().is_err_and(|failure| failure.kind == Kind::Cancelled) || context.request.cancel.is_cancelled() {
            if let Err(failure) = &provider { if failure.kind == Kind::CleanupFailed { return Err(failure.clone()); } }
            return Ok(frozen_response(&context.gate));
        }
        received?;
        provider?;
        let accepted = std::mem::take(&mut context.gate.lock().unwrap_or_else(|error| error.into_inner()).accumulator);
        accepted.response()
    }).catch_unwind().await.unwrap_or_else(|_| Err(error(Kind::CleanupFailed, "inference supervisor panicked before cleanup confirmation")));
    let result = match result {
        Ok(response) => {
            if let Some(value) = response.session_extension.clone() {
                match commit_session_extension(&context, value).await {
                    Ok(()) => Ok(response),
                    Err(failure) => Err(failure),
                }
            } else {
                Ok(response)
            }
        }
        Err(failure) => Err(failure),
    };
    finish_inference(&mut context, result);
}

async fn commit_session_extension(
    context: &InferenceContext,
    value: String,
) -> Result<(), InferenceError> {
    let value = context
        .session_source
        .as_ref()
        .ok_or_else(|| error(Kind::InvalidRequest, "inference session source missing"))?
        .wrap(value);
    let agent = context.request.agent;
    let instance = context.agent_instance.clone();
    let request_id = context.request.id.clone();
    let cancel = context.request.cancel.clone();
    let source = context.delivery.source_alive.clone();
    let (reply, result) = Reply::channel();
    let sender = context
        .world
        .upgrade()
        .ok_or_else(|| error(Kind::Cancelled, "inference runtime retired"))?;
    sender.send_event(InferenceSessionCommit {
        agent,
        instance,
        request_id,
        cancel,
        source,
        value,
        reply,
    });
    result
        .await
        .map_err(|_| error(Kind::CleanupFailed, "session extension commit reply closed"))?
}

pub(crate) fn handle_session_commit(world: &mut World, commit: InferenceSessionCommit) {
    let InferenceSessionCommit {
        agent,
        instance,
        request_id,
        cancel,
        source,
        value,
        reply,
    } = commit;
    let current = !cancel.is_cancelled()
        && source.load(std::sync::atomic::Ordering::Acquire)
        && world
            .get_component::<Agent>(agent)
            .is_some_and(|component| {
                component.instance() == instance && component.state() != AgentState::Closing
            })
        && world
            .get_component::<ActiveInference>(agent)
            .and_then(|active| active.current.as_ref())
            .is_some_and(|handle| {
                handle.request_id == request_id
                    && Arc::ptr_eq(&handle.source_lease(), &source)
                    && !handle.cancel.is_cancelled()
            });
    let outcome = if current {
        world
            .agent_set_session_extension(agent, &instance, Some(value))
            .map_err(|failure| error(Kind::InvalidRequest, failure.to_string()))
    } else {
        Err(error(Kind::Cancelled, "stale inference session extension"))
    };
    let _ = reply.send(outcome);
}

fn finish_inference(
    context: &mut InferenceContext,
    result: Result<InferenceResponse, InferenceError>,
) {
    context
        .gate
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .close();
    if let Some(reply) = context.reply.take() {
        if let Ok(response) = &result {
            push_full(&mut context.delivery, response);
        }
        let _ = reply.send(result);
    }
}

// ActiveInference may outlive the supervisor. Its cancellation callback must
// not pin the last response (or a failed request's partial output) until restart.
fn stream_stopper(gate: &Arc<Mutex<StreamGate>>) -> Arc<dyn Fn() + Send + Sync> {
    let weak = Arc::downgrade(gate);
    Arc::new(move || {
        if let Some(gate) = weak.upgrade() {
            gate.lock()
                .unwrap_or_else(|error| error.into_inner())
                .close();
        }
    })
}

fn frozen_response(gate: &Arc<Mutex<StreamGate>>) -> InferenceResponse {
    let mut gate = gate.lock().unwrap_or_else(|error| error.into_inner());
    gate.close();
    let accepted = std::mem::take(&mut gate.accumulator);
    drop(gate);
    InferenceResponse {
        content: (!accepted.content.is_empty()).then_some(accepted.content),
        reasoning: (!accepted.reasoning.is_empty()).then_some(accepted.reasoning),
        tool_calls: vec![],
        usage: None,
        stop_reason: InferenceStopReason::Completed,
        extension: None,
        session_extension: None,
    }
}

async fn receive_stream(
    gate: Arc<Mutex<StreamGate>>,
    cancel: CancellationToken,
    delivery: &mut StreamDelivery,
    mut receiver: mpsc::Receiver<ProviderFragment>,
) -> Result<(), InferenceError> {
    loop {
        let fragment = tokio::select! {
            biased;
            () = cancel.cancelled() => { gate.lock().unwrap_or_else(|error| error.into_inner()).close(); receiver.close(); return Err(error(Kind::Cancelled, "inference cancelled")); },
            fragment = receiver.recv() => fragment,
        };
        let Some(fragment) = fragment else {
            return Ok(());
        };
        let snapshot = {
            let mut gate = gate.lock().unwrap_or_else(|error| error.into_inner());
            if gate.closed || cancel.is_cancelled() {
                gate.close();
                receiver.close();
                return Err(error(Kind::Cancelled, "inference stream frozen"));
            }
            let delta = gate.accumulator.accept(fragment)?;
            delta.filter(|(_, text)| !text.is_empty()).map(|_| {
                gate.sequence += 1;
                StreamTextSnapshot {
                    sequence: gate.sequence,
                    content: gate.accumulator.content.clone(),
                    reasoning: gate.accumulator.reasoning.clone(),
                }
            })
        };
        if let Some(snapshot) = snapshot {
            push_stream(delivery, snapshot);
        }
    }
}

#[cfg(test)]
async fn read_provider(
    client: reqwest::Client,
    request: ProviderHttpRequest,
    cancel: CancellationToken,
    sender: mpsc::Sender<ProviderFragment>,
) -> Result<(), InferenceError> {
    read_provider_with_timeouts(
        client,
        request,
        cancel,
        sender,
        (Duration::from_secs(180), Duration::from_secs(60)),
    )
    .await
}

#[cfg(test)]
async fn read_provider_with_timeouts(
    client: reqwest::Client,
    request: ProviderHttpRequest,
    cancel: CancellationToken,
    sender: mpsc::Sender<ProviderFragment>,
    deadlines: (Duration, Duration),
) -> Result<(), InferenceError> {
    read_provider_with_diagnostics(
        client,
        request,
        cancel,
        sender,
        deadlines,
        ProviderDiagnosticSink::default(),
    )
    .await
}

#[derive(Default)]
struct ProviderDiagnosticSink {
    storage: Option<storage_core::AgentStorage>,
    context: serde_json::Value,
}

async fn report_provider_diagnostics(
    diagnostics: &SharedDecoderDiagnostics,
    finished: bool,
    secrets: &[String],
    sink: &ProviderDiagnosticSink,
) -> Result<(), InferenceError> {
    let messages = diagnostics
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .drain(finished);
    let mut failed = false;
    for message in messages {
        let message = safe_error_field(&message, secrets, 4096);
        if let Some(storage) = sink.storage.clone() {
            let record = storage_core::AgentLogRecord {
                created_at_ms: None,
                level: storage_core::AgentLogLevel::Warn,
                source: storage_core::AgentLogSource::Host,
                stage: "inference.decode".into(),
                message: message.clone(),
                details_json: None,
                context_json: Some(sink.context.clone()),
                origin: None,
                raw_error: None,
                traceback: None,
            };
            // The HTTP worker owns and awaits this write even if its consumer cancels.
            let written = tokio::task::spawn_blocking(move || {
                storage_core::append_agent_log(&storage, record)
            })
            .await;
            if !matches!(written, Ok(Ok(_))) {
                failed = true;
                tracing::error!(message=%message, "Agent provider compatibility report persistence failed");
            }
        } else {
            tracing::warn!(message=%message, "provider compatibility report");
        }
    }
    if failed {
        Err(error(Kind::CleanupFailed, "provider compatibility reports could not be persisted or joined; reports emitted to tracing"))
    } else {
        Ok(())
    }
}

async fn read_provider_with_diagnostics(
    client: reqwest::Client,
    request: ProviderHttpRequest,
    cancel: CancellationToken,
    sender: mpsc::Sender<ProviderFragment>,
    deadlines: (Duration, Duration),
    diagnostic_sink: ProviderDiagnosticSink,
) -> Result<(), InferenceError> {
    let secrets = provider_error_secrets(&request.headers);
    let mut outbound = reqwest::Request::new(request.method, request.url);
    *outbound.headers_mut() = request.headers;
    *outbound.body_mut() = Some(reqwest::Body::from(request.body));
    let response = tokio::select! {
        biased;
        () = cancel.cancelled() => return Err(error(Kind::Cancelled, "upstream cancelled")),
        result = tokio::time::timeout(deadlines.0, client.execute(outbound)) =>
            result.map_err(|_| error(Kind::Timeout, "provider response headers timed out"))?
                .map_err(http_request_error)?,
    };
    if !response.status().is_success() {
        return Err(read_provider_status_error(response, &cancel, deadlines.1, &secrets).await);
    }
    let mut decoder = request.decoder;
    let diagnostics = decoder.diagnostics();
    let result = async {
        let mut body = response.bytes_stream();
        loop {
            let chunk = tokio::select! { biased; () = cancel.cancelled() => return Err(error(Kind::Cancelled, "upstream cancelled")), chunk = tokio::time::timeout(deadlines.1, body.next()) => chunk.map_err(|_| error(Kind::Timeout, "provider stream idle timeout"))? };
            let Some(chunk) = chunk else { break; };
            let chunk = chunk.map_err(|failure| {
                if failure.is_timeout() { error(Kind::Timeout, "provider stream idle timeout") }
                else { error(Kind::ResponseIncomplete, "provider stream disconnected") }
            })?;
            let decoded = decoder.push(&chunk).map_err(|failure| safe_stream_error(failure, &secrets));
            // Drain before propagating an error: earlier unknown events in the
            // same HTTP chunk must still be reported.
            let reported = report_provider_diagnostics(&diagnostics, false, &secrets, &diagnostic_sink).await;
            if let Err(report) = reported {
                return Err(match decoded {
                    Err(primary) => error(Kind::CleanupFailed, format!("{}; original inference failure: {}", report.message, primary)),
                    Ok(_) => report,
                });
            }
            for fragment in decoded? {
                tokio::select! { biased; () = cancel.cancelled() => return Err(error(Kind::Cancelled, "upstream cancelled")), result = sender.send(fragment) => if result.is_err() { return Err(error(Kind::Cancelled, "fragment receiver closed")); } }
            }
        }
        for fragment in decoder.finish().map_err(|failure| safe_stream_error(failure, &secrets))? {
            tokio::select! { biased; () = cancel.cancelled() => return Err(error(Kind::Cancelled, "upstream cancelled")), result = sender.send(fragment) => if result.is_err() { return Err(error(Kind::Cancelled, "fragment receiver closed")); } }
        }
        Ok(())
    }.await;
    let reported =
        report_provider_diagnostics(&diagnostics, true, &secrets, &diagnostic_sink).await;
    match (result, reported) {
        (Err(primary), Err(report)) => Err(error(
            Kind::CleanupFailed,
            format!(
                "{}; original inference failure: {}",
                report.message, primary
            ),
        )),
        (Err(primary), Ok(())) => Err(primary),
        (Ok(()), reported) => reported,
    }
}

const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;
const MAX_STATUS_ERROR_BYTES: usize = 4096;

fn provider_error_secrets(headers: &reqwest::header::HeaderMap) -> Vec<String> {
    let mut secrets = Vec::new();
    for name in [
        "authorization",
        "x-api-key",
        "api-key",
        "x-goog-api-key",
        "x-amz-security-token",
    ] {
        for value in headers.get_all(name) {
            if let Ok(value) = value.to_str() {
                if !value.is_empty() {
                    secrets.push(value.to_owned());
                    if name == "authorization" {
                        if let Some((_, credential)) = value.split_once(char::is_whitespace) {
                            if !credential.trim().is_empty() {
                                secrets.push(credential.trim().to_owned());
                            }
                            for field in credential.split(',') {
                                if let Some(identity) = field.trim().strip_prefix("Credential=") {
                                    if let Some(access_key) =
                                        identity.split('/').next().filter(|key| !key.is_empty())
                                    {
                                        secrets.push(access_key.to_owned());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    secrets.dedup();
    secrets
}

fn safe_stream_error(mut failure: InferenceError, secrets: &[String]) -> InferenceError {
    failure.message = safe_error_field(&failure.message, secrets, MAX_STATUS_ERROR_BYTES);
    failure.details = failure.details.and_then(|details| {
        let mut safe = serde_json::Map::new();
        if failure.kind == Kind::ProviderError {
            safe.insert(
                "retryable".into(),
                json!(details["retryable"].as_bool().unwrap_or(false)),
            );
        }
        for (name, limit) in [
            ("provider_code", 48),
            ("provider_type", 48),
            ("request_id", 96),
        ] {
            if let Some(value) = details.get(name).and_then(serde_json::Value::as_str) {
                let value = safe_error_field(value, secrets, limit);
                if !value.is_empty() {
                    safe.insert(name.into(), json!(value));
                }
            }
        }
        (!safe.is_empty()).then_some(serde_json::Value::Object(safe))
    });
    failure
}

fn safe_error_field(value: &str, secrets: &[String], limit: usize) -> String {
    // Redact before truncation so a credential crossing the budget is never exposed.
    let mut value = value.to_owned();
    for secret in secrets {
        value = value.replace(secret, "[REDACTED]");
    }
    let mut safe = String::new();
    for word in value.split_whitespace() {
        if !safe.is_empty() {
            safe.push(' ');
        }
        let lower = word.to_ascii_lowercase();
        if lower.contains("http://") || lower.contains("https://") {
            safe.push_str("[URL REDACTED]");
        } else {
            safe.extend(word.chars().filter(|ch| !ch.is_control()));
        }
    }
    if safe.chars().count() > limit {
        safe = safe.chars().take(limit.saturating_sub(1)).collect();
        safe.push('…');
    }
    safe
}

async fn read_provider_status_error(
    response: reqwest::Response,
    cancel: &CancellationToken,
    read_deadline: Duration,
    secrets: &[String],
) -> InferenceError {
    let status = response.status();
    let headers = response.headers().clone();
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    let read = async {
        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(_) => return Some("error body disconnected"),
            };
            let remaining = MAX_ERROR_BODY_BYTES - body.len();
            body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
            if body.len() == MAX_ERROR_BODY_BYTES {
                return Some("error body truncated");
            }
        }
        None
    };
    // Use the existing read budget for the entire error read, including trickles.
    let diagnostic = tokio::select! {
        biased;
        () = cancel.cancelled() => return error(Kind::Cancelled, "upstream cancelled"),
        result = tokio::time::timeout(read_deadline, read) => match result {
            Ok(diagnostic) => diagnostic,
            Err(_) => Some("error body read timed out"),
        },
    };
    format_provider_status_error(status, &headers, &body, diagnostic, secrets)
}

fn format_provider_status_error(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
    diagnostic: Option<&str>,
    secrets: &[String],
) -> InferenceError {
    let mut output = format!(
        "HTTP {} {}",
        status.as_u16(),
        status.canonical_reason().unwrap_or("Unknown Status")
    );
    let parsed = serde_json::from_slice::<serde_json::Value>(body).ok();
    let upstream = parsed.as_ref().and_then(|value| value.get("error"));
    let field = |name: &str| {
        upstream
            .and_then(|value| value.get(name))
            .and_then(|value| match value {
                serde_json::Value::String(value) => Some(value.clone()),
                serde_json::Value::Number(value) => Some(value.to_string()),
                _ => None,
            })
    };
    let request_id = field("request_id")
        .or_else(|| {
            parsed
                .as_ref()?
                .get("request_id")?
                .as_str()
                .map(str::to_owned)
        })
        .or_else(|| {
            ["x-request-id", "request-id"].into_iter().find_map(|name| {
                headers
                    .get(name)?
                    .to_str()
                    .ok()
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned)
            })
        });
    let provider_type = field("type");
    let provider_code = field("code");
    let is_body_too_large = status == reqwest::StatusCode::PAYLOAD_TOO_LARGE
        || [&provider_type, &provider_code]
            .into_iter()
            .flatten()
            .any(|value| {
                matches!(
                    value.as_str(),
                    "payload_too_large_error"
                        | "payload_too_large"
                        | "request_too_large"
                        | "request_body_too_large"
                )
            });
    let message = field("message").or_else(|| upstream?.as_str().map(str::to_owned));
    let request_id = request_id.or_else(|| {
        let message = message.as_deref()?;
        let (_, tail) = message.split_once("(request_id:")?;
        let (id, _) = tail.split_once(')')?;
        (!id.trim().is_empty()).then(|| id.trim().to_owned())
    });
    let content_type = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let text = String::from_utf8_lossy(body);
    let looks_structured = matches!(text.trim_start().chars().next(), Some('{' | '[' | '<'));
    let message = message.or_else(|| {
        (parsed.is_none()
            && !body.is_empty()
            && !looks_structured
            && (content_type.is_empty() || content_type.starts_with("text/plain")))
        .then(|| safe_error_field(&text, secrets, 512))
    });
    // Reserve most of the budget for request correlation and message detail.
    for (name, value, limit) in [
        ("type", field("type"), 48),
        ("code", field("code"), 48),
        ("request_id", request_id.clone(), 96),
    ] {
        if let Some(value) = value {
            let value = safe_error_field(&value, secrets, limit);
            if !value.is_empty() {
                output.push_str(&format!("; {name}={value}"));
            }
        }
    }
    let detail = message.unwrap_or_else(|| {
        if body.is_empty() {
            "empty error response".to_owned()
        } else {
            "non-JSON error response".to_owned()
        }
    });
    let suffix = diagnostic
        .map(|value| format!("; {value}"))
        .unwrap_or_default();
    let media_type = content_type.split(';').next().unwrap_or("");
    let suffix = if parsed.is_none() && looks_structured && !media_type.is_empty() {
        format!(
            "; content_type={}{}",
            safe_error_field(media_type, secrets, 48),
            suffix
        )
    } else {
        suffix
    };
    let budget = MAX_STATUS_ERROR_BYTES.saturating_sub(output.len() + 10 + suffix.len());
    let mut detail = safe_error_field(&detail, secrets, MAX_STATUS_ERROR_BYTES);
    if detail.len() > budget {
        let mut end = budget.saturating_sub('…'.len_utf8());
        while !detail.is_char_boundary(end) {
            end -= 1;
        }
        detail.truncate(end);
        detail.push('…');
    }
    output.push_str("; message=");
    output.push_str(&detail);
    output.push_str(&suffix);
    let mut failure = error(
        if is_body_too_large {
            Kind::RequestBodyTooLarge
        } else {
            Kind::ResponseStatus
        },
        output,
    );
    let mut details = json!({"http_status": status.as_u16()});
    if !is_body_too_large {
        details["retryable"] = json!(matches!(
            status.as_u16(),
            408 | 425 | 429 | 500 | 502 | 503 | 504
        ));
    }
    for (name, value, limit) in [
        ("request_id", request_id, 96),
        ("provider_type", provider_type, 48),
        ("provider_code", provider_code, 48),
    ] {
        if let Some(value) = value {
            let value = safe_error_field(&value, secrets, limit);
            if !value.is_empty() {
                details[name] = json!(value);
            }
        }
    }
    failure.details = Some(details);
    failure
}

struct StreamTextSnapshot {
    sequence: u64,
    content: String,
    reasoning: String,
}
fn push_stream(delivery: &mut StreamDelivery, snapshot: StreamTextSnapshot) {
    #[derive(serde::Serialize)]
    struct Chunk<'a> {
        address: &'a str,
        content: &'a str,
        generation: &'a str,
        reasoning: &'a str,
        sequence: u64,
        tag: Option<&'a serde_json::Value>,
        turn: Option<&'a str>,
        r#type: &'static str,
    }
    push_frame(
        delivery,
        &Chunk {
            address: &delivery.agent,
            content: &snapshot.content,
            generation: &delivery.id,
            reasoning: &snapshot.reasoning,
            sequence: snapshot.sequence,
            tag: delivery.tag.as_ref(),
            turn: delivery.turn.as_deref(),
            r#type: "agent.message.chunk.sync",
        },
    );
}

fn push_full(delivery: &mut StreamDelivery, response: &InferenceResponse) {
    #[derive(serde::Serialize)]
    struct Call<'a> {
        arguments: String,
        id: &'a str,
        tool_name: &'a str,
    }
    #[derive(serde::Serialize)]
    struct Assistant<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        extension: Option<&'a serde_json::Map<String, serde_json::Value>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reasoning: Option<&'a str>,
        request_id: &'a str,
        stop_reason: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        tag: Option<&'a serde_json::Value>,
        tool_calls: Vec<Call<'a>>,
        r#type: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        usage: Option<&'a inference_core::InferenceUsage>,
    }
    #[derive(serde::Serialize)]
    struct Full<'a> {
        address: &'a str,
        generation: &'a str,
        message: Assistant<'a>,
        tag: Option<&'a serde_json::Value>,
        turn: Option<&'a str>,
        r#type: &'static str,
    }
    let message = Assistant {
        content: response.content.as_deref(),
        extension: response.extension.as_ref(),
        reasoning: response.reasoning.as_deref(),
        request_id: &delivery.id,
        stop_reason: response.stop_reason.as_str(),
        tag: delivery.tag.as_ref(),
        tool_calls: response
            .tool_calls
            .iter()
            .map(|call| Call {
                arguments: call.arguments.to_string(),
                id: &call.id,
                tool_name: &call.name,
            })
            .collect(),
        r#type: "assistant",
        usage: response.usage.as_ref(),
    };
    push_frame(
        delivery,
        &Full {
            address: &delivery.agent,
            generation: &delivery.id,
            message,
            tag: delivery.tag.as_ref(),
            turn: delivery.turn.as_deref(),
            r#type: "agent.message.full.sync",
        },
    );
}

fn push_frame(delivery: &StreamDelivery, frame: &impl serde::Serialize) {
    if let Ok(encoded) = serde_json::to_string(frame) {
        delivery.clients.send_scoped(
            &[client_core::ClientSelector::Type("webui".into())],
            Arc::new(ClientFrame::Text(encoded)),
            delivery.source_alive.clone(),
        );
    }
}

#[cfg(test)]
#[path = "../tests/internal/stream.rs"]
mod tests;

fn http_request_error(failure: reqwest::Error) -> InferenceError {
    if failure.is_timeout() {
        return error(
            Kind::Timeout,
            "provider did not respond before the HTTP deadline",
        );
    }
    let mut source = std::error::Error::source(&failure);
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            let description = match io.kind() {
                std::io::ErrorKind::ConnectionRefused => "provider connection refused",
                std::io::ErrorKind::ConnectionReset => "provider connection reset",
                std::io::ErrorKind::ConnectionAborted => "provider connection aborted",
                std::io::ErrorKind::TimedOut => "provider connection timed out",
                _ => "provider connection failed",
            };
            return error(Kind::RequestFailed, description);
        }
        source = cause.source();
    }
    error(Kind::RequestFailed, "inference HTTP request failed")
}

pub(crate) fn model_config_file(path: std::path::PathBuf) -> inference_core::ModelConfigFile {
    let read_path = path.clone();
    let load_path = path.clone();
    let write_path = path.clone();
    let gate = Arc::new(tokio::sync::Mutex::new(()));
    inference_core::ModelConfigFile::new(
        path,
        move || {
            let path = read_path.clone();
            Box::pin(async move {
                tokio::task::spawn_blocking(move || read_model_config(&path))
                    .await
                    .map_err(|_| error(Kind::CleanupFailed, "model configuration reader failed"))?
            })
        },
        move || {
            let path = load_path.clone();
            Box::pin(async move {
                tokio::task::spawn_blocking(move || load_model_routes(&path))
                    .await
                    .map_err(|_| error(Kind::CleanupFailed, "model route reader failed"))?
            })
        },
        move |source| {
            let path = write_path.clone();
            let gate = gate.clone();
            Box::pin(async move {
                let permit = gate.lock_owned().await;
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    if source.len() > MAX_CONFIG_BYTES {
                        return Err(error(
                            Kind::InvalidModelRoute,
                            "model route configuration exceeds budget",
                        ));
                    }
                    parse_model_routes(&source)?;
                    let parent = path.parent().ok_or_else(|| {
                        error(
                            Kind::InvalidModelRoute,
                            "model configuration parent missing",
                        )
                    })?;
                    let permissions = std::fs::metadata(&path)
                        .map_err(|_| {
                            error(
                                Kind::InvalidModelRoute,
                                "model configuration metadata unavailable",
                            )
                        })?
                        .permissions();
                    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|_| {
                        error(
                            Kind::InvalidModelRoute,
                            "model configuration temporary file could not be created",
                        )
                    })?;
                    temporary
                        .as_file()
                        .set_permissions(permissions)
                        .map_err(|_| {
                            error(
                                Kind::InvalidModelRoute,
                                "model configuration permissions could not be preserved",
                            )
                        })?;
                    use std::io::Write;
                    temporary
                        .write_all(source.as_bytes())
                        .and_then(|_| temporary.as_file().sync_all())
                        .map_err(|_| {
                            error(
                                Kind::InvalidModelRoute,
                                "model configuration could not be written",
                            )
                        })?;
                    let published = temporary.persist(&path).map_err(|_| {
                        error(
                            Kind::InvalidModelRoute,
                            "model configuration could not be replaced",
                        )
                    })?;
                    #[cfg(windows)]
                    published.sync_all().map_err(|_| {
                        error(Kind::CleanupFailed, "model configuration file commit failed")
                    })?;
                    drop(published);
                    #[cfg(not(windows))]
                    std::fs::File::open(parent)
                        .and_then(|directory| directory.sync_all())
                        .map_err(|_| {
                            error(
                                Kind::CleanupFailed,
                                "model configuration directory commit failed",
                            )
                        })?;
                    Ok(())
                })
                .await
                .map_err(|_| error(Kind::CleanupFailed, "model configuration writer failed"))?
            })
        },
    )
}
