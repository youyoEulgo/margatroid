use crate::MclImportConfig;
use crate::types::*;
use address::{Address, ParsedAddress, resolve_file};
use agent_core::{Agent, AgentState, WorldAgentExt};
use app_runtime_plugin::WorldEventExt;
use async_runtime_plugin::{AsyncRuntimeHandle, Reply};
use core_plugin::{Entity, World};
use futures_util::FutureExt;
use inference_core::{
    ActiveInference, AgentInferenceConfig, InferenceMessage, InferenceRequest, InferenceResponse,
    InferenceToolCall,
};
use lua_runtime_core::DriverLuaVm;
use margatroid_message::{AgentMessage, Media, Message, TokenUsage, ToolCall};
use mcl_core::*;
use prompt_resource_core::{ImportPrompt, PromptReadLimits, PromptRole, Prompts, read_prompt};
use sandbox_resource_core::{ImportSandbox, Sandboxes, WorldSandboxResourceExt};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use storage_core::{
    StorageError, StorageErrorKind, StorageOperation, StorageRequest, StorageValue,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tool_core::ToolExecuteRequest;
use tool_resource_core::{ImportTool, Tools};

fn error(kind: MclErrorKind, message: impl Into<String>) -> MclError {
    MclError::new(kind, message)
}

pub(crate) fn respond(request: &MclCommand, result: Result<MclValue, MclError>) {
    if let Some(sender) = lock(&request.reply).take() {
        let result = result.unwrap_or_else(|failed| {
            MclValue::Error(json!({
                "type": "error",
                "message": failed.to_string(),
                "request_id": request.id,
            }))
        });
        let _ = sender.send(Ok(result));
    }
}

fn validate_source(
    world: &World,
    request: &MclCommand,
) -> Result<Option<CancellationToken>, MclError> {
    validate_identity(world,request.target,&request.source)
}
pub(crate) fn validate_identity(
    world: &World, target: Entity, source: &MclSource,
) -> Result<Option<CancellationToken>, MclError> {
    let agent = world
        .get_component::<Agent>(target)
        .ok_or_else(|| error(MclErrorKind::TargetMissing, "MCL target Agent is missing"))?;
    if !matches!(agent.state(), AgentState::Starting | AgentState::Running) {
        return Err(error(
            MclErrorKind::Closed,
            "Agent is not accepting commands",
        ));
    }
    let (source, source_address, source_instance) = match source {
        MclSource::Entity {
            entity,
            address,
            instance,
        } => (*entity, address, instance),
        MclSource::External { identity, cancel } => {
            if identity.trim().is_empty()
                || identity.len() > 512
                || identity.chars().any(char::is_control)
            {
                return Err(error(
                    MclErrorKind::SourceInvalid,
                    "external MCL source identity is invalid",
                ));
            }
            if cancel.is_cancelled() {
                return Err(error(
                    MclErrorKind::SourceInvalid,
                    "external MCL source is closed",
                ));
            }
            return Ok(Some(cancel.clone()));
        }
    };
    if !world.is_alive(source) {
        return Err(error(MclErrorKind::SourceInvalid, "MCL source is missing"));
    }
    if !world
        .get_component::<Address>(source)
        .is_some_and(|address| address.as_str() == source_address)
    {
        return Err(error(
            MclErrorKind::SourceInvalid,
            "MCL source address does not match its caller",
        ));
    }
    if let Some(instance) = source_instance {
        if instance.starts_with("task-instance:") {
            let tasks = world
                .get_component::<tool_core::ToolTasks>(source)
                .ok_or_else(|| error(MclErrorKind::SourceInvalid, "source tasks missing"))?;
            let handle = tasks
                .list()
                .into_iter()
                .map(|(_, handle)| handle)
                .find(|handle| handle.execution_id() == instance)
                .ok_or_else(|| error(MclErrorKind::SourceInvalid, "source execution is stale"))?;
            if handle.cancel_token().is_cancelled() || handle.is_cleanup_complete() {
                return Err(error(MclErrorKind::SourceInvalid, "source task closed"));
            }
            return Ok(Some(handle.cancel_token()));
        }
        let vm = world
            .get_component::<DriverLuaVm>(source)
            .ok_or_else(|| error(MclErrorKind::SourceInvalid, "Driver source VM is missing"))?;
        if vm.instance.owner != source || vm.instance.start_id != *instance {
            return Err(error(
                MclErrorKind::SourceInvalid,
                "Driver source instance is stale",
            ));
        }
        return Ok(Some(vm.cancel.clone()));
    }
    Ok(None)
}

pub(crate) fn handle_command(world: &mut World, mut request: MclCommand) {
    let Some(sender) = lock(&request.reply).take() else {
        return;
    };
    request.reply = Arc::new(Mutex::new(Some(sender)));
    let accepted = (|| {
        validate_source(world, &request)?;
        if request.id.trim().is_empty() {
            return Err(error(MclErrorKind::ParseFailed, "MCL request id is empty"));
        }
        if request.cancel.is_cancelled() {
            return Err(error(MclErrorKind::Cancelled, "MCL request was cancelled"));
        }
        let queue = world
            .get_component::<Agent>(request.target)
            .unwrap()
            .operations();
        queue.admit(&request.id, &request.reply).map_err(|failure| {
            if failure.kind == agent_core::AgentErrorKind::InvalidRequest {
                error(MclErrorKind::ParseFailed, "duplicate MCL request id")
            } else {
                error(MclErrorKind::Closed, "Agent queue is closed")
            }
        })
    })();
    let permit = match accepted {
        Ok(permit) => permit,
        Err(error) => return respond(&request, Err(error)),
    };
    let target = request.target;
    if !world.contains_component::<PendingCommands>(target) {
        world.insert_component(target, PendingCommands::default());
    }
    let operation = parse_instruction(&request.instruction);
    world
        .get_component_mut::<PendingCommands>(target)
        .unwrap()
        .0
        .push_back(PendingCommand {
            request,
            operation,
            permit,
        });
}

pub(crate) fn handle_queue(world: &mut World, target: Entity) {
    let events = world.event_sender();
    loop {
        let Some(queue) = world.get_component_mut::<PendingCommands>(target) else {
            return;
        };
        let Some(head) = queue.0.front_mut() else {
            return;
        };
        let mode = match &head.operation {
            Ok(MclOperation::Effect { name, .. })
                if matches!(name.as_str(), "tool_call" | "inference" | "finish_turn") =>
            {
                agent_core::OperationMode::Concurrent
            }
            _ => agent_core::OperationMode::Serial,
        };
        let wake = events.clone();
        if !head
            .permit
            .try_start(mode, move || wake.send_event(QueueUnlocked(target)))
        {
            return;
        }
        let PendingCommand {
            request,
            operation,
            permit,
        } = queue.0.pop_front().unwrap();
        let cancel = permit.cancel_token();
        let prepared = (|| {
            if cancel.is_cancelled() || request.cancel.is_cancelled() {
                return Err(error(
                    MclErrorKind::Cancelled,
                    "MCL command cancelled before execution",
                ));
            }
            Ok((validate_source(world, &request)?, operation?))
        })();
        let (source_cancel, operation) = match prepared {
            Ok(values) => values,
            Err(failure) => {
                respond(&request, Err(failure));
                permit.finish(None);
                continue;
            }
        };
        let completion = CommandCompletion {
            request: request.clone(),
            permit: Some(permit),
            started: false,
            settled: false,
        };
        let instance = world
            .get_component::<agent_core::Agent>(target)
            .map(|agent| agent.instance().to_owned());
        let storage = match &operation {
            MclOperation::Effect { name, .. }
                if matches!(
                    name.as_str(),
                    "history_append" | "block_snapshot" | "block_snapshots" | "block_restore"
                ) =>
            {
                world
                    .get_component::<storage_core::AgentStorage>(target)
                    .cloned()
            }
            _ => None,
        };
        let context = CommandContext {
            storage,
            source_cancel,
            request,
            operation,
            cancel,
            events: world.event_sender(),
            instance,
            turn: world
                .get_component::<Agent>(target)
                .and_then(|agent| agent.turn().clone()),
            prompts: world
                .get_component::<Prompts>(target)
                .map(|prompts| {
                    prompts
                        .iter()
                        .map(|(alias, path)| (alias.clone(), path.clone()))
                        .collect()
                })
                .unwrap_or_default(),
            imports: world.get_resource::<MclImportConfig>().unwrap().clone(),
            completion,
        };
        if world
            .get_resource::<AsyncRuntimeHandle>()
            .expect("MCL async runtime missing")
            .spawn(execute_command(context))
            .is_err()
        {
            // Rejection drops the unpolled future. Its completion guard has
            // already replied, removed the active entry and released any lock.
            continue;
        }
        // Recheck the queue even after a locking submission: it may already be done.
    }
}

async fn execute_command(mut context: CommandContext) {
    context.completion.started = true;
    let request = context.request.clone();
    let outcome = AssertUnwindSafe(async {
        let operation = execute_operation(&context);
        tokio::pin!(operation);
        let result = tokio::select! {
            biased;
            () = request.cancel.cancelled() => { context.cancel.cancel(); operation.await },
            result = &mut operation => result,
        };
        let audit_turn=match &context.operation{MclOperation::Effect{name,arguments}if matches!(name.as_str(),"inference"|"tool_call")=>explicit_inference_turn(&context,name,arguments)?,_=>context.turn.clone()};
        let audit = storage(&context, StorageOperation::AppendHistory { records: vec![storage_core::HistoryRecord {
            source: Some(request.source.audit_identity().to_owned()),
            turn: audit_turn, kind: "mcl".into(), content: request.instruction.text.clone(),
            payload: json!({"id": request.id, "source_instance": request.source.instance(), "text": request.instruction.text, "arguments": request.instruction.arguments, "succeeded": result.is_ok(), "error": result.as_ref().err()}), created_at_ms: None,
        }] }, CancellationToken::new()).await;
        match audit {
            Ok(_) => result,
            Err(audit) => Err(error(audit.kind, format!(
                "MCL audit persistence failed after execution; side effects may already have occurred; execution outcome: {}; audit error: {audit}",
                match &result {
                    Ok(_) => "succeeded".to_owned(),
                    Err(failed) => format!("failed ({failed})"),
                }
            ))),
        }
    }).catch_unwind().await.unwrap_or_else(|_| Err(error(MclErrorKind::CleanupFailed, "MCL execution panicked; cleanup could not be confirmed")));
    context.completion.finish(outcome);
}

async fn execute_operation(context: &CommandContext) -> Result<MclValue, MclError> {
    if context.cancel.is_cancelled() || context.request.cancel.is_cancelled() {
        return Err(error(MclErrorKind::Cancelled, "MCL command cancelled"));
    }
    match context.operation.clone() {
        MclOperation::Create { name, temporary } => {
            let instance = if temporary {
                Some(context.instance.clone().ok_or_else(|| {
                    error(
                        MclErrorKind::SourceInvalid,
                        "TEMP block requires a current Driver VM",
                    )
                })?)
            } else {
                None
            };
            expect_unit(
                storage(
                    context,
                    StorageOperation::CreateBlock { name, instance },
                    context.cancel.clone(),
                )
                .await?,
            )
        }
        MclOperation::Get(expression) => Ok(MclValue::Array(MessageArray::Message(
            read_expression(context, expression).await?,
        ))),
        MclOperation::Inject { source, target } => {
            let sources = match source {
                MessageParameter::Empty => Vec::new(),
                MessageParameter::Manual(index) => vec![storage_core::MessageSource::Literal(
                    manual_messages(context, index)?,
                )],
                MessageParameter::Expression(expression) => {
                    prepare_sources(context, expression).await?
                }
            };
            expect_unit(
                storage(
                    context,
                    StorageOperation::ReplaceMessages {
                        sources,
                        target: selector(context, target),
                    },
                    context.cancel.clone(),
                )
                .await?,
            )
        }
        MclOperation::Config(operation) => {
            let operation = match operation {
                ConfigOperation::Get => StorageOperation::ReadConfig,
                ConfigOperation::Set { path, value } => StorageOperation::SetConfig { path, value },
                ConfigOperation::Delete { path } => StorageOperation::DeleteConfig { path },
            };
            match storage(context, operation, context.cancel.clone()).await? {
                StorageValue::Config(value) => Ok(MclValue::Config(value)),
                value => expect_unit(value),
            }
        }
        MclOperation::Import {
            kind,
            locator,
            alias,
        } => execute_import(context, kind, locator, alias).await,
        MclOperation::Effect { name, arguments } => execute_effect(context, &name, arguments).await,
    }
}

async fn storage(
    context: &CommandContext,
    operation: StorageOperation,
    cancel: CancellationToken,
) -> Result<StorageValue, MclError> {
    let (sender, receiver) = oneshot::channel();
    context.events.send_event(StorageRequest {
        owner: context.request.target,
        operation,
        cancel,
        reply: Arc::new(Mutex::new(Some(sender))),
    });
    receiver
        .await
        .map_err(|_| {
            error(
                MclErrorKind::CleanupFailed,
                "storage reply was lost before completion",
            )
        })?
        .map_err(storage_error)
}

fn storage_error(error_value: StorageError) -> MclError {
    let kind = match error_value.kind {
        StorageErrorKind::InvalidRange => MclErrorKind::InvalidRange,
        StorageErrorKind::ConfigPathInvalid => MclErrorKind::ConfigPathInvalid,
        StorageErrorKind::ConfigTypeMismatch => MclErrorKind::ConfigTypeMismatch,
        StorageErrorKind::Cancelled => MclErrorKind::Cancelled,
        StorageErrorKind::CommitUnknown => MclErrorKind::CommitUnknown,
        StorageErrorKind::CleanupFailed | StorageErrorKind::WorkerFailed => {
            MclErrorKind::CleanupFailed
        }
        _ => MclErrorKind::StorageFailed,
    };
    error(kind, error_value.to_string())
}

fn expect_unit(value: StorageValue) -> Result<MclValue, MclError> {
    if matches!(value, StorageValue::Unit) {
        Ok(MclValue::Unit)
    } else {
        Err(error(
            MclErrorKind::StorageFailed,
            "unexpected storage result",
        ))
    }
}

fn selector(context: &CommandContext, selector: Selector) -> storage_core::MessageSelector {
    storage_core::MessageSelector {
        block: selector.block,
        instance: context.instance.clone(),
        selection: match selector.range {
            Selection::All => storage_core::MessageSelection::All,
            Selection::Index(index) => storage_core::MessageSelection::Index(index),
            Selection::Range(start, end) => storage_core::MessageSelection::Range(start, end),
        },
    }
}

async fn prepare_sources(
    context: &CommandContext,
    expression: MessageExpression,
) -> Result<Vec<storage_core::MessageSource>, MclError> {
    let mut sources = Vec::new();
    for source in expression.sources {
        match source {
            MessageSource::Selector(value) => sources.push(storage_core::MessageSource::Stored(
                selector(context, value),
            )),
            MessageSource::PromptAlias(alias) => {
                let path = context.prompts.get(&alias).cloned().ok_or_else(|| {
                    error(
                        MclErrorKind::AliasMissing,
                        format!("prompt alias {alias} is not imported"),
                    )
                })?;
                let cancel = context.cancel.clone();
                let prompt = tokio::task::spawn_blocking(move || {
                    if cancel.is_cancelled() {
                        return Err(error(MclErrorKind::Cancelled, "prompt read cancelled"));
                    }
                    read_prompt(&path, &PromptReadLimits::default())
                        .map_err(|failed| error(MclErrorKind::StorageFailed, failed.to_string()))
                })
                .await
                .map_err(|failed| error(MclErrorKind::CleanupFailed, failed.to_string()))??;
                let kind = match prompt.role {
                    PromptRole::System => "system",
                    PromptRole::User => "user",
                    PromptRole::Assistant => "assistant",
                };
                sources.push(storage_core::MessageSource::Literal(vec![
                    json!({"type": kind, "content": prompt.content}),
                ]));
            }
        }
    }
    Ok(sources)
}

async fn read_expression(
    context: &CommandContext,
    expression: MessageExpression,
) -> Result<Vec<Value>, MclError> {
    let sources = prepare_sources(context, expression).await?;
    match storage(
        context,
        StorageOperation::ReadMessageSources { sources },
        context.cancel.clone(),
    )
    .await?
    {
        StorageValue::Messages(messages) => {
            validate_messages(&messages)?;
            Ok(messages)
        }
        _ => Err(error(
            MclErrorKind::StorageFailed,
            "storage did not return messages",
        )),
    }
}

fn manual_messages(context: &CommandContext, index: usize) -> Result<Vec<Value>, MclError> {
    let messages = context
        .request
        .instruction
        .arguments
        .get(index)
        .and_then(Value::as_array)
        .ok_or_else(|| {
            error(
                MclErrorKind::InvalidMessage,
                "message parameter must be a complete message array",
            )
        })?
        .clone();
    validate_messages(&messages)?;
    Ok(messages)
}

async fn effect_messages(
    context: &CommandContext,
    parameter: EffectParameter,
) -> Result<Vec<Value>, MclError> {
    match parameter {
        EffectParameter::Expression(expression) => read_expression(context, expression).await,
        EffectParameter::ToolCalls(_) => Err(error(
            MclErrorKind::InvalidMessage,
            "tool_calls is not a message expression",
        )),
        EffectParameter::Manual(index) => manual_messages(context, index),
    }
}

// Tool execution validates identities and arguments per call in executable_calls.
// Reading and alias failures remain ordinary MCL errors at this stage.
async fn tool_effect_messages(
    context: &CommandContext,
    parameter: EffectParameter,
) -> Result<Vec<Value>, MclError> {
    match parameter {
        EffectParameter::Manual(index) => context
            .request
            .instruction
            .arguments
            .get(index)
            .and_then(Value::as_array)
            .cloned()
            .ok_or_else(|| {
                error(
                    MclErrorKind::InvalidMessage,
                    "message parameter must be a complete message array",
                )
            }),
        EffectParameter::ToolCalls(expression) => {
            let sources = prepare_sources(context, expression).await?;
            let messages = match storage(
                context,
                StorageOperation::ReadMessageSources { sources },
                context.cancel.clone(),
            )
            .await?
            {
                StorageValue::Messages(messages) => messages,
                _ => {
                    return Err(error(
                        MclErrorKind::StorageFailed,
                        "storage returned no messages",
                    ));
                }
            };
            let [message] = messages.as_slice() else {
                return Err(error(
                    MclErrorKind::InvalidMessage,
                    "tool_calls projection requires one message",
                ));
            };
            message
                .get("tool_calls")
                .and_then(Value::as_array)
                .cloned()
                .ok_or_else(|| {
                    error(
                        MclErrorKind::InvalidMessage,
                        "selected message tool_calls missing",
                    )
                })
        }
        EffectParameter::Expression(expression) => {
            let sources = prepare_sources(context, expression).await?;
            match storage(
                context,
                StorageOperation::ReadMessageSources { sources },
                context.cancel.clone(),
            )
            .await?
            {
                StorageValue::Messages(messages) => Ok(messages),
                _ => Err(error(
                    MclErrorKind::StorageFailed,
                    "storage did not return messages",
                )),
            }
        }
    }
}

fn alias_parameter(
    context: &CommandContext,
    parameter: EffectParameter,
) -> Result<Vec<String>, MclError> {
    let EffectParameter::Manual(index) = parameter else {
        return Err(error(
            MclErrorKind::ArgumentMismatch,
            "aliases must be passed as an argument array",
        ));
    };
    let values = context
        .request
        .instruction
        .arguments
        .get(index)
        .and_then(Value::as_array)
        .ok_or_else(|| error(MclErrorKind::ArgumentMismatch, "aliases must be an array"))?;
    let mut unique = BTreeSet::new();
    let mut aliases = Vec::new();
    for value in values {
        let alias = value
            .as_str()
            .filter(|alias| !alias.trim().is_empty())
            .ok_or_else(|| {
                error(
                    MclErrorKind::ArgumentMismatch,
                    "alias must be a nonempty string",
                )
            })?;
        if !unique.insert(alias) {
            return Err(error(
                MclErrorKind::AliasConflict,
                "duplicate alias in effect argument",
            ));
        }
        aliases.push(alias.to_owned());
    }
    Ok(aliases)
}

type PendingTool = (
    InferenceToolCall,
    Option<oneshot::Receiver<Result<tool_core::ToolExecuteResponse, tool_core::ToolError>>>,
    Option<String>,
);

async fn effect_reply<T>(receiver: oneshot::Receiver<Result<T, MclError>>) -> Result<T, MclError> {
    receiver
        .await
        .map_err(|_| error(MclErrorKind::CleanupFailed, "MCL effect reply was lost"))?
}

fn agent_storage(context: &CommandContext) -> Result<storage_core::AgentStorage, MclError> {
    if context.cancel.is_cancelled() || context.request.cancel.is_cancelled() {
        return Err(error(
            MclErrorKind::Cancelled,
            "MCL command cancelled before storage action",
        ));
    }
    if context
        .source_cancel
        .as_ref()
        .is_some_and(CancellationToken::is_cancelled)
    {
        return Err(error(MclErrorKind::SourceInvalid, "MCL source is closed"));
    }
    context
        .storage
        .clone()
        .ok_or_else(|| error(MclErrorKind::StorageFailed, "Agent storage is missing"))
}

#[derive(Clone)]
pub(super) struct CheckImportAlias {
    request: MclCommand,
    cancel: CancellationToken,
    alias: String,
    reply: Reply<Result<(), MclError>>,
}
impl core_plugin::Event for CheckImportAlias {}

impl CheckImportAlias {
    fn apply(self, world: &mut World) -> Result<(), MclError> {
        let Self {
            request,
            cancel,
            alias,
            ..
        } = self;
        check_action(world, &request, &cancel)?;
        if alias_exists(world, request.target, &alias) {
            return Err(error(
                MclErrorKind::AliasConflict,
                "alias is already registered in this Agent",
            ));
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct SetModel {
    request: MclCommand,
    cancel: CancellationToken,
    parameters: inference_core::InferenceParameters,
    reply: Reply<Result<MclValue, MclError>>,
}
impl core_plugin::Event for SetModel {}

impl SetModel {
    fn apply(self, world: &mut World) -> Result<MclValue, MclError> {
        let Self {
            request,
            cancel,
            parameters,
            ..
        } = self;
        check_action(world, &request, &cancel)?;
        let routes = world
            .get_resource::<inference_core::ModelRoutes>()
            .ok_or_else(|| error(MclErrorKind::EffectFailed, "ModelRoutes missing"))?
            .clone();
        routes
            .get(&parameters.model)
            .ok_or_else(|| error(MclErrorKind::EffectFailed, "model route missing"))?;
        if let Some(config) =
            world.get_component_mut::<inference_core::AgentInferenceConfig>(request.target)
        {
            config.set(parameters, &routes);
        } else {
            let binding = world
                .get_resource::<inference_core::ModelObserverFactory>()
                .ok_or_else(|| error(MclErrorKind::EffectFailed, "model binding missing"))?
                .for_owner(request.target);
            let config = inference_core::AgentInferenceConfig::new(parameters, binding);
            config.publish_current(&routes);
            world.insert_component(request.target, config);
        }
        Ok(MclValue::Unit)
    }
}

#[derive(Clone)]
pub(super) struct SelectSandbox {
    request: MclCommand,
    cancel: CancellationToken,
    alias: Option<String>,
    reply: Reply<Result<MclValue, MclError>>,
}
impl core_plugin::Event for SelectSandbox {}

impl SelectSandbox {
    fn apply(self, world: &mut World) -> Result<MclValue, MclError> {
        let Self {
            request,
            cancel,
            alias,
            ..
        } = self;
        check_action(world, &request, &cancel)?;
        if let Some(name) = alias.as_deref() {
            world
                .sandbox_path(request.target, name)
                .map_err(|failed| error(MclErrorKind::AliasMissing, failed.to_string()))?;
        }
        if !world.contains_component::<sandbox_resource_core::Sandboxes>(request.target)
            || !world.contains_component::<sandbox_resource_core::SelectedSandbox>(request.target)
        {
            let (entries_changed, selection_changed) = world
                .get_resource::<sandbox_resource_core::SandboxObserverFactory>()
                .ok_or_else(|| {
                    error(
                        MclErrorKind::EffectFailed,
                        "sandbox observer factory missing",
                    )
                })?
                .for_owner(request.target);
            if !world.contains_component::<sandbox_resource_core::Sandboxes>(request.target) {
                world.insert_component(
                    request.target,
                    sandbox_resource_core::Sandboxes::new(entries_changed),
                );
            }
            if !world.contains_component::<sandbox_resource_core::SelectedSandbox>(request.target) {
                world.insert_component(
                    request.target,
                    sandbox_resource_core::SelectedSandbox::new(None, selection_changed),
                );
            }
        }
        world
            .sandbox_select(request.target, alias)
            .map_err(|failed| error(MclErrorKind::AliasMissing, failed.to_string()))?;
        Ok(MclValue::Unit)
    }
}

#[derive(Clone)]
pub(super) struct StartTurn {
    request: MclCommand,
    cancel: CancellationToken,

    reply: Reply<Result<MclValue, MclError>>,
}
impl core_plugin::Event for StartTurn {}

impl StartTurn {
    fn apply(self, world: &mut World) -> Result<MclValue, MclError> {
        let Self {
            request, cancel, ..
        } = self;
        check_action(world, &request, &cancel)?;
        world
            .agent_start_turn(request.target)
            .map(MclValue::Turn)
            .map_err(|failed| error(MclErrorKind::EffectFailed, failed.to_string()))
    }
}

#[derive(Clone)]
pub(super) struct SignalAgent {
    request: MclCommand,
    cancel: CancellationToken,
    ready: bool,
    reply: Reply<Result<MclValue, MclError>>,
}
impl core_plugin::Event for SignalAgent {}

impl SignalAgent {
    fn apply(self, world: &mut World) -> Result<MclValue, MclError> {
        let Self {
            request,
            cancel,
            ready,
            ..
        } = self;
        check_action(world, &request, &cancel)?;
        if ready {
            world
                .agent_ready(request.target)
                .map_err(|error| self::error(MclErrorKind::EffectFailed, error.to_string()))?;
        } else {
            let slot = world
                .get_component::<agent_core::Agent>(request.target)
                .ok_or_else(|| error(MclErrorKind::TargetMissing, "Agent wait slot missing"))?;
            slot.wake_slot()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .wake()
                .map_err(|e| error(MclErrorKind::EffectFailed, e.to_string()))?;
        }
        Ok(MclValue::Unit)
    }
}

#[derive(Clone)]
pub(super) struct GetTurnInference {
    request: MclCommand,
    cancel: CancellationToken,
    expected: Option<String>,
    reply: Reply<Result<Option<inference_core::InferenceHandle>, MclError>>,
}
impl core_plugin::Event for GetTurnInference {}

impl GetTurnInference {
    fn apply(self, world: &mut World) -> Result<Option<inference_core::InferenceHandle>, MclError> {
        let Self {
            request,
            cancel,
            expected,
            ..
        } = self;
        check_action(world, &request, &cancel)?;
        Ok(world
            .get_component::<ActiveInference>(request.target)
            .and_then(|active| active.current.clone())
            .filter(|handle| expected.is_some() && handle.turn == expected))
    }
}

#[derive(Clone)]
pub(super) struct FinishTurn {
    request: MclCommand,
    cancel: CancellationToken,
    expected: Option<String>,
    completed_request: Option<String>,
    reply: Reply<Result<MclValue, MclError>>,
}
impl core_plugin::Event for FinishTurn {}

impl FinishTurn {
    fn apply(self, world: &mut World) -> Result<MclValue, MclError> {
        let Self {
            request,
            cancel,
            expected,
            completed_request,
            ..
        } = self;
        check_action(world, &request, &cancel)?;
        world
            .agent_finish_turn(
                request.target,
                expected.as_deref().unwrap_or(request.id.as_str()),
            )
            .map_err(|failure| error(MclErrorKind::EffectFailed, failure.to_string()))?;
        if let Some(active) = world
            .get_component_mut::<ActiveInference>(request.target)
            .filter(|active| {
                active.current.as_ref().is_some_and(|handle| {
                    completed_request.as_deref() == Some(handle.request_id.as_str())
                        && handle.turn == expected
                        && handle.is_finished()
                })
            })
        {
            active.current.take();
        }
        Ok(MclValue::Unit)
    }
}

#[derive(Clone)]
pub(super) struct SubmitInference {
    request: MclCommand,
    cancel: CancellationToken,
    expected_turn: Option<String>,
    tag: Option<Value>,
    typed: Vec<InferenceMessage>,
    reply: Reply<
        Result<
            oneshot::Receiver<Result<InferenceResponse, inference_core::InferenceError>>,
            MclError,
        >,
    >,
}
impl core_plugin::Event for SubmitInference {}

impl SubmitInference {
    fn apply(
        self,
        world: &mut World,
    ) -> Result<
        oneshot::Receiver<Result<InferenceResponse, inference_core::InferenceError>>,
        MclError,
    > {
        let Self {
            request,
            cancel,
            expected_turn,
            tag,
            typed,
            ..
        } = self;
        check_action(world, &request, &cancel)?;
        submit_inference(
            world,
            request.id,
            request.target,
            expected_turn,
            tag,
            typed,
            cancel,
        )
    }
}

fn submit_inference(
    world: &World,
    id: String,
    agent: Entity,
    turn: Option<String>,
    tag: Option<Value>,
    messages: Vec<InferenceMessage>,
    cancel: CancellationToken,
) -> Result<oneshot::Receiver<Result<InferenceResponse, inference_core::InferenceError>>, MclError>
{
    let config = world
        .get_component::<AgentInferenceConfig>(agent)
        .ok_or_else(|| {
            error(
                MclErrorKind::EffectFailed,
                "Agent inference configuration is missing",
            )
        })?
        .parameters
        .clone();
    let (sender, receiver) = oneshot::channel();
    world.send_event(InferenceRequest {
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

#[derive(Clone)]
pub(super) struct SubmitToolBatch {
    request: MclCommand,
    cancel: CancellationToken,
    expected_turn: Option<String>,
    task_prefix: String,
    calls: Vec<(InferenceToolCall, Option<String>)>,
    reply: Reply<Result<Vec<PendingTool>, MclError>>,
}
impl core_plugin::Event for SubmitToolBatch {}

impl SubmitToolBatch {
    fn apply(self, world: &mut World) -> Result<Vec<PendingTool>, MclError> {
        let Self {
            request,
            cancel,
            expected_turn,
            task_prefix,
            calls,
            ..
        } = self;
        check_action(world, &request, &cancel)?;
        Ok(submit_tools(
            world,
            request.target,
            expected_turn,
            task_prefix,
            calls,
        ))
    }
}

fn submit_tools(
    world: &World,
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
        world.send_event(ToolExecuteRequest::Registered {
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

pub(super) fn mcl_effect_system(world: &mut World) {
    for event in world
        .event_reader::<CheckImportAlias>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let reply = event.reply.clone();
        let _ = reply.send(event.apply(world));
    }
    for event in world
        .event_reader::<SetModel>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let reply = event.reply.clone();
        let _ = reply.send(event.apply(world));
    }
    for event in world
        .event_reader::<SelectSandbox>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let reply = event.reply.clone();
        let _ = reply.send(event.apply(world));
    }
    for event in world
        .event_reader::<StartTurn>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let reply = event.reply.clone();
        let _ = reply.send(event.apply(world));
    }
    for event in world
        .event_reader::<SignalAgent>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let reply = event.reply.clone();
        let _ = reply.send(event.apply(world));
    }
    for event in world
        .event_reader::<GetTurnInference>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let reply = event.reply.clone();
        let _ = reply.send(event.apply(world));
    }
    for event in world
        .event_reader::<FinishTurn>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let reply = event.reply.clone();
        let _ = reply.send(event.apply(world));
    }
    for event in world
        .event_reader::<SubmitInference>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let reply = event.reply.clone();
        let _ = reply.send(event.apply(world));
    }
    for event in world
        .event_reader::<SubmitToolBatch>()
        .into_iter()
        .cloned()
        .collect::<Vec<_>>()
    {
        let reply = event.reply.clone();
        let _ = reply.send(event.apply(world));
    }
}

fn check_action(
    world: &World,
    request: &MclCommand,
    cancel: &CancellationToken,
) -> Result<(), MclError> {
    if cancel.is_cancelled() {
        return Err(error(
            MclErrorKind::Cancelled,
            "MCL command cancelled before World action",
        ));
    }
    validate_source(world, request)?;
    if !world
        .get_component::<Agent>(request.target)
        .is_some_and(|agent| agent.operations().owns(&request.id, &request.reply))
    {
        return Err(error(
            MclErrorKind::Closed,
            "MCL queue no longer owns this command",
        ));
    }
    Ok(())
}

fn alias_exists(world: &World, owner: Entity, alias: &str) -> bool {
    world
        .get_component::<Prompts>(owner)
        .and_then(|entries| entries.get(alias))
        .is_some()
        || world
            .get_component::<Tools>(owner)
            .and_then(|entries| entries.get(alias))
            .is_some()
        || world
            .get_component::<Sandboxes>(owner)
            .and_then(|entries| entries.get(alias))
            .is_some()
}

async fn execute_import(
    context: &CommandContext,
    kind: ImportKind,
    locator: String,
    alias: String,
) -> Result<MclValue, MclError> {
    let parsed = ParsedAddress::parse(&locator)
        .map_err(|failed| error(MclErrorKind::ImportDenied, failed.to_string()))?;
    let expected = match kind {
        ImportKind::Message => "prompt",
        ImportKind::Tool => "tool",
        ImportKind::Sandbox => "sandbox",
    };
    if parsed.kind != expected {
        return Err(error(
            MclErrorKind::ImportDenied,
            "resource kind or Driver dependency does not permit import",
        ));
    }
    let root = match kind {
        ImportKind::Message => &context.imports.prompt_root,
        ImportKind::Tool => &context.imports.tool_root,
        ImportKind::Sandbox => &context.imports.sandbox_root,
    }
    .clone();
    let cancel = context.cancel.clone();
    let path = tokio::task::spawn_blocking(move || {
        if cancel.is_cancelled() {
            return Err(error(
                MclErrorKind::Cancelled,
                "resource resolution cancelled",
            ));
        }
        resolve_file(&root, &locator)
            .map_err(|failed| error(MclErrorKind::ImportDenied, failed.to_string()))
    })
    .await
    .map_err(|failed| error(MclErrorKind::CleanupFailed, failed.to_string()))??;
    let (reply, result) = Reply::channel();
    context.events.send_event(CheckImportAlias {
        request: context.request.clone(),
        cancel: context.cancel.clone(),
        alias: alias.clone(),
        reply,
    });
    effect_reply(result).await?;
    let events = &context.events;
    let owner = context.request.target;
    let cancel = context.cancel.clone();
    let result = match kind {
        ImportKind::Message => {
            let (sender, receiver) = oneshot::channel();
            events.send_event(ImportPrompt {
                owner,
                alias: alias.clone(),
                path,
                cancel,
                reply: Arc::new(Mutex::new(Some(sender))),
            });
            receiver
                .await
                .map_err(|_| error(MclErrorKind::CleanupFailed, "prompt import reply was lost"))?
                .map_err(|failed| error(MclErrorKind::ImportDenied, failed.to_string()))
        }
        ImportKind::Tool => {
            let (sender, receiver) = oneshot::channel();
            events.send_event(ImportTool {
                owner,
                alias: alias.clone(),
                path,
                cancel,
                reply: Arc::new(Mutex::new(Some(sender))),
            });
            receiver
                .await
                .map_err(|_| error(MclErrorKind::CleanupFailed, "tool import reply was lost"))?
                .map_err(|failed| error(MclErrorKind::ImportDenied, failed.to_string()))
        }
        ImportKind::Sandbox => {
            let (sender, receiver) = oneshot::channel();
            events.send_event(ImportSandbox {
                owner,
                alias: alias.clone(),
                path,
                cancel,
                reply: Arc::new(Mutex::new(Some(sender))),
            });
            receiver
                .await
                .map_err(|_| error(MclErrorKind::CleanupFailed, "sandbox import reply was lost"))?
                .map_err(|failed| error(MclErrorKind::ImportDenied, failed.to_string()))
        }
    };
    result?;
    Ok(MclValue::Import { kind, alias })
}

async fn execute_effect(
    context: &CommandContext,
    name: &str,
    arguments: Vec<EffectParameter>,
) -> Result<MclValue, MclError> {
    let mut arguments = arguments.into_iter();
    match name {
        "model_set" => {
            let parameter = arguments.next().unwrap();
            let EffectParameter::Manual(index) = parameter else {
                return Err(error(
                    MclErrorKind::ArgumentMismatch,
                    "model_set requires ?",
                ));
            };
            let parameters: inference_core::InferenceParameters =
                serde_json::from_value(context.request.instruction.arguments[index].clone())
                    .map_err(|e| error(MclErrorKind::InvalidMessage, e.to_string()))?;
            parameters
                .validate()
                .map_err(|e| error(MclErrorKind::InvalidMessage, e.to_string()))?;
            let (reply, result) = Reply::channel();
            context.events.send_event(SetModel {
                request: context.request.clone(),
                cancel: context.cancel.clone(),
                parameters,
                reply,
            });
            effect_reply(result).await
        }
        "inference" => {
            let messages = effect_messages(context, arguments.next().unwrap()).await?;
            let turn_parameter = arguments.next();
            let tag_parameter = arguments.next();
            let turn = if tag_parameter.is_some()
                && matches!(turn_parameter,Some(EffectParameter::Manual(index)) if context.request.instruction.arguments[index].is_null())
            {
                None
            } else {
                explicit_turn(context, turn_parameter)?
            };
            let tag = tag_parameter
                .map(|parameter| match parameter {
                    EffectParameter::Manual(index) => {
                        let tag = &context.request.instruction.arguments[index];
                        if tag.is_null() {
                            Ok(None)
                        } else if tag.is_object() {
                            Ok(Some(tag.clone()))
                        } else {
                            Err(error(
                                MclErrorKind::ArgumentMismatch,
                                "inference tag must be an object or null",
                            ))
                        }
                    }
                    _ => Err(error(
                        MclErrorKind::ArgumentMismatch,
                        "inference tag must be passed explicitly with ?",
                    )),
                })
                .transpose()?
                .flatten();
            execute_inference(context, messages, turn, tag).await
        }
        "tool_call" => {
            let messages = tool_effect_messages(context, arguments.next().unwrap()).await?;
            let turn = explicit_turn(context, arguments.next())?;
            execute_tools(context, messages, turn).await
        }
        "block_snapshot" | "block_snapshots" | "block_restore" => {
            execute_block_effect(context, name, arguments.collect()).await
        }
        "history_append" => {
            let messages = effect_messages(context, arguments.next().unwrap()).await?;
            let storage = agent_storage(context)?;
            let turn = context.turn.clone();
            let cancel = context.cancel.clone();
            let recorded = tokio::task::spawn_blocking(move || {
                if cancel.is_cancelled() {
                    return Err(error(
                        MclErrorKind::Cancelled,
                        "history append cancelled before execution",
                    ));
                }
                storage_core::append_message_history(&storage, &messages, turn.as_deref())
                    .map_err(storage_error)
            })
            .await
            .map_err(|failed| error(MclErrorKind::CleanupFailed, failed.to_string()))??;
            Ok(MclValue::Array(MessageArray::Message(recorded)))
        }
        "sandbox_use" => {
            let mut aliases = alias_parameter(context, arguments.next().unwrap())?;
            if aliases.len() > 1 {
                return Err(error(
                    MclErrorKind::ArgumentMismatch,
                    "sandbox_use expects zero or one alias",
                ));
            }
            let alias = aliases.pop();
            let (reply, result) = Reply::channel();
            context.events.send_event(SelectSandbox {
                request: context.request.clone(),
                cancel: context.cancel.clone(),
                alias,
                reply,
            });
            effect_reply(result).await
        }
        "start_turn" => {
            let (reply, result) = Reply::channel();
            context.events.send_event(StartTurn {
                request: context.request.clone(),
                cancel: context.cancel.clone(),
                reply,
            });
            effect_reply(result).await
        }
        "finish_turn" => finish_turn(context).await,
        "ready" | "wake" => {
            let ready = name == "ready";
            let (reply, result) = Reply::channel();
            context.events.send_event(SignalAgent {
                request: context.request.clone(),
                cancel: context.cancel.clone(),
                ready,
                reply,
            });
            effect_reply(result).await
        }
        _ => Err(error(MclErrorKind::ParseFailed, "unsupported effect")),
    }
}

fn block_effect_argument<'a>(
    context: &'a CommandContext,
    parameter: &EffectParameter,
) -> Result<&'a Value, MclError> {
    let EffectParameter::Manual(index) = parameter else {
        return Err(error(
            MclErrorKind::ArgumentMismatch,
            "block parameter requires ?",
        ));
    };
    context
        .request
        .instruction
        .arguments
        .get(*index)
        .ok_or_else(|| error(MclErrorKind::ArgumentMismatch, "missing block parameter"))
}

