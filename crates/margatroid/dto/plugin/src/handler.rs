use crate::types::*;
use agent_core::WorldAgentExt;
use client_core::{ClientDisconnected, ClientFrame, ClientIdentity, ConnectionId};
use core_plugin::{Entity, World};
use futures_util::{
    FutureExt,
    stream::{FuturesUnordered, StreamExt},
};
use margatroid_protocol::*;
use execution_core::{Invocation, Expression, HostAction, HostOutput, MessageAction, MessageFailure};
use serde_json::{Value, json};
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use storage_core::{AgentStorage, RecordRange};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

enum ReplyBody {
    Json(Value),
    Typed(Box<ServerMessage>),
    Encoded(String),
}
impl From<Value> for ReplyBody {
    fn from(value: Value) -> Self {
        Self::Json(value)
    }
}
impl From<ServerMessage> for ReplyBody {
    fn from(message: ServerMessage) -> Self {
        Self::Typed(Box::new(message))
    }
}
struct ReplyOutput {
    value: ReplyBody,
    request: Value,
}
type ReplyFuture = Pin<Box<dyn Future<Output = ReplyOutput> + Send>>;
fn trace_response(connection: ConnectionId, request: &Value, response: &Value) {
    if response["success"] != false {
        return;
    }
    let failure = &response["error"];
    let route = request["type"].as_str().unwrap_or("protocol");
    let id = response["id"].as_str().unwrap_or("");
    let code = failure["code"].as_str().unwrap_or("Unknown");
    if code == "AgentUiNotReady" {
        tracing::warn!(
            connection = connection.get(),
            request_id = id,
            route,
            code,
            "Driver UI is not ready"
        );
    } else {
        tracing::error!(
            connection = connection.get(),
            request_id = id,
            route,
            code,
            "request failed"
        );
    }
}
fn error(code: &str, message: &str) -> ProtocolErrorDto {
    ProtocolErrorDto::new(code, message)
}
trait BoundaryError: Sized + Send + std::fmt::Debug + 'static {
    fn boundary(value: ProtocolErrorDto) -> Self;
    fn external(self) -> ProtocolErrorDto;
}
impl BoundaryError for ProtocolErrorDto {
    fn boundary(value: Self) -> Self {
        value
    }
    fn external(self) -> Self {
        self
    }
}
macro_rules! domain_error {
    ($ty:ty,$kind:path) => {
        impl BoundaryError for $ty {
            fn boundary(value: ProtocolErrorDto) -> Self {
                Self::new($kind, value.message)
            }
            fn external(self) -> ProtocolErrorDto {
                error(&format!("{:?}", self.kind), &self.message)
            }
        }
    };
}
domain_error!(
    agent_core::AgentError,
    agent_core::AgentErrorKind::InvalidRequest
);
domain_error!(
    workspace_core::WorkspaceError,
    workspace_core::WorkspaceErrorKind::InvalidRequest
);
domain_error!(
    tool_core::ToolError,
    tool_core::ToolErrorKind::InvalidRequest
);
impl BoundaryError for storage_core::StorageError {
    fn boundary(value: ProtocolErrorDto) -> Self {
        Self::new(
            storage_core::StorageErrorKind::InvalidRequest,
            value.message,
        )
    }
    fn external(self) -> ProtocolErrorDto {
        error(&format!("{:?}", self.kind), "storage operation failed")
    }
}
impl BoundaryError for client_core::ClientError {
    fn boundary(_: ProtocolErrorDto) -> Self {
        Self::InvalidRequest
    }
    fn external(self) -> ProtocolErrorDto {
        error(&format!("{self:?}"), &self.to_string())
    }
}
pub(crate) fn deliver<R, E>(reply: &PreparedReply<R, E>, result: Result<R, E>) {
    if let Some(sender) = reply.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = sender.send(result);
    }
}
fn reject<T, R, E: BoundaryError>(request: Prepared<T, R, E>, failure: ProtocolErrorDto) {
    deliver(&request.reply, Err(E::boundary(failure)));
}
fn client(
    state: &DtoState,
    connection: ConnectionId,
) -> Result<Arc<ClientIdentity>, ProtocolErrorDto> {
    let clients = &state.clients;
    let sender = clients
        .get(connection)
        .filter(|sender| !sender.is_closed())
        .ok_or_else(|| error("Unregistered", "register this connection first"))?;
    let identity = clients
        .registered(connection)
        .ok_or_else(|| error("Unregistered", "register this connection first"))?;
    if sender.cancel_token().is_cancelled() {
        return Err(error("Unregistered", "register this connection first"));
    }
    Ok(identity)
}

