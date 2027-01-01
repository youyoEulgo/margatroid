use crate::handler;
use crate::types::{WorkspaceDeleteDrainResult, WorkspaceOpenBatchFinished};
use sekaio::World;
use workspace_core::*;

/// Scans managed directories and submits open workspace databases for startup.
#[sekaio::async_task(emits(StartWorkspace, WorkspaceOpenBatchFinished))]
enum LoadWorkspacesTask {}

/// Creates the workspace database and forwards the caller's reply channel to startup.
#[sekaio::async_task(emits(StartWorkspace, WorkspaceOpenBatchFinished))]
enum CreateWorkspaceTask {}

/// Cancels workspace tasks and waits for database activity to stop before deletion.
#[sekaio::async_task(emits(WorkspaceDeleteDrainResult))]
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

/// Admit creates, install opened databases, then settle and admit deletions.
#[sekaio::system(
    on(
        CreateWorkspace,
        StartWorkspace,
        WorkspaceOpenBatchFinished,
        WorkspaceDeleteDrainResult,
        DeleteWorkspace
    ),
    spawns(CreateWorkspaceTask, DeleteWorkspaceTask)
)]
pub fn workspace_lifecycle_system(w: &mut World) {
    for request in w.event_reader::<CreateWorkspace>() {
        handler::create_workspace(w, request.clone());
    }
    // Installation must precede token release, even during shutdown.
    let req: Vec<_> = w
        .event_reader::<StartWorkspace>()
        .into_iter()
        .cloned()
        .collect();
    for r in req {
        handler::start_workspace(w, r);
    }
    for completion in w.event_reader::<WorkspaceOpenBatchFinished>() {
        completion
            .token
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
    // Settle earlier cleanup before a new delete can claim the workspace.
    let results: Vec<_> = w
        .event_reader::<WorkspaceDeleteDrainResult>()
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
pub fn launch_workspace_driver_system(w: &mut World) {
    for request in w
        .event_reader::<StartWorkspaceAgent<tool_core::ToolExecuteResponse, tool_core::ToolError>>()
    {
        handler::start_agent(w, request.clone());
    }
}

/// Reserve Agent database upgrades before archival requests compete for the same node.
#[sekaio::system(
    on(UpgradeAgentDatabase, ArchiveAgent),
    spawns(UpgradeDatabaseTask, ArchiveAgentTask)
)]
pub fn agent_maintenance_system(w: &mut World) {
    for request in w.event_reader::<UpgradeAgentDatabase>() {
        handler::upgrade_database(w, request.clone());
    }
    for request in w.event_reader::<ArchiveAgent>() {
        handler::archive_agent(w, request.clone());
    }
}