async fn execute_block_effect(
    context: &CommandContext,
    name: &str,
    parameters: Vec<EffectParameter>,
) -> Result<MclValue, MclError> {
    let block = block_effect_argument(context, &parameters[0])?
        .as_str()
        .ok_or_else(|| {
            error(
                MclErrorKind::ArgumentMismatch,
                "block name must be a logical identifier",
            )
        })?
        .to_owned();
    validate_identifier(&block).map_err(|_| {
        error(
            MclErrorKind::ArgumentMismatch,
            "block name must be a logical identifier",
        )
    })?;
    let snapshot_id = if name == "block_restore" {
        Some(
            block_effect_argument(context, &parameters[1])?
                .as_u64()
                .filter(|id| *id > 0 && *id <= i64::MAX as u64)
                .ok_or_else(|| {
                    error(
                        MclErrorKind::ArgumentMismatch,
                        "snapshot id must be a positive SQLite integer",
                    )
                })?,
        )
    } else {
        None
    };
    let storage = agent_storage(context)?;
    let instance = context.instance.clone();
    let name = name.to_owned();
    let cancel = context.cancel.clone();
    tokio::task::spawn_blocking(move || {
        if cancel.is_cancelled() {
            return Err(error(
                MclErrorKind::Cancelled,
                "block operation cancelled before execution",
            ));
        }
        match name.as_str() {
            "block_snapshot" => storage_core::snapshot_block(&storage, &block, instance.as_deref())
                .map(|()| MclValue::Unit)
                .map_err(storage_error),
            "block_snapshots" => {
                storage_core::read_block_snapshots(&storage, &block, instance.as_deref())
                    .map(MclValue::BlockSnapshots)
                    .map_err(storage_error)
            }
            "block_restore" => storage_core::restore_block(
                &storage,
                &block,
                instance.as_deref(),
                snapshot_id.unwrap(),
            )
            .map(|()| MclValue::Unit)
            .map_err(storage_error),
            _ => unreachable!("block effect dispatch"),
        }
    })
    .await
    .map_err(|failed| error(MclErrorKind::CleanupFailed, failed.to_string()))?
}