fn target(state: &DtoState, address: &str) -> Result<Entity, ProtocolErrorDto> {
    state
        .addresses
        .resolve(address)
        .map_err(|_| error("TargetMissing", "address is not active"))
}
fn agent(state: &DtoState, address: &str) -> Result<Entity, ProtocolErrorDto> {
    let entity = target(state, address)?;
    state
        .agents
        .contains(entity)
        .then_some(entity)
        .ok_or_else(|| error("AgentMissing", "Agent is not active"))
}
fn request_id(ticket: &Ticket) -> String {
    format!("dto:{}:{}", ticket.connection.get(), ticket.id)
}
fn frame(kind: &str, id: &str, result: Result<Value, ProtocolErrorDto>) -> Value {
    match result {
        Ok(Value::Object(fields)) => {
            let mut v = json!({"type":kind,"id":id,"success":true});
            v.as_object_mut().unwrap().extend(fields);
            v
        }
        Ok(_) => Value::Null,
        Err(e) => json!({"type":kind,"id":id,"success":false,"error":e}),
    }
}
fn request<T: Send + 'static, R: Send + 'static, E: BoundaryError, P: Into<ReplyBody>>(
    ticket: Arc<Ticket>,
    wrap: fn(Prepared<T, R, E>) -> DtoPayload,
    input: T,
    response: &str,
    project: impl FnOnce(R) -> Result<P, ProtocolErrorDto> + Send + 'static,
    original: Value,
) -> (DtoPayload, ReplyFuture) {
    let address = original["message"]["address"].as_str().map(str::to_owned);
    let (sender, receiver) = oneshot::channel::<Result<R, E>>();
    let payload = Prepared {
        ticket: ticket.clone(),
        input,
        reply: Arc::new(Mutex::new(Some(sender))),
    };
    let dto = wrap(payload);
    let response = response.to_owned();
    let future = async move {
        let result = match receiver.await {
            Ok(Ok(v)) => project(v),
            Ok(Err(e)) => Err(e.external()),
            Err(_) => Err(error("ReplyClosed", "operation response was lost")),
        };
        let fields = match result.map(Into::into) {
            Ok(value @ (ReplyBody::Typed(_) | ReplyBody::Encoded(_))) => {
                return ReplyOutput {
                    value,
                    request: original,
                };
            }
            Ok(ReplyBody::Json(fields)) => Ok(fields),
            Err(error) => Err(error),
        };
        let mut value = frame(&response, &ticket.id, fields);
        if matches!(
            response.as_str(),
            "agent.log.res" | "agent.task.res" | "agent.usage.res" | "agent.ui.res"
        ) && let Some(address) = address
        {
            value["address"] = json!(address);
        }
        ReplyOutput {
            value: value.into(),
            request: original,
        }
    }
    .boxed();
    (dto, future)
}
fn minimal<T>(_: T) -> Result<Value, ProtocolErrorDto> {
    Ok(json!({}))
}
fn operation_error(failure: MessageFailure) -> ProtocolErrorDto {
    let mut report = error(&failure.kind, &failure.message);
    report.details = Some(json!(failure));
    report
}
fn operation_result(
    kind: AgentOperationResultKind,
    id: String,
    output: HostOutput,
) -> Result<ServerMessage, ProtocolErrorDto> {
    let data = match output {
        HostOutput::Message(messages) => serde_json::to_value(messages)
            .map_err(|_| error("ExecutionFailed", "invalid message result"))?,
        HostOutput::Value(value) => value,
    };
    Ok(ServerMessage::AgentOperationResult(
        AgentOperationResultDto {
            kind,
            id,
            success: true,
            data: Some(data),
            error: None,
        },
    ))
}
pub(crate) fn log_record(v: storage_core::StoredAgentLog) -> Value {
    let mut row = serde_json::to_value(v.record).unwrap();
    row["sequence"] = json!(v.sequence);
    row
}
fn dispatch_payload(state: &DtoState, payload: DtoPayload) {
    use DtoPayload::*;
    match payload {
        ConnectionRegister(r) => dispatch(state, RegisterClientDto(r)),
        ResourceReq(r) => resources(state, r),
        WorkspaceCreate(r) => dispatch(state, CreateWorkspaceDto(r)),
        WorkspaceDelete(r) => dispatch(state, DeleteWorkspaceDto(r)),
        WorkspaceRename(r) => rename_alias(
            state,
            r.ticket,
            r.input.address,
            Rename::Workspace(r.input.alias),
            r.reply,
        ),
        AgentRename(r) => rename_alias(
            state,
            r.ticket,
            r.input.workspace,
            Rename::Agent {
                id: r.input.agent_id,
                alias: r.input.alias,
            },
            r.reply,
        ),
        AgentStart(r) => dispatch(state, AgentStartDto(r)),
        AgentStop(r) => dispatch(state, AgentStopDto(r)),
        AgentArchive(r) => dispatch(state, AgentArchiveDto(r)),
        AgentDatabaseUpgrade(r) => dispatch(state, AgentDatabaseUpgradeDto(r)),
        AgentOperation(r) => agent_operation(state, r),
        AgentUiReq(r) => query(state, r, |s, v| {
            let entity =
                agent(s, &v.address).map_err(|_| error("AgentMissing", "Agent is not active"))?;
            s.agents.ui(entity)
        }),
        WorkspaceReq(r) => query(state, r, |s, _| Ok(s.workspaces.workspaces())),
        AgentReq(r) => query(state, r, |s, _| Ok(s.agents.agents())),
        AgentUsageReq(r) => query(state, r, |s, v| {
            s.agents
                .storage(agent(s, &v.address)?)
                .as_ref()
                .map(storage_core::token_usage)
                .ok_or_else(|| error("StorageMissing", "Agent storage is missing"))
        }),
        AgentTurnReq(r) => query(state, r, |s, v| {
            s.agents
                .turn(agent(s, &v.address)?)
                .ok_or_else(|| error("AgentMissing", "Agent runtime is missing"))
        }),
        AgentTaskReq(r) => query(state, r, |s, v| {
            s.agents
                .tasks(agent(s, &v.address)?)
                .ok_or_else(|| error("AgentMissing", "Agent tasks are missing"))
        }),
        ModelConfigReq(r) => {
            model_config(state, r, |source, ()| async move { source.read().await })
        }
        ModelConfigUpdate(r) => model_config(state, r, |source, input| async move {
            source.replace(input.content).await
        }),
        AgentLogReq(r) => records(state, r, storage_core::read_agent_log_page),
    }
}
trait IntoEvent: Sized {
    type Event: core_plugin::Event;
    fn into_event(self, state: &DtoState) -> Result<Self::Event, ()>;
}
fn dispatch<T: IntoEvent>(state: &DtoState, request: T) {
    if let Ok(event) = request.into_event(state) {
        state.events.send_event(event);
    }
}
macro_rules! converter {
    ($name:ident,$input:ty,$out:ty,$err:ty,$event:ty,$body:expr) => {
        struct $name(Prepared<$input, $out, $err>);
        impl IntoEvent for $name {
            type Event = $event;
            fn into_event(self, state: &DtoState) -> Result<Self::Event, ()> {
                let request = self.0;
                let result: Result<Self::Event, ProtocolErrorDto> = ($body)(state, &request);
                match result {
                    Ok(v) => Ok(v),
                    Err(e) => {
                        reject(request, e);
                        Err(())
                    }
                }
            }
        }
    };
}
converter!(
    RegisterClientDto,
    RegisterConnectionDto,
    client_core::RegisteredClient,
    client_core::ClientError,
    client_core::RegisterClient,
    |state: &DtoState,
     r: &Prepared<
        RegisterConnectionDto,
        client_core::RegisteredClient,
        client_core::ClientError,
    >| {
        state
            .clients
            .get(r.ticket.connection)
            .ok_or_else(|| error("ConnectionMissing", "connection closed"))?;
        Ok(client_core::RegisterClient {
            id: request_id(&r.ticket),
            connection_id: r.ticket.connection,
            client_type: r.input.client_type.clone(),
            name: r.input.name.clone(),
            reply: r.reply.clone(),
        })
    }
);
fn workspace_target(state: &DtoState, address: &str) -> Result<Entity, ProtocolErrorDto> {
    let e = target(state, address)?;
    if !state.workspaces.contains(e) {
        return Err(error("WorkspaceMissing", "target is not a Workspace"));
    }
    Ok(e)
}
converter!(
    CreateWorkspaceDto,
    WorkspaceCreateDto,
    Entity,
    workspace_core::WorkspaceError,
    workspace_core::CreateWorkspace,
    |state: &DtoState, r: &Prepared<WorkspaceCreateDto, Entity, workspace_core::WorkspaceError>| {
        client(state, r.ticket.connection)?;
        Ok(workspace_core::CreateWorkspace {
            address: r.input.address.clone(),
            alias: r.input.alias.clone(),
            project_root: r.input.project_root.clone().into(),
            reply: r.reply.clone(),
        })
    }
);
converter!(
    DeleteWorkspaceDto,
    WorkspaceTargetDto,
    (),
    workspace_core::WorkspaceError,
    workspace_core::DeleteWorkspace,
    |state: &DtoState, r: &Prepared<WorkspaceTargetDto, (), workspace_core::WorkspaceError>| {
        client(state, r.ticket.connection)?;
        Ok(workspace_core::DeleteWorkspace {
            workspace: workspace_target(state, &r.input.address)?,
            reply: r.reply.clone(),
        })
    }
);
converter!(AgentStartDto,AgentStartInputDto,tool_core::ToolExecuteResponse,tool_core::ToolError,workspace_core::StartWorkspaceAgent<tool_core::ToolExecuteResponse,tool_core::ToolError>,
|state:&DtoState,r:&Prepared<AgentStartInputDto,tool_core::ToolExecuteResponse,tool_core::ToolError>|{
 client(state,r.ticket.connection)?;
 Ok(match &r.input {
  AgentStartInputDto::Existing{workspace,node_name}=>workspace_core::StartWorkspaceAgent::Existing{workspace:workspace_target(state,workspace)?,node_name:node_name.clone(),reply:r.reply.clone()},
  AgentStartInputDto::New{workspace,tool_path,arguments}=>workspace_core::StartWorkspaceAgent::New{workspace:workspace_target(state,workspace)?,tool_path:tool_path.clone().into(),arguments:arguments.clone(),reply:r.reply.clone()},
 })
});
converter!(
    AgentStopDto,
    AgentTargetDto,
    (),
    agent_core::AgentError,
    agent_core::StopAgent,
    |state: &DtoState, r: &Prepared<AgentTargetDto, (), agent_core::AgentError>| {
        client(state, r.ticket.connection)?;
        let entity = agent(state, &r.input.address)?;
        Ok(agent_core::StopAgent {
            entity,
            reply: r.reply.clone(),
        })
    }
);
converter!(
    AgentArchiveDto,
    AgentArchiveInputDto,
    (),
    workspace_core::WorkspaceError,
    workspace_core::ArchiveAgent,
    |state: &DtoState, r: &Prepared<AgentArchiveInputDto, (), workspace_core::WorkspaceError>| {
        client(state, r.ticket.connection)?;
        Ok(workspace_core::ArchiveAgent {
            workspace: workspace_target(state, &r.input.workspace)?,
            node_name: r.input.node_name.clone(),
            reply: r.reply.clone(),
        })
    }
);
converter!(
    AgentDatabaseUpgradeDto,
    AgentDatabaseUpgradeInputDto,
    (),
    workspace_core::WorkspaceError,
    workspace_core::UpgradeAgentDatabase,
    |state: &DtoState,
     r: &Prepared<AgentDatabaseUpgradeInputDto, (), workspace_core::WorkspaceError>| {
        client(state, r.ticket.connection)?;
        Ok(workspace_core::UpgradeAgentDatabase {
            workspace: workspace_target(state, &r.input.workspace)?,
            agent_id: r.input.agent_id.clone(),
            from_version: r.input.from_version,
            to_version: r.input.to_version,
            reply: r.reply.clone(),
        })
    }
);
fn agent_operation(state: &DtoState, r: AgentOperation) {
    let binding = (|| {
        let source = client(state, r.ticket.connection)?;
        let target = agent(state, &r.input.0)?;
        let cancel = state
            .clients
            .get(r.ticket.connection)
            .filter(|sender| !sender.is_closed())
            .ok_or_else(|| error("Unregistered", "connection closed"))?
            .cancel_token();
        let client_identity = format!("client:{}:{}", source.connection_id.get(), source.name);
        if client_identity.len() > 512 {
            return Err(error(
                "SourceInvalid",
                "Client identity exceeds length limit",
            ));
        }
        let source = execution_core::ExecutionSource::External {
            identity: client_identity,
            cancel: cancel.clone(),
        };
        Ok((source, target, cancel))
    })();
    let (source, target, cancel) = match binding {
        Ok(binding) => binding,
        Err(failure) => return reject(r, failure),
    };
    let gateway = state.gateway.clone();
    let guard = state.lifetime.track();
    tokio::spawn(async move {
        let _guard = guard;
        let id = request_id(&r.ticket);
        let result = match r.input.1 {
            GatewayAction::Host(action) => gateway
                .host_with_id(id, source, target, cancel, action)
                .await
                .map(OperationOutput::Host)
                .map_err(operation_error),
            GatewayAction::Message(action) => match gateway
                .call_with_id(id, source, target, cancel, action)
                .await
            {
                Ok(msg) => tokio::task::spawn_blocking(move || {
                    let mut encoder = MessageResultEncoder::default();
                    msg.try_map_loaded(
                        |row| {
                            let value = Arc::unwrap_or_clone(row)
                                .into_json()
                                .map_err(|_| error("ExecutionFailed", "invalid message result"))?;
                            encoder
                                .push(value)
                                .map_err(|_| error("ExecutionFailed", "invalid message result"))
                        },
                        |e| error("ExecutionFailed", &e),
                    )?;
                    Ok(OperationOutput::Messages(encoder))
                })
                .await
                .unwrap_or_else(|e| Err(error("ExecutionFailed", &e.to_string()))),
                Err(failure) => Err(operation_error(failure)),
            },
        };
        deliver(&r.reply, result);
    });
}
fn query<T: Send + 'static, R: Send + 'static>(
    state: &DtoState,
    r: Prepared<T, R>,
    read: impl FnOnce(&DtoState, &T) -> Result<R, ProtocolErrorDto>,
) {
    let result = client(state, r.ticket.connection).and_then(|_| read(state, &r.input));
    deliver(&r.reply, result);
}
enum Rename {
    Workspace(String),
    Agent { id: String, alias: Option<String> },
}
fn rename_alias(
    state: &DtoState,
    ticket: Arc<Ticket>,
    workspace: String,
    rename: Rename,
    reply: PreparedReply<(), workspace_core::WorkspaceError>,
) {
    let database = (|| {
        client(state, ticket.connection).map_err(workspace_core::WorkspaceError::boundary)?;
        let entity = state.addresses.resolve(&workspace).map_err(|_| {
            workspace_core::WorkspaceError::new(
                workspace_core::WorkspaceErrorKind::WorkspaceMissing,
                "Workspace is not loaded",
            )
        })?;
        state.workspaces.running_database(entity)
    })();
    let database = match database {
        Ok(database) => database,
        Err(error) => {
            deliver(&reply, Err(error));
            return;
        }
    };
    let guard = state.lifetime.track();
    tokio::spawn(async move {
        let _guard = guard;
        let result = tokio::task::spawn_blocking(move || match rename {
            Rename::Workspace(alias) => database.rename_workspace_alias(alias),
            Rename::Agent { id, alias } => database.rename_agent_alias(&id, alias),
        })
        .await
        .unwrap_or_else(|_| {
            Err(workspace_core::WorkspaceError::new(
                workspace_core::WorkspaceErrorKind::DatabaseFailed,
                "alias update worker failed",
            ))
        });
        deliver(&reply, result);
    });
}
fn resources(state: &DtoState, request: Prepared<ResourceQueryDto, Vec<ResourceInfoDto>>) {
    if let Err(failure) = client(state, request.ticket.connection) {
        reject(request, failure);
        return;
    }
    let Some(roots) = state.roots.clone() else {
        reject(
            request,
            error(
                "ResourceQueryUnavailable",
                "resource roots are not configured",
            ),
        );
        return;
    };
    let guard = state.lifetime.track();
    tokio::spawn(async move {
        let _guard = guard;
        let input = request.input;
        let result = tokio::task::spawn_blocking(move || {
            let query = address::ResourceQuery {
                resource_type: input.resource_type,
                scope: input.scope,
                name: input.name,
            };
            let files = address::query_resources(&roots, &query)
                .map_err(|_| error("ResourceReadFailed", "unable to read resource directories"))?;
            files
                .into_iter()
                .map(|file| {
                    let path = file
                        .path
                        .to_str()
                        .ok_or_else(|| error("ResourceReadFailed", "resource path is not UTF-8"))?
                        .to_owned();
                    let tool_path = file
                        .tool_path
                        .map(|path| {
                            path.to_str().map(str::to_owned).ok_or_else(|| {
                                error("ResourceReadFailed", "resource tool path is not UTF-8")
                            })
                        })
                        .transpose()?;
                    Ok(ResourceInfoDto {
                        address: file.address.to_string(),
                        resource_type: file.address.kind,
                        scope: file.address.scope,
                        name: file.address.name,
                        tag: file.address.tag,
                        path,
                        tool_path,
                    })
                })
                .collect::<Result<Vec<_>, ProtocolErrorDto>>()
        })
        .await
        .unwrap_or_else(|_| Err(error("ResourceReadFailed", "resource query worker failed")));
        deliver(&request.reply, result);
    });
}
fn model_config<
    T: Send + 'static,
    R: Send + 'static,
    F: Future<Output = Result<R, ProtocolErrorDto>> + Send + 'static,
