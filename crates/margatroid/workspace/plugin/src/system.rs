use crate::handler;
use crate::types::{WorkspaceCleanupResult, WorkspaceWorkCompleted};
use sekaio::World;
use workspace_core::*;

/// Scans managed directories and submits open workspace databases for startup.
#[sekaio::async_task(emits(StartWorkspace, WorkspaceWorkCompleted))]
enum LoadWorkspacesTask {}

/// Creates the workspace database and forwards the caller's reply channel to startup.
#[sekaio::async_task(emits(StartWorkspace, WorkspaceWorkCompleted))]
enum CreateWorkspaceTask {}

/// Cancels workspace tasks and waits for database activity to stop before deletion.
#[sekaio::async_task(emits(WorkspaceCleanupResult))]
enum DeleteWorkspaceTask {}

/// Finishes the Agent's owning task if present, then archives the Agent.
#[sekaio::async_task()]
enum ArchiveAgentTask {}

/// Runs the Agent storage upgrade on a blocking worker and replies with the result.
#[sekaio::async_task()]
enum UpgradeDatabaseTask {}

/// Discover persisted workspaces once, including when shutdown drives the first tick.
#[sekaio::system(always, spawns(LoadWorkspacesTask))]
pub fn load_workspace_system(w: &mut World) {
    let config = w
        .get_resource::<WorkspaceConfig>()
        .expect("WorkspaceConfig missing");
    assert!(config.root.is_absolute(), "Workspace root must be absolute");
    handler::load_workspaces(w);
}
/// Schedules workspace creation and tracks pending work through startup.
#[sekaio::system(on(CreateWorkspace), spawns(CreateWorkspaceTask))]
pub fn create_workspace_system(w: &mut World) {
    for request in w.event_reader::<CreateWorkspace>() {
        handler::create_workspace(w, request.clone());
    }
}
/// Installs or reuses workspace entities before releasing completed work tokens.
#[sekaio::system(on(StartWorkspace, WorkspaceWorkCompleted))]
pub fn start_workspace_system(w: &mut World) {
    let req: Vec<_> = w
        .event_reader::<StartWorkspace>()
        .into_iter()
        .cloned()
        .collect();
    for r in req {
        handler::start_workspace(w, r);
    }
    for completion in w.event_reader::<WorkspaceWorkCompleted>() {
        completion
            .token
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}
/// Processes cleanup results before starting newly requested workspace deletions.
#[sekaio::system(
    on(WorkspaceCleanupResult, DeleteWorkspace),
    spawns(DeleteWorkspaceTask)
)]
pub fn delete_workspace_system(w: &mut World) {
    let results: Vec<_> = w
        .event_reader::<WorkspaceCleanupResult>()
        .into_iter()
        .cloned()
        .collect();
    for r in results {
        handler::delete_result(w, r);
    }
    let req: Vec<_> = w
        .event_reader::<DeleteWorkspace>()
        .into_iter()
        .cloned()
        .collect();
    for r in req {
        handler::delete_workspace(w, r);
    }
}
/// Validates Agent starts and forwards Driver paths and arguments to tool execution.
#[sekaio::system(
    on(StartWorkspaceAgent<tool_core::ToolExecuteResponse, tool_core::ToolError>),
    emits(tool_core::ToolExecuteRequest)
)]
pub fn start_agent_system(w: &mut World) {
    for request in w
        .event_reader::<StartWorkspaceAgent<tool_core::ToolExecuteResponse, tool_core::ToolError>>()
    {
        handler::start_agent(w, request.clone());
    }
}
/// Checks workspace and parent ownership before scheduling Agent archival.
#[sekaio::system(on(ArchiveAgent), spawns(ArchiveAgentTask))]
pub fn archive_agent_system(w: &mut World) {
    for request in w.event_reader::<ArchiveAgent>() {
        handler::archive_agent(w, request.clone());
    }
}
/// Checks that the Agent is stopped and reserves its node for the database upgrade.
#[sekaio::system(on(UpgradeAgentDatabase), spawns(UpgradeDatabaseTask))]
pub fn upgrade_database_system(w: &mut World) {
    for request in w.event_reader::<UpgradeAgentDatabase>() {
        handler::upgrade_database(w, request.clone());
    }
}