async fn finish_turn(context: &CommandContext) -> Result<MclValue, MclError> {
    let expected = context.turn.clone();
    let (reply, result) = Reply::channel();
    context.events.send_event(GetTurnInference {
        request: context.request.clone(),
        cancel: context.cancel.clone(),
        expected,
        reply,
    });
    let handle = effect_reply(result).await?;
    let completed_request = handle.as_ref().map(|handle| handle.request_id.clone());
    if let Some(handle) = handle {
        handle
            .wait_finished()
            .await
            .map_err(|failure| error(MclErrorKind::CleanupFailed, failure.to_string()))?;
    }
    let expected = context.turn.clone();
    let (reply, result) = Reply::channel();
    context.events.send_event(FinishTurn {
        request: context.request.clone(),
        cancel: context.cancel.clone(),
        expected,
        completed_request,
        reply,
    });
    effect_reply(result).await
}

fn explicit_inference_turn(
    context: &CommandContext,
    name: &str,
    arguments: &[EffectParameter],
) -> Result<Option<String>, MclError> {
    if name == "inference"
        && arguments.len() == 3
        && matches!(arguments.get(1),Some(EffectParameter::Manual(index)) if context.request.instruction.arguments[*index].is_null())
    {
        return Ok(None);
    }
    explicit_turn(context, arguments.get(1).cloned())
}