>(
    state: &DtoState,
    request: Prepared<T, R>,
    operation: impl FnOnce(crate::probes::ModelConfigView, T) -> F + Send + 'static,
) {
    if let Err(e) = client(state, request.ticket.connection) {
        reject(request, e);
        return;
    }
    let Some(source) = state.models.clone() else {
        reject(
            request,
            error(
                "ModelConfigMissing",
                "model configuration file is unavailable",
            ),
        );
        return;
    };
    let guard = state.lifetime.track();
    tokio::spawn(async move {
        let _guard = guard;
        deliver(&request.reply, operation(source, request.input).await);
    });
}
fn records<T: Send + 'static>(
    state: &DtoState,
    r: RecordRequest<T>,
    read: fn(
        &AgentStorage,
        RecordRange,
    ) -> Result<storage_core::RecordPage<T>, storage_core::StorageError>,
) {
    let prepared = client(state, r.ticket.connection)
        .and_then(|_| agent(state, &r.input.address))
        .and_then(|e| {
            state
                .agents
                .storage(e)
                .ok_or_else(|| error("StorageMissing", "Agent storage is missing"))
        });
    let storage = match prepared {
        Ok(v) => v,
        Err(e) => {
            reject(r, e);
            return;
        }
    };
    let range = RecordRange {
        before_sequence: r.input.before_sequence,
        after_sequence: r.input.after_sequence,
        limit: r.input.limit.unwrap_or(50),
    };
    let guard = state.lifetime.track();
    tokio::spawn(async move {
        let _guard = guard;
        let result = tokio::task::spawn_blocking(move || read(&storage, range))
            .await
            .unwrap_or_else(|e| {
                Err(storage_core::StorageError::new(
                    storage_core::StorageErrorKind::WorkerFailed,
                    e.to_string(),
                ))
            });
        deliver(&r.reply, result);
    });
}
pub(crate) fn handle_abort_control(world: &mut World, event: AbortTurnControl) {
    let Some(r) = event
        .request
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    let result = (|| {
        let state = world.get_resource::<DtoState>().expect("DTO state missing");
        client(state, r.ticket.connection)?;
        let entity = agent(state, &r.input.address)?;
        world
            .agent_abort_turn(entity, &r.input.turn)
            .map_err(|e| error(&format!("{:?}", e.kind), &e.message))?;
        if let Some(active) = world
            .get_component::<inference_core::ActiveInference>(entity)
            .and_then(|a| a.current.as_ref())
            .filter(|handle| handle.turn.as_deref() == Some(r.input.turn.as_str()))
        {
            active.cancel();
        }
        if let Some(tasks) = world.get_component::<tool_core::ToolTasks>(entity) {
            tasks.abort_unreturned(&r.input.turn);
        }
        Ok(())
    })();
    deliver(&r.reply, result);
}

