use margatroid_protocol::*;
use sekaio::{Entity, Event, Resource};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;

/// Shares client connections, query views, and execution access across HTTP and WebSocket handlers.
#[derive(Clone, Resource)]
pub(crate) struct DtoState {
    pub gateway: execution_core::ExecutionGateway,
    pub addresses: Arc<address::AddressIndex>,
    pub agents: crate::probes::AgentQueries,
    pub workspaces: crate::WorkspaceSyncBinding,
    pub roots: Option<address::ResourceRoots>,
    pub models: Option<crate::probes::ModelConfigView>,
    pub events: sekaio_runtime_core::RuntimeEventSender,
    pub ingress: config_core::IngressPolicy,
    pub clients: Clients,
    pub lifetime: axum_core::AxumLifetime,
}

/// Asks the World to resolve a Workspace address to its project root.
#[derive(Event)]
pub(crate) struct WorkspaceRootRequest {
    pub workspace: String,
    pub reply: sekaio_async_runtime_core::Reply<Result<std::path::PathBuf, axum::http::StatusCode>>,
}

/// Hands refreshed model routes to the World and requests acknowledgment before client sync.
#[derive(Clone, Event)]
pub(crate) struct ModelRoutesLoaded {
    pub routes: inference_core::ModelRoutes,
    pub reply: sekaio_async_runtime_core::Reply<()>,
}

pub(crate) type Ticket = client_core::RequestTicket;
pub(crate) type PreparedReply<R, E> = Arc<Mutex<Option<oneshot::Sender<Result<R, E>>>>>;
pub(crate) struct Prepared<T, R, E = ProtocolErrorDto> {
    pub ticket: Arc<Ticket>,
    pub input: T,
    pub reply: PreparedReply<R, E>,
}
pub(crate) enum GatewayAction {
    Host(execution_core::HostAction),
    Message(execution_core::MessageAction),
}
pub(crate) enum OperationOutput {
    Host(execution_core::HostOutput),
    Messages(MessageResultEncoder),
}
pub(crate) type AgentOperation = Prepared<(String, GatewayAction), OperationOutput>;
pub(crate) enum DtoPayload {
    ConnectionRegister(
        Prepared<RegisterConnectionDto, client_core::RegisteredClient, client_core::ClientError>,
    ),
    ResourceReq(Prepared<ResourceQueryDto, Vec<ResourceInfoDto>>),
    WorkspaceCreate(Prepared<WorkspaceCreateDto, Entity, workspace_core::WorkspaceError>),
    WorkspaceDelete(Prepared<WorkspaceTargetDto, (), workspace_core::WorkspaceError>),
    WorkspaceRename(Prepared<WorkspaceRenameDto, (), workspace_core::WorkspaceError>),
    AgentRename(Prepared<AgentRenameDto, (), workspace_core::WorkspaceError>),
    AgentStart(Prepared<AgentStartInputDto, tool_core::ToolExecuteResponse, tool_core::ToolError>),
    AgentStop(Prepared<AgentTargetDto, (), agent_core::AgentError>),
    AgentArchive(Prepared<AgentArchiveInputDto, (), workspace_core::WorkspaceError>),
    AgentDatabaseUpgrade(
        Prepared<AgentDatabaseUpgradeInputDto, (), workspace_core::WorkspaceError>,
    ),
    AgentOperation(AgentOperation),
    AgentUiReq(Prepared<AgentTargetDto, Option<Arc<agent_driver_core::DriverUiBundle>>>),
    WorkspaceReq(Prepared<(), Vec<WorkspaceInfoDto>>),
    AgentReq(Prepared<(), Vec<AgentStateDto>>),
    AgentUsageReq(Prepared<AgentTargetDto, storage_core::AgentTokenUsage>),
    AgentTurnReq(Prepared<AgentTargetDto, AgentTurnStateDto>),
    AgentTaskReq(Prepared<AgentTargetDto, AgentTaskStateDto>),
    ModelConfigReq(Prepared<(), String>),
    ModelConfigUpdate(Prepared<ModelConfigUpdateDto, ()>),
    AgentLogReq(RecordRequest<storage_core::StoredAgentLog>),
}
pub(crate) type RecordRequest<T> =
    Prepared<AgentRecordsQueryDto, storage_core::RecordPage<T>, storage_core::StorageError>;
/// Requests cancellation of a turn, its matching inference, and unreturned tool tasks.
#[derive(Clone, Event)]
pub(crate) struct AbortTurnControl {
    pub request: Arc<Mutex<Option<Prepared<AgentTurnAbortDto, ()>>>>,
}
#[derive(Clone, Debug)]
pub(crate) struct DtoAsyncError(pub String);
/// Owns per-Agent record and UI watches so they can be stopped or replaced.
#[derive(Default, Resource)]
pub(crate) struct SyncObservations {
    pub records: BTreeMap<Entity, RecordWatchSlot>,
    pub ui: BTreeMap<Entity, UiWatchSlot>,
}
pub(crate) struct RecordWatchSlot {
    pub usage: client_core::SyncContext<storage_core::AgentTokenUsage>,
    pub completion: Arc<crate::monitor::MonitorCompletion>,
    pub storage: storage_core::AgentStorage,
    pub cancel: tokio_util::sync::CancellationToken,
    pub active: Arc<std::sync::atomic::AtomicBool>,
}
impl Drop for RecordWatchSlot {
    fn drop(&mut self) {
        self.usage.close();
        self.active
            .store(false, std::sync::atomic::Ordering::Release);
        self.cancel.cancel();
    }
}
pub(crate) struct RecordMonitorContext {
    pub storage: storage_core::AgentStorage,
    pub address: String,
    pub clients: client_core::Clients,
    pub targets: Arc<[client_core::ClientSelector]>,
    pub active: Arc<std::sync::atomic::AtomicBool>,
    pub changes: storage_core::RecordChanges,
    pub position: storage_core::RecordWatermarks,
    pub cancel: tokio_util::sync::CancellationToken,
    pub lifetime: axum_core::AxumLifetime,
}
pub(crate) use client_core::Clients;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UiDeliveryKey {
    Initializing,
    Missing,
    Ready(String),
    Failed { code: String, message: String },
}
#[derive(Clone)]
pub(crate) struct UiDelivery {
    pub key: UiDeliveryKey,
    pub frame: Arc<str>,
}
pub(crate) struct UiWatchSlot {
    pub completion: Arc<crate::monitor::MonitorCompletion>,
    pub ui_path: std::path::PathBuf,
    pub address: String,
    pub watch: agent_driver_core::DriverUiWatch,
    pub sync: client_core::SyncContext<UiDelivery>,
}
impl Drop for UiWatchSlot {
    fn drop(&mut self) {
        self.sync.close();
        self.watch.cancel();
    }
}
pub(crate) struct UiMonitorContext {
    pub completion: crate::monitor::MonitorCompletionGuard,
    pub monitor: agent_driver_core::DriverUiMonitor,
    pub watch: agent_driver_core::DriverUiWatch,
    pub lifetime: axum_core::AxumLifetime,
    pub guard: axum_core::AxumWorkGuard,
}