fn explicit_turn(
    context: &CommandContext,
    parameter: Option<EffectParameter>,
) -> Result<Option<String>, MclError> {
    let Some(parameter) = parameter else {
        return Ok(None);
    };
    let EffectParameter::Manual(index) = parameter else {
        return Err(error(
            MclErrorKind::ArgumentMismatch,
            "turn must be passed explicitly with ?",
        ));
    };
    context
        .request
        .instruction
        .arguments
        .get(index)
        .and_then(Value::as_str)
        .filter(|turn| !turn.trim().is_empty())
        .map(|turn| Some(turn.to_owned()))
        .ok_or_else(|| {
            error(
                MclErrorKind::ArgumentMismatch,
                "turn must be a nonempty string",
            )
        })
}

async fn execute_inference(
    context: &CommandContext,
    messages: Vec<Value>,
    turn: Option<String>,
    tag: Option<Value>,
) -> Result<MclValue, MclError> {
    let typed = inference_messages(messages)?;
    let response_tag = tag.clone();
    let expected_turn = turn;
    let (reply, result) = Reply::channel();
    context.events.send_event(SubmitInference {
        request: context.request.clone(),
        cancel: context.cancel.clone(),
        expected_turn,
        tag,
        typed,
        reply,
    });
    let receiver = effect_reply(result).await?;
    match receiver
        .await
        .map_err(|_| error(MclErrorKind::CleanupFailed, "inference reply was lost"))?
    {
        Ok(response) => inference_result(response, &context.request.id, response_tag),
        Err(failed) => {
            let mut message = json!({"type":"error","code":format!("{:?}",failed.kind),"message":failed.to_string(),"request_id":context.request.id});
            if let Some(details) = failed.details {
                message["details"] = details;
            }
            if let Some(tag) = response_tag {
                message["tag"] = tag;
            }
            Ok(MclValue::Inference {
                message,
                stop_reason: "error".into(),
            })
        }
    }
}