fn page_fields<T>(
    address: String,
    page: storage_core::RecordPage<T>,
    convert: impl Fn(T) -> Value,
) -> Value {
    json!({"address":address,"records":page.records.into_iter().map(convert).collect::<Vec<_>>(),"next_before_sequence":page.next_before_sequence,"next_after_sequence":page.next_after_sequence})
}
fn prepare_request(
    state: &DtoState,
    connection: ConnectionId,
    message: ClientMessage,
    original: Value,
) -> Result<ReplyFuture, Value> {
    let route = original["type"].as_str().unwrap().to_owned();
    let id = message.id().to_owned();
    let response = if route.ends_with(".req") {
        format!("{}res", &route[..route.len() - 3])
    } else {
        format!("{route}.result")
    };
    let ticket = state.clients.claim(connection, &id).ok_or_else(|| {
        let mut reply = frame(
            &response,
            &id,
            Err(error("DuplicateRequest", "request id is already in flight")),
        );
        if response == "agent.usage.res" {
            reply["address"] = original["message"]["address"].clone();
        }
        reply
    })?;
    macro_rules! build {
        ($variant:ident,$input:expr,$out:ty,$err:ty,$project:expr) => {{
            let (event, waiter) = request::<_, $out, $err, _>(
                ticket,
                DtoPayload::$variant,
                $input,
                &response,
                $project,
                original,
            );
            dispatch_payload(state, event);
            Ok(waiter)
        }};
    }
    macro_rules! operation {
        ($input:ident, $action:expr) => {{
            let kind = serde_json::from_value(json!(response)).map_err(|_| Value::Null)?;
            let operation_id = id.clone();
            build!(
                AgentOperation,
                ($input.address, $action),
                OperationOutput,
                ProtocolErrorDto,
                move |output| match output {
                    OperationOutput::Host(output) =>
                        operation_result(kind, operation_id, output).map(ReplyBody::from),
                    OperationOutput::Messages(encoder) => encoder
                        .finish(kind, &operation_id)
                        .map(ReplyBody::Encoded)
                        .map_err(|_| error("ExecutionFailed", "invalid message result")),
                }
            )
        }};
    }
    let invalid = || {
        frame(
            &response,
            &id,
            Err(error("InvalidRequest", "invalid message operation")),
        )
    };
    let messages =
        |items: Vec<AgentMessageDto>| serde_json::from_value(json!(items)).map_err(|_| invalid());
    use GatewayAction::{Host, Message};
    match message {
        ClientMessage::ConnectionRegister { message, .. } => build!(
            ConnectionRegister,
            message,
            client_core::RegisteredClient,
            client_core::ClientError,
            |v| Ok(json!({"client":{"name":v.name,"client_type":v.client_type}}))
        ),
        ClientMessage::ModelConfigReq { .. } => {
            build!(ModelConfigReq, (), String, ProtocolErrorDto, |content| Ok(
                json!({"content":content})
            ))
        }
        ClientMessage::ModelConfigUpdate { message, .. } => {
            build!(ModelConfigUpdate, message, (), ProtocolErrorDto, minimal)
        }
        ClientMessage::ResourceReq { message, .. } => build!(
            ResourceReq,
            message,
            Vec<ResourceInfoDto>,
            ProtocolErrorDto,
            |resources| Ok(json!({"resources":resources}))
        ),
        ClientMessage::WorkspaceReq { .. } => {
            build!(
                WorkspaceReq,
                (),
                Vec<WorkspaceInfoDto>,
                ProtocolErrorDto,
                |v| Ok(json!({"workspaces":v}))
            )
        }
        ClientMessage::AgentUiReq { message, .. } => {
            let address = message.address.clone();
            build!(
                AgentUiReq,
                message,
                Option<Arc<agent_driver_core::DriverUiBundle>>,
                ProtocolErrorDto,
                move |value| {
                    let ui = crate::ui::project_agent_ui(value)?;
                    Ok(ServerMessage::AgentUiRes {
                        id,
                        success: true,
                        address,
                        ui,
                        error: None,
                    })
                }
            )
        }
        ClientMessage::AgentReq { .. } => {
            build!(AgentReq, (), Vec<AgentStateDto>, ProtocolErrorDto, |v| Ok(
                json!({"agents":v})
            ))
        }
        ClientMessage::WorkspaceCreate { message, .. } => {
            build!(
                WorkspaceCreate,
                message,
                Entity,
                workspace_core::WorkspaceError,
                minimal
            )
        }
        ClientMessage::WorkspaceDelete { message, .. } => {
            build!(
                WorkspaceDelete,
                message,
                (),
                workspace_core::WorkspaceError,
                minimal
            )
        }
        ClientMessage::WorkspaceRename { message, .. } => {
            build!(
                WorkspaceRename,
                message,
                (),
                workspace_core::WorkspaceError,
                minimal
            )
        }
        ClientMessage::AgentRename { message, .. } => {
            build!(
                AgentRename,
                message,
                (),
                workspace_core::WorkspaceError,
                minimal
            )
        }
        ClientMessage::AgentStart { message, .. } => build!(
            AgentStart,
            message,
            tool_core::ToolExecuteResponse,
            tool_core::ToolError,
            |response: tool_core::ToolExecuteResponse| {
                if response.failed {
                    return Err(error("ExecutionFailed", &response.content));
                }
                minimal(())
            }
        ),
        ClientMessage::AgentStop { message, .. } => {
            build!(AgentStop, message, (), agent_core::AgentError, minimal)
        }
        ClientMessage::AgentArchive { message, .. } => {
            build!(
                AgentArchive,
                message,
                (),
                workspace_core::WorkspaceError,
                minimal
            )
        }
        ClientMessage::AgentDatabaseUpgrade { message, .. } => {
            build!(
                AgentDatabaseUpgrade,
                message,
                (),
                workspace_core::WorkspaceError,
                minimal
            )
        }
        ClientMessage::AgentDriverSend { message: m, .. } => {
            operation!(m, Host(HostAction::DriverSend(m.value)))
        }
        ClientMessage::AgentMessageSend { message: m, .. } => {
            operation!(m, Host(HostAction::Send(messages(m.messages)?)))
        }
        ClientMessage::AgentEvaluate { message: m, .. } => {
            let expression = Expression::parse(&m.expression).map_err(|_| invalid())?;
            operation!(m, Message(MessageAction::Evaluate(expression)))
        }
        ClientMessage::AgentConfigGet { message: m, .. } => {
            operation!(m, Host(HostAction::ConfigGet))
        }
        ClientMessage::AgentConfigSet { message: m, .. } => operation!(
            m,
            Host(HostAction::ConfigSet {
                path: m.path,
                value: m.value
            })
        ),
        ClientMessage::AgentConfigDelete { message: m, .. } => {
            operation!(m, Host(HostAction::ConfigDelete { path: m.path }))
        }
        ClientMessage::AgentConfigRead { message: m, .. } => {
            operation!(m, Host(HostAction::ConfigRead))
        }
        ClientMessage::AgentConfigUpdate { message: m, .. } => operation!(
            m,
            Host(HostAction::ConfigUpdate {
                content: m.content,
                revision: m.revision,
            })
        ),
        ClientMessage::AgentWrapperSet { message: m, .. } => {
            operation!(m, Host(HostAction::SetWrapper(m.alias)))
        }
        ClientMessage::AgentModelSet { message: m, .. } => {
            operation!(m, Host(HostAction::SetModel(Value::Object(m.parameters))))
        }
        ClientMessage::AgentBlockCreate { message: m, .. } => {
            operation!(
                m,
                Host(HostAction::Create {
                    blocks: vec![m.block]
                })
            )
        }
        ClientMessage::AgentBlockSet { message: m, .. } => operation!(
            m,
            Host(HostAction::Set {
                block: m.block,
                messages: messages(m.messages)?
            })
        ),
        ClientMessage::AgentBlockAppend { message: m, .. } => operation!(
            m,
            Host(HostAction::Append {
                block: m.block,
                messages: messages(m.messages)?
            })
        ),
        ClientMessage::AgentBlockRead { message: m, .. } => {
            operation!(m, Host(HostAction::BlockRead { block: m.block }))
        }
        ClientMessage::AgentBlockEdit { message: m, .. } => operation!(
            m,
            Host(HostAction::BlockEdit {
                block: m.block,
                index: m.index,
                revision: m.revision,
                messages: messages(m.messages)?
            })
        ),
        ClientMessage::AgentBlockSnapshot { message: m, .. } => {
            operation!(m, Host(HostAction::Snapshot { name: m.name }))
        }
        ClientMessage::AgentBlockSnapshots { message: m, .. } => {
            operation!(m, Host(HostAction::Snapshots))
        }
        ClientMessage::AgentBlockRestore { message: m, .. } => {
            operation!(m, Host(HostAction::Restore { id: m.id }))
        }
        ClientMessage::AgentTurnStart { message: m, .. } => {
            operation!(m, Host(HostAction::StartTurn))
        }
        ClientMessage::AgentTurnFinish { message: m, .. } => {
            operation!(m, Host(HostAction::FinishTurn(m.turn)))
        }
        ClientMessage::AgentToolImport { message: m, .. } => operation!(
            m,
            Host(HostAction::ImportTool {
                alias: m.alias,
                address: m.locator
            })
        ),
        ClientMessage::AgentToolCall { message: m, .. } => operation!(
            m,
            Message(MessageAction::Execute(
                Arc::new(Invocation::ToolCall { turn: m.turn }),
                messages(m.messages)?
            ))
        ),
        ClientMessage::AgentUsageReq { message, .. } => {
            build!(
                AgentUsageReq,
                message,
                storage_core::AgentTokenUsage,
                ProtocolErrorDto,
                |v| Ok(json!({"revision":v.revision,"usage":crate::records::usage_dto(v)}))
            )
        }
        ClientMessage::AgentTurnReq { message, .. } => {
            build!(
                AgentTurnReq,
                message,
                AgentTurnStateDto,
                ProtocolErrorDto,
                |v| Ok(json!({"state":v}))
            )
        }
        ClientMessage::AgentTaskReq { message, .. } => {
            build!(
                AgentTaskReq,
                message,
                AgentTaskStateDto,
                ProtocolErrorDto,
                |v| Ok(json!({"address":v.address,"tasks":v.tasks}))
            )
        }
        ClientMessage::AgentTurnAbort { message, .. } => {
            let (sender, receiver) = oneshot::channel();
            let req = Prepared {
                ticket: ticket.clone(),
                input: message,
                reply: Arc::new(Mutex::new(Some(sender))),
            };
            let future = async move {
                let result = receiver
                    .await
                    .unwrap_or_else(|_| Err(error("ReplyClosed", "control response lost")));
                let value = frame(
                    "agent.turn.abort.result",
                    &ticket.id,
                    result.map(|()| json!({})),
                );
                ReplyOutput {
                    value: value.into(),
                    request: original,
                }
            }
            .boxed();
            state.events.send_event(AbortTurnControl {
                request: Arc::new(Mutex::new(Some(req))),
            });
            Ok(future)
        }
        ClientMessage::AgentLogReq { message, .. } => {
            let address = message.address.clone();
            build!(
                AgentLogReq,
                message,
                storage_core::RecordPage<storage_core::StoredAgentLog>,
                storage_core::StorageError,
                move |v| Ok(page_fields(address, v, log_record))
            )
        }
    }
}
pub(crate) async fn workspace_file_handler(
    axum::extract::State(state): axum::extract::State<DtoState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    axum::extract::OriginalUri(uri): axum::extract::OriginalUri,
    method: axum::http::Method,
    path: Result<axum::extract::Path<(String, String)>, axum::extract::rejection::PathRejection>,
) -> axum::response::Response {
    use axum::{http::StatusCode as Status, response::IntoResponse};
    let run = async {
        let header = |name| {
            headers
                .get(name)
                .map(|value| {
                    value
                        .to_str()
                        .map(str::to_owned)
                        .map_err(|_| Status::FORBIDDEN)
                })
                .transpose()
        };
        state
            .ingress
            .evaluate(&config_core::IngressRequest {
                peer,
                origin: header("origin")?,
                host: header("host")?,
            })
            .map_err(|_| Status::FORBIDDEN)?;
        if state.lifetime.is_cancelled() {
            return Err(Status::SERVICE_UNAVAILABLE);
        }
        let raw = uri.path().as_bytes();
        let mut offset = 0;
        while offset < raw.len() {
            if raw[offset] == b'%' {
                if raw
                    .get(offset + 1)
                    .is_none_or(|byte| !byte.is_ascii_hexdigit())
                    || raw
                        .get(offset + 2)
                        .is_none_or(|byte| !byte.is_ascii_hexdigit())
                {
                    return Err(Status::BAD_REQUEST);
                }
                offset += 3;
            } else {
                offset += 1;
            }
        }
        let axum::extract::Path((workspace, path)) = path.map_err(|_| Status::BAD_REQUEST)?;
        address::Address::validate(&workspace).map_err(|_| Status::BAD_REQUEST)?;
        validate_workspace_file_path(&path)?;
        let (reply, rx) = async_runtime_plugin::Reply::channel();
        state
            .events
            .send_event(WorkspaceRootRequest { workspace, reply });
        let root = tokio::select! {
            biased;
            _=state.lifetime.cancelled()=>return Err(Status::SERVICE_UNAVAILABLE),
            root=rx=>root.map_err(|_|Status::SERVICE_UNAVAILABLE)??,
        };
        if state.lifetime.is_cancelled() {
            return Err(Status::SERVICE_UNAVAILABLE);
        }
        let head_only = method == axum::http::Method::HEAD;
        let download = uri
            .query()
            .is_some_and(|q| q.split('&').any(|field| field == "download=1"));
        // The worker owns the service guard even if the HTTP requester disconnects.
        let guard = state.lifetime.track();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            read_workspace_file(root, path, head_only, download)
        })
        .await
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?
    };
    match run.await {
        Ok(response) => response,
        Err(status) => status.into_response(),
    }
}

fn validate_workspace_file_path(path: &str) -> Result<(), axum::http::StatusCode> {
    use axum::http::StatusCode as Status;
    if path.is_empty()
        || path.starts_with('/')
        || path.contains(['\\', '\0'])
        || path.as_bytes().get(1) == Some(&b':')
    {
        return Err(Status::BAD_REQUEST);
    }
    for part in path.split('/') {
        if part == ".." {
            return Err(Status::FORBIDDEN);
        }
        if part.is_empty() || part == "." {
            return Err(Status::BAD_REQUEST);
        }
    }
    Ok(())
}

fn workspace_file_status(error: std::io::Error) -> axum::http::StatusCode {
    use axum::http::StatusCode as Status;
    match error.kind() {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => Status::NOT_FOUND,
        std::io::ErrorKind::PermissionDenied => Status::FORBIDDEN,
        _ => {
            #[cfg(unix)]
            if error.raw_os_error() == Some(libc::ELOOP) {
                return Status::FORBIDDEN;
            }
            Status::INTERNAL_SERVER_ERROR
        }
    }
}

#[cfg(unix)]
fn open_workspace_file(
    root: &std::path::Path,
    path: &str,
) -> Result<std::fs::File, axum::http::StatusCode> {
    use axum::http::StatusCode as Status;
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::OpenOptionsExt,
    };
    let mut parent = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(root)
        .map_err(workspace_file_status)?;
    let parts = path.split('/').collect::<Vec<_>>();
    for (index, part) in parts.iter().enumerate() {
        let name = std::ffi::CString::new(*part).map_err(|_| Status::BAD_REQUEST)?;
        let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
        // Inspect relative to the already open parent; never follow a symbolic link.
        let result = unsafe {
            libc::fstatat(
                parent.as_raw_fd(),
                name.as_ptr(),
                info.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if result != 0 {
            return Err(workspace_file_status(std::io::Error::last_os_error()));
        }
        // fstatat initialized the entire stat value on success.
        let mode = unsafe { info.assume_init() }.st_mode & libc::S_IFMT;
        if mode == libc::S_IFLNK {
            return Err(Status::FORBIDDEN);
        }
        let last = index + 1 == parts.len();
        if (last && mode != libc::S_IFREG) || (!last && mode != libc::S_IFDIR) {
            return Err(Status::NOT_FOUND);
        }
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if last { 0 } else { libc::O_DIRECTORY };
        // Each new descriptor is anchored to its parent and no-follow closes the stat/open race.
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(workspace_file_status(std::io::Error::last_os_error()));
        }
        // A successful openat transfers this fresh descriptor to File exactly once.
        parent = unsafe { std::fs::File::from_raw_fd(fd) };
    }
    if !parent.metadata().map_err(workspace_file_status)?.is_file() {
        return Err(Status::NOT_FOUND);
    }
    Ok(parent)
}