fn inference_result(
    response: InferenceResponse,
    request_id: &str,
    tag: Option<Value>,
) -> Result<MclValue, MclError> {
    let stop_reason = response.stop_reason.as_str().to_owned();
    let calls = response.tool_calls.into_iter().map(|call| {
        Ok(json!({"id": call.id, "tool_name": call.name, "arguments": serde_json::to_string(&call.arguments).map_err(|failed| error(MclErrorKind::EffectFailed, failed.to_string()))?}))
    }).collect::<Result<Vec<_>, MclError>>()?;
    let mut message = json!({"request_id": request_id, "type": "assistant", "reasoning": response.reasoning, "content": response.content, "tool_calls": calls, "usage": response.usage, "stop_reason": stop_reason});
    message
        .as_object_mut()
        .unwrap()
        .retain(|_, value| !value.is_null());
    if let Some(tag) = tag {
        message["tag"] = tag;
    }
    if let Some(extension) = response.extension {
        message["extension"] = Value::Object(extension);
    }
    Ok(MclValue::Inference {
        message,
        stop_reason,
    })
}

fn message_failure(failure: MclError) -> MessageFailure {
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
        kind: format!("{:?}", failure.kind),
        message: failure.message,
        retryable,
        details: failure.details,
    }
}

fn parse_arguments(arguments: &str) -> Result<Value, MclError> {
    serde_json::from_str(arguments).map_err(|_| {
        error(
            MclErrorKind::InvalidMessage,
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

fn inference_images(data: &[Media]) -> Vec<inference_core::InferenceImage> {
    data.iter()
        .map(|image| inference_core::InferenceImage {
            media_type: image.media_type.clone(),
            data: image.data.clone(),
        })
        .collect()
}

fn project_message(message: &AgentMessage) -> Result<InferenceMessage, MessageFailure> {
    Ok(match message {
        AgentMessage::System {
            content, extension, ..
        } => InferenceMessage::System {
            content: content.clone(),
            extension: extension.clone(),
        },
        AgentMessage::User {
            content,
            extension,
            data,
            ..
        } => InferenceMessage::User {
            content: content.clone(),
            extension: extension.clone(),
            images: inference_images(data),
        },
        AgentMessage::Assistant {
            reasoning,
            content,
            extension,
            tool_calls,
            ..
        } => InferenceMessage::Assistant {
            reasoning: reasoning.clone(),
            content: content.clone(),
            extension: extension.clone(),
            tool_calls: typed_calls(tool_calls)?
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
                call_id: tool_call_id.clone(),
                content: content.clone(),
                extension: extension.clone(),
                images: inference_images(data),
                failed: *failed,
            }
        }
    })
}

pub(crate) fn prepare_message_effect(
    world: &mut World,
    id: &str,
    target: Entity,
    cancel: CancellationToken,
    step: Arc<EffectStep>,
    input: Message,
) -> Result<futures_util::future::BoxFuture<'static, Result<Message, MessageFailure>>, MessageFailure>
{
    match Arc::unwrap_or_clone(step) {
        EffectStep::Inference { turn, tag } => {
            let messages = input
                .items()
                .iter()
                .map(|item| project_message(item))
                .collect::<Result<_, _>>()?;
            let id = id.to_owned();
            let receiver = submit_inference(
                world,
                id.clone(),
                target,
                turn,
                tag.clone().map(Value::Object),
                messages,
                cancel,
            )
            .map_err(message_failure)?;
            Ok(async move {
                let response = receiver
                    .await
                    .map_err(|_| MessageFailure::new("CleanupFailed", "inference reply was lost"))?
                    .map_err(inference_failure)?;
                let tool_calls = response
                    .tool_calls
                    .into_iter()
                    .map(|call| ToolCall {
                        id: call.id,
                        tool_name: call.name,
                        arguments: call.arguments.to_string(),
                    })
                    .collect();
                Ok(Message::new(vec![AgentMessage::Assistant {
                    sequence: None,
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
                    stop_reason: Some(response.stop_reason.as_str().to_owned()),
                }]))
            }
            .boxed())
        }
        EffectStep::ToolCall { turn } => {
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
                world,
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
                    .map(Message::new)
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
                AliasMissing | InvalidArguments | ExecutionFailed | OutputTooLarge | Timeout
                | MissingReturn | AlreadyReturned => (failure.to_string(), Vec::new(), true),
                _ => {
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
        sequence: None,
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

async fn execute_tools(
    context: &CommandContext,
    messages: Vec<Value>,
    turn: Option<String>,
) -> Result<MclValue, MclError> {
    let calls = executable_calls(&Value::Array(messages))?;
    let expected_turn = turn;
    let task_prefix = tool_batch_prefix();
    let (reply, result) = Reply::channel();
    context.events.send_event(SubmitToolBatch {
        request: context.request.clone(),
        cancel: context.cancel.clone(),
        expected_turn,
        task_prefix,
        calls,
        reply,
    });
    let pending = effect_reply(result).await?;
    let results = futures_util::future::join_all(pending.into_iter().map(
        |(call, receiver, fallback)| async move {
            if let Some(content) = fallback {
                return tool_message(&call, content, Vec::new(), true);
            }
            match receiver.unwrap().await {
                Ok(Ok(response)) => {
                    if (!response.call_id.is_empty() && response.call_id != call.id)
                        || (!response.alias.is_empty() && response.alias != call.name)
                    {
                        tool_message(
                            &call,
                            "tool response association does not match request".into(),
                            Vec::new(),
                            true,
                        )
                    } else {
                        tool_message(&call, response.content, response.images, response.failed)
                    }
                }
                Ok(Err(failed)) => tool_message(&call, failed.to_string(), Vec::new(), true),
                Err(_) => tool_message(&call, "tool call reply was lost".into(), Vec::new(), true),
            }
        },
    ))
    .await;
    Ok(MclValue::Array(MessageArray::Message(results)))
}

fn tool_message(
    call: &InferenceToolCall,
    content: String,
    images: Vec<tool_core::ToolImage>,
    failed: bool,
) -> Value {
    json!({"type": "tool_call", "tool_call_id": call.id, "tool_name": call.name, "content": content, "data": images, "failed": failed})
}

// Validate the entire batch's identities before dispatching any side effects.
// Once a call is identifiable, malformed arguments belong to its failed tool reply.
fn executable_calls(message: &Value) -> Result<Vec<(InferenceToolCall, Option<String>)>, MclError> {
    let calls = message.as_array().ok_or_else(|| {
        error(
            MclErrorKind::InvalidMessage,
            "tool_call requires an array of calls",
        )
    })?;
    let mut unique = BTreeSet::new();
    let mut parsed = Vec::new();
    for call in calls {
        let id = call
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| error(MclErrorKind::InvalidMessage, "tool call id is missing"))?;
        if !unique.insert(id) {
            return Err(error(
                MclErrorKind::InvalidMessage,
                "duplicate tool call id",
            ));
        }
        let name = call
            .get("tool_name")
            .or_else(|| call.get("name"))
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| error(MclErrorKind::InvalidMessage, "tool call name is missing"))?;
        match assistant_calls(&json!({"tool_calls": [call]})) {
            Ok(mut calls) => parsed.push((calls.remove(0), None)),
            Err(failed) => parsed.push((
                InferenceToolCall {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    arguments: Value::Null,
                },
                Some(failed.to_string()),
            )),
        }
    }
    Ok(parsed)
}

fn assistant_calls(message: &Value) -> Result<Vec<InferenceToolCall>, MclError> {
    let calls = match message.get("tool_calls") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(calls)) => calls,
        _ => {
            return Err(error(
                MclErrorKind::InvalidMessage,
                "Assistant tool_calls must be an array",
            ));
        }
    };
    let mut unique = BTreeSet::new();
    calls
        .iter()
        .map(|call| {
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| error(MclErrorKind::InvalidMessage, "tool call id is missing"))?;
            if !unique.insert(id) {
                return Err(error(
                    MclErrorKind::InvalidMessage,
                    "duplicate tool call id",
                ));
            }
            let name = call
                .get("tool_name")
                .or_else(|| call.get("name"))
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| error(MclErrorKind::InvalidMessage, "tool call name is missing"))?;
            let arguments = call.get("arguments").ok_or_else(|| {
                error(
                    MclErrorKind::InvalidMessage,
                    "tool call arguments are missing",
                )
            })?;
            let arguments = match arguments {
                Value::String(arguments) => parse_arguments(arguments)?,
                value => value.clone(),
            };
            Ok(InferenceToolCall {
                id: id.into(),
                name: name.into(),
                arguments,
            })
        })
        .collect()
}

fn validate_message_tag(message: &Value) -> Result<(), MclError> {
    if message.get("tag").is_some_and(|tag| !tag.is_object()) {
        return Err(error(
            MclErrorKind::InvalidMessage,
            "message tag must be an object",
        ));
    }
    if message
        .get("extension")
        .is_some_and(|extension| !extension.is_object())
    {
        return Err(error(
            MclErrorKind::InvalidMessage,
            "message extension must be an object",
        ));
    }
    Ok(())
}

fn inference_messages(messages: Vec<Value>) -> Result<Vec<InferenceMessage>, MclError> {
    validate_messages(&messages)?;
    let mut typed = Vec::new();
    for message in messages {
        match message["type"].as_str().unwrap() {
            "inject" => {
                for nested in message["messages"].as_array().unwrap() {
                    typed.push(inference_message(nested.clone())?);
                }
            }
            "tag" | "error" => {}
            _ => typed.push(inference_message(message)?),
        }
    }
    Ok(typed)
}

fn inference_message(mut message: Value) -> Result<InferenceMessage, MclError> {
    if message.get("replay").is_some() || message.get("images").is_some() {
        return Err(error(
            MclErrorKind::InvalidMessage,
            "message contains removed replay or images fields",
        ));
    }
    validate_message_tag(&message)?;
    let kind = message
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| error(MclErrorKind::InvalidMessage, "message type is missing"))?
        .to_owned();
    if !matches!(kind.as_str(), "system" | "user" | "assistant" | "tool_call") {
        return Err(error(
            MclErrorKind::InvalidMessage,
            "message is not an inference content type",
        ));
    }
    if kind == "assistant" {
        if message.get("stop_reason").is_some_and(|reason| {
            !matches!(
                reason.as_str(),
                Some("completed" | "tool_calls" | "length" | "content_filter")
            )
        }) {
            return Err(error(
                MclErrorKind::InvalidMessage,
                "unsupported assistant stop reason",
            ));
        }
        let calls = assistant_calls(&message)?;
        message.as_object_mut().unwrap().insert(
            "tool_calls".into(),
            serde_json::to_value(calls)
                .map_err(|failed| error(MclErrorKind::InvalidMessage, failed.to_string()))?,
        );
    } else if kind == "tool_call" {
        let call_id = message
            .get("tool_call_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                error(
                    MclErrorKind::InvalidMessage,
                    "tool message call id is missing",
                )
            })?
            .to_owned();
        let object = message.as_object_mut().unwrap();
        object.insert("type".into(), json!("tool"));
        object.insert("call_id".into(), json!(call_id));
    }
    let object = message.as_object_mut().unwrap();
    object.retain(|key, _| {
        key == "extension"
            || match kind.as_str() {
                "system" => matches!(key.as_str(), "type" | "content"),
                "user" => matches!(key.as_str(), "type" | "content" | "data"),
                "assistant" => matches!(
                    key.as_str(),
                    "type" | "reasoning" | "content" | "tool_calls"
                ),
                "tool_call" => matches!(
                    key.as_str(),
                    "type" | "call_id" | "content" | "data" | "failed"
                ),
                _ => false,
            }
    });
    serde_json::from_value(message)
        .map_err(|failed| error(MclErrorKind::InvalidMessage, failed.to_string()))
}