#[cfg(windows)]
fn open_workspace_file(
    root: &std::path::Path,
    path: &str,
) -> Result<std::fs::File, axum::http::StatusCode> {
    use axum::http::StatusCode as Status;
    use std::os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    };
    use windows_sys::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::{
                FILE_NON_DIRECTORY_FILE, FILE_SYNCHRONOUS_IO_NONALERT, NtOpenFile,
            },
        },
        Win32::{
            Foundation::{
                OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, RtlNtStatusToDosError,
                STATUS_FILE_IS_A_DIRECTORY, STATUS_REPARSE_POINT_ENCOUNTERED, UNICODE_STRING,
            },
            Storage::FileSystem::{
                FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_SHARE_DELETE,
                FILE_SHARE_READ, FILE_SHARE_WRITE,
            },
            System::IO::IO_STATUS_BLOCK,
        },
    };

    // Never interpret a URL segment as a drive, alternate stream or DOS alias.
    for segment in path.split('/') {
        let stem = segment
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        if segment.contains([':', '*', '?', '"', '<', '>', '|'])
            || segment.ends_with([' ', '.'])
            || segment.chars().any(char::is_control)
            || matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || stem
                .strip_prefix("COM")
                .or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|n| {
                    matches!(
                        n,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
        {
            return Err(Status::BAD_REQUEST);
        }
    }
    let directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(root)
        .map_err(workspace_file_status)?;
    let meta = directory.metadata().map_err(workspace_file_status)?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Status::FORBIDDEN);
    }
    // Open relative to the pinned directory in one operation. OBJ_DONT_REPARSE
    // covers every component, including intermediate junctions.
    let mut wide: Vec<u16> = path.replace('/', "\\").encode_utf16().collect();
    let bytes = u16::try_from(wide.len() * 2).map_err(|_| Status::BAD_REQUEST)?;
    let name = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: directory.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        ..Default::default()
    };
    let mut handle = std::ptr::null_mut();
    let mut io = IO_STATUS_BLOCK::default();
    // SAFETY: the directory, name, UTF-16 buffer and output storage outlive this synchronous open.
    let status = unsafe {
        NtOpenFile(
            &mut handle,
            FILE_GENERIC_READ,
            &attributes,
            &mut io,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )
    };
    if status == STATUS_REPARSE_POINT_ENCOUNTERED {
        return Err(Status::FORBIDDEN);
    }
    if status == STATUS_FILE_IS_A_DIRECTORY {
        return Err(Status::NOT_FOUND);
    }
    if status < 0 {
        // SAFETY: convert the NTSTATUS returned by NtOpenFile to its Win32 equivalent.
        let code = unsafe { RtlNtStatusToDosError(status) };
        return Err(workspace_file_status(std::io::Error::from_raw_os_error(
            code as i32,
        )));
    }
    // SAFETY: a successful NtOpenFile transfers one owned handle to File.
    let file = unsafe { std::fs::File::from_raw_handle(handle) };
    let metadata = file.metadata().map_err(workspace_file_status)?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Status::FORBIDDEN);
    }
    if !metadata.is_file() {
        return Err(Status::NOT_FOUND);
    }
    Ok(file)
}

fn read_workspace_file(
    root: PathBuf,
    path: String,
    head_only: bool,
    download: bool,
) -> Result<axum::response::Response, axum::http::StatusCode> {
    use axum::{
        body::Body,
        http::{StatusCode as Status, header},
    };
    validate_workspace_file_path(&path)?;
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (root, path, head_only, download);
        Err(Status::NOT_IMPLEMENTED)
    }
    #[cfg(any(unix, windows))]
    {
        let file = open_workspace_file(&root, &path)?;
        let length = file.metadata().map_err(workspace_file_status)?.len();
        let media_type = match std::path::Path::new(&path)
            .extension()
            .and_then(|value| value.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("png") => "image/png",
            Some("jpg" | "jpeg") => "image/jpeg",
            Some("gif") => "image/gif",
            Some("webp") => "image/webp",
            Some("avif") => "image/avif",
            Some("svg") => "image/svg+xml",
            Some("ico") => "image/x-icon",
            Some("bmp") => "image/bmp",
            Some("html" | "htm") => "text/html; charset=utf-8",
            Some("css") => "text/css; charset=utf-8",
            Some("js" | "mjs") => "text/javascript; charset=utf-8",
            Some("json") => "application/json",
            Some("txt" | "md" | "log" | "csv" | "lua" | "toml" | "yaml" | "yml" | "rs") => {
                "text/plain; charset=utf-8"
            }
            Some("pdf") => "application/pdf",
            Some("woff") => "font/woff",
            Some("woff2") => "font/woff2",
            Some("mp4") => "video/mp4",
            Some("mp3") => "audio/mpeg",
            _ => "application/octet-stream",
        };
        let body = if head_only {
            Body::empty()
        } else {
            let reader = tokio::io::AsyncReadExt::take(tokio::fs::File::from_std(file), length);
            Body::from_stream(tokio_util::io::ReaderStream::new(reader))
        };
        let mut response = axum::response::Response::builder();
        if download {
            // Explicit filename prevents browsers renaming text/plain files (e.g. .md to .txt).
            use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
            let name = path.rsplit('/').next().unwrap_or_default();
            const ENCODE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC.remove(b'.');
            let encoded = utf8_percent_encode(name, ENCODE);
            response = response.header(
                header::CONTENT_DISPOSITION,
                format!("attachment; filename*=UTF-8''{encoded}"),
            );
        }
        response
            .status(Status::OK)
            .header(header::CONTENT_TYPE, media_type)
            .header(header::CONTENT_LENGTH, length)
            .header(header::CACHE_CONTROL, "no-store")
            .header("x-content-type-options", "nosniff")
            .body(body)
            .map_err(|_| Status::INTERNAL_SERVER_ERROR)
    }
}