fn validate_messages(messages: &[Value]) -> Result<(), MclError> {
    for message in messages {
        validate_message_tag(message)?;
        match message.get("type").and_then(Value::as_str) {
            Some("inject") => {
                let nested = message
                    .get("messages")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        error(
                            MclErrorKind::InvalidMessage,
                            "inject message must contain a message array",
                        )
                    })?;
                for item in nested {
                    inference_message(item.clone())?;
                }
            }
            Some("tag") => {
                if !message.get("tag").is_some_and(Value::is_object)
                    || message.as_object().unwrap().keys().any(|key| {
                        !matches!(key.as_str(), "type" | "tag" | "sequence" | "extension")
                    })
                {
                    return Err(error(
                        MclErrorKind::InvalidMessage,
                        "tag message requires only its tag object and optional sequence",
                    ));
                }
            }
            Some("error") => {
                if message.get("message").and_then(Value::as_str).is_none() {
                    return Err(error(
                        MclErrorKind::InvalidMessage,
                        "error message must contain a message string",
                    ));
                }
            }
            _ => {
                inference_message(message.clone())?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod message_effect_tests {
    use super::*;
    use core_plugin::App;
    use tool_core::{ToolError, ToolErrorKind, ToolExecuteResponse};

    fn app() -> App {
        let mut app = App::new();
        app.add_plugin(app_runtime_plugin::RuntimePlugin::default());
        app
    }

    fn assistant(calls: &[(&str, &str)]) -> Message {
        Message::new(vec![AgentMessage::Assistant {
            sequence: None,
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
        let input = Message::new(vec![AgentMessage::User {
            sequence: Some(42),
            tag: None,
            extension: Some(tag.clone()),
            content: "question".into(),
            data: vec![Media {
                media_type: "image/png".into(),
                data: "abc".into(),
            }],
        }]);
        let work = prepare_message_effect(
            world,
            "req",
            target,
            CancellationToken::new(),
            Arc::new(EffectStep::Inference {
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
        let step = Arc::new(EffectStep::ToolCall {
            turn: Some("turn".into()),
        });
        let mut prepare = |input| {
            prepare_message_effect(
                world,
                "req",
                target,
                CancellationToken::new(),
                step.clone(),
                input,
            )
        };
        for input in [
            Message::new(vec![]),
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
        let mut work = prepare_message_effect(
            world,
            "req",
            target,
            CancellationToken::new(),
            Arc::new(EffectStep::ToolCall { turn: None }),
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

#[cfg(test)]
mod message_tag_tests {
    use super::*;

    #[test]
    fn inference_projection_unwraps_inject_and_strips_driver_metadata() {
        let messages = vec![
            json!({"type":"tag","tag":{"token":"one","inference":{}}}),
            json!({"type":"inject","tag":{"wrapper":"private"},"messages":[
                {"type":"system","content":"instructions","tag":{"resource":"private"}},
                {"type":"user","content":"question","sequence":42,"tag":{"token":"one"}}
            ]}),
            json!({"type":"error","message":"earlier failure","tag":{"token":"one"}}),
            json!({"type":"assistant","content":"answer","request_id":"old","tag":{"token":"one"}}),
            json!({"type":"tool_call","tool_call_id":"call-one","content":"result","tag":{"token":"one"}}),
        ];
        let typed = inference_messages(messages).unwrap();
        assert_eq!(typed.len(), 4);
        assert!(
            matches!(&typed[0], InferenceMessage::System{content,..} if content=="instructions")
        );
        assert!(matches!(&typed[1], InferenceMessage::User{content,..} if content=="question"));
        assert!(matches!(&typed[3], InferenceMessage::Tool{call_id,..} if call_id=="call-one"));
        let serialized = serde_json::to_string(&typed).unwrap();
        for metadata in ["tag", "sequence", "request_id", "private"] {
            assert!(!serialized.contains(metadata));
        }
    }

    #[test]
    fn inject_accepts_only_base_content_messages_and_object_tags() {
        for nested in [
            json!({"type":"inject","messages":[]}),
            json!({"type":"tag","tag":{}}),
            json!({"type":"error","message":"failure"}),
            json!({"type":"compact","content":"summary"}),
        ] {
            assert!(validate_messages(&[json!({"type":"inject","messages":[nested]})]).is_err());
        }
        for invalid in [json!(null), json!("compact"), json!([]), json!(1)] {
            assert!(
                validate_messages(&[json!({"type":"user","content":"text","tag":invalid})])
                    .is_err()
            );
        }
        assert!(validate_messages(&[json!({"type":"tag"})]).is_err());
        assert!(
            validate_messages(&[json!({"type":"tag","tag":{},"content":"not a tag field"})])
                .is_err()
        );
        assert!(
            validate_messages(&[json!({"type":"tag","tag":{},"request_id":"not a tag field"})])
                .is_err()
        );
        assert!(validate_messages(&[json!({"type":"tag","tag":{}})]).is_ok());
        assert!(validate_messages(&[json!({"type":"compact","content":"summary"})]).is_err());
    }
}