pub(crate) async fn ws_handler(
    axum::extract::State(state): axum::extract::State<DtoState>,
    axum::extract::ConnectInfo(peer): axum::extract::ConnectInfo<std::net::SocketAddr>,
    headers: axum::http::HeaderMap,
    upgrade: axum::extract::ws::WebSocketUpgrade,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let header = |name| -> Result<Option<String>, ()> {
        headers
            .get(name)
            .map(|value| value.to_str().map(str::to_owned).map_err(|_| ()))
            .transpose()
    };
    let (Ok(origin), Ok(host)) = (header("origin"), header("host")) else {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    };
    if state
        .ingress
        .evaluate(&config_core::IngressRequest { peer, origin, host })
        .is_err()
    {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    if state.lifetime.is_cancelled() {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Some((connection, outbound, cancel)) = state.clients.allocate() else {
        return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let guard = state.lifetime.track();
    let reservation = ConnectionReservation {
        state: state.clone(),
        connection,
    };
    upgrade
        .max_message_size(usize::MAX)
        .max_frame_size(usize::MAX)
        .on_upgrade(move |socket| async move {
            let _guard = guard;
            let _reservation = reservation;
            serve_connection(state, connection, socket, outbound, cancel).await;
        })
}
struct ConnectionReservation {
    state: DtoState,
    connection: ConnectionId,
}
impl Drop for ConnectionReservation {
    fn drop(&mut self) {
        self.state.clients.remove(self.connection);
        self.state.events.send_event(ClientDisconnected {
            connection_id: self.connection,
        });
    }
}

fn encode_response(value: ReplyBody) -> Option<String> {
    match value {
        ReplyBody::Encoded(text) => Some(text),
        ReplyBody::Typed(message) => encode_server_message(&message).ok(),
        ReplyBody::Json(value) => encode_server_message(&serde_json::from_value(value).ok()?).ok(),
    }
}
fn invalid_reply(text: &str) -> Option<Value> {
    let raw: Value = serde_json::from_str(text).ok()?;
    let kind = raw.get("type")?.as_str()?;
    let id = raw.get("id")?.as_str()?;
    if !valid_request_id(id) {
        return None;
    }
    if !matches!(
        kind,
        "log.req"
            | "log.append"
            | "connection.register"
            | "model.config.req"
            | "model.config.update"
            | "workspace.req"
            | "workspace.start"
            | "workspace.stop"
            | "workspace.restart"
            | "workspace.create"
            | "workspace.update"
            | "workspace.rename"
            | "workspace.delete"
            | "agent.req"
            | "agent.rename"
            | "agent.database.upgrade"
            | "agent.ui.req"
            | "agent.turn.req"
            | "agent.usage.req"
            | "agent.turn.abort"
            | "agent.task.req"
            | "agent.log.req"
    ) && serde_json::from_value::<AgentOperationResultKind>(json!(format!("{kind}.result")))
        .is_err()
    {
        return None;
    }
    let response = if kind.ends_with(".req") {
        format!("{}res", &kind[..kind.len() - 3])
    } else {
        format!("{kind}.result")
    };
    let mut result = frame(
        &response,
        id,
        Err(error("InvalidRequest", "invalid protocol request")),
    );
    if matches!(
        response.as_str(),
        "agent.task.res" | "agent.usage.res" | "agent.log.res" | "agent.ui.res"
    ) {
        result["address"] = json!(raw["message"]["address"].as_str().unwrap_or_default());
    }
    Some(result)
}
async fn serve_connection(
    state: DtoState,
    connection: ConnectionId,
    socket: axum::extract::ws::WebSocket,
    mut pushes: client_core::ClientReceiver,
    cancel: CancellationToken,
) {
    use axum::extract::ws::{CloseFrame, Message};
    use futures_util::SinkExt;
    let (mut writer, mut reader) = socket.split();
    let mut pending = FuturesUnordered::<ReplyFuture>::new();
    loop {
        let output = tokio::select! {
            biased;
            _=state.lifetime.cancelled()=>break,
            _=cancel.cancelled()=>break,
            response=pending.next(),if !pending.is_empty()=>{
                let Some(report)=response else{continue;};
                if let ReplyBody::Json(value) = &report.value {
                    trace_response(connection,&report.request,value);
                }
                match encode_response(report.value).ok_or(()) {
                    Ok(text)=>Some(Message::Text(text.into())),Err(_)=>Some(Message::Close(Some(CloseFrame{code:1007,reason:"invalid response".into()}))),
                }
            },
            frame=pushes.recv()=>match frame {
                Some(ClientFrame::Text(text))=>Some(Message::Text(text.into())),
                Some(ClientFrame::Binary(v))=>Some(Message::Binary(v.into())),
                Some(ClientFrame::Close{code,reason})=>Some(Message::Close(Some(CloseFrame{code,reason:reason.into()}))),None=>break,
            },
            incoming=reader.next()=>{
                match incoming {
                    Some(Ok(Message::Text(text)))=>if pending.len() >= 128 {Some(Message::Close(Some(CloseFrame{code:1008,reason:"too many pending requests".into()})))} else {match parse_routed_message(&text) {
                        Ok((message,original))=>{
                            match prepare_request(&state,connection,message,original.clone()) {
                                Ok(waiter) => pending.push(waiter),
                                Err(value) => pending.push(async move { ReplyOutput {value:value.into(),request:original} }.boxed()),
                            }
                            None
                        },
                        Err(error)=>{
                            let request=Value::Null;
                            if let Some(value)=invalid_reply(&text){pending.push(async move{ReplyOutput{value:value.into(),request}}.boxed());None}
                            else{let failure=json!({"success":false,"error":{"code":error.0.code,"message":error.0.message}});trace_response(connection,&request,&failure);Some(Message::Close(Some(CloseFrame{code:1007,reason:"invalid protocol request".into()})))}
                        },
                    }},
                    Some(Ok(Message::Ping(v)))=>Some(Message::Pong(v)),
                    Some(Ok(Message::Pong(_)))=>None,
                    Some(Ok(Message::Close(v)))=>Some(Message::Close(v)),
                    _=>break,
                }
            },
        };
        if let Some(output) = output {
            let close = matches!(output, Message::Close(_));
            if !matches!(
                tokio::time::timeout(Duration::from_secs(1), writer.send(output)).await,
                Ok(Ok(()))
            ) {
                break;
            }
            if close {
                break;
            }
        }
    }
    state.clients.remove(connection);
    pushes.close().await;
    let _ = tokio::time::timeout(
        Duration::from_millis(250),
        writer.send(Message::Close(None)),
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_database_upgrade_keeps_the_request_id_and_result_route() {
        let raw = r#"{"type":"agent.database.upgrade","id":"upgrade-1","message":{}}"#;
        let reply = invalid_reply(raw).unwrap();
        assert_eq!(reply["type"], "agent.database.upgrade.result");
        assert_eq!(reply["id"], "upgrade-1");
        assert_eq!(reply["success"], false);
        assert_eq!(reply["error"]["code"], "InvalidRequest");
        assert!(encode_response(reply.into()).is_some());
    }

    #[test]
    fn operation_projection_moves_block_data_and_rejects_invalid_results() {
        let data = json!({"revision":"a".repeat(64),"messages":[{
            "type":"user","content":"hi","extension":{"large":"x".repeat(1024 * 1024)}
        }]});
        let large = data["messages"][0]["extension"]["large"]
            .as_str()
            .unwrap()
            .as_ptr();
        let message = operation_result(
            AgentOperationResultKind::BlockRead,
            "r".into(),
            HostOutput::Value(data),
        )
        .unwrap();
        let ServerMessage::AgentOperationResult(result) = &message else {
            panic!()
        };
        let moved = result.data.as_ref().unwrap();
        assert_eq!(
            large,
            moved["messages"][0]["extension"]["large"]
                .as_str()
                .unwrap()
                .as_ptr()
        );
        let expected =
            json!({"type":"agent.block.read.result","id":"r","success":true,"data":moved})
                .to_string();
        assert!(encode_response(message.into()).unwrap() == expected);

        let invalid = operation_result(
            AgentOperationResultKind::Evaluate,
            "r".into(),
            HostOutput::Value(json!([{"type":"user","content":"x","extension":null}])),
        )
        .unwrap();
        assert!(encode_response(invalid.into()).is_none());
        assert!(encode_response(json!({"type":"agent.evaluate.result","id":"r","success":true,"data":[],"extra":null}).into()).is_none());
    }

    #[test]
    fn materialized_results_match_the_original_envelope() {
        for kind in [
            AgentOperationResultKind::Evaluate,
            AgentOperationResultKind::ToolCall,
        ] {
            let items = json!([{"type":"tool_call","tool_call_id":"1","tool_name":"test","failed":false,"content":"中文","data":[],"extension":{"type":"compact","value":"x".repeat(1024 * 1024)}}]);
            let expected = json!({"type":kind,"id":"r","success":true,"data":items}).to_string();
            let output = HostOutput::Message(serde_json::from_value(items).unwrap());
            let message = operation_result(kind, "r".into(), output).unwrap();
            assert!(encode_response(message.into()).unwrap() == expected);
        }
    }

    #[test]
    fn operation_error_summary_keeps_the_complete_original_report_in_details() {
        let message = format!("{} END-OF-COMPLETE-REPORT", "完整错误".repeat(300));
        let mut failure = MessageFailure::new("Failed", message);
        failure.details = Some(json!({"request_id":"original-request"}));
        let original = json!(failure);
        let error = operation_error(failure);
        assert!(error.message.len() <= 512);
        assert_eq!(error.details, Some(original));
        assert!(format!("{error:?}").contains("END-OF-COMPLETE-REPORT"));
    }
}
