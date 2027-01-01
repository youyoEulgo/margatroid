use crate::handler;
use crate::types::{WorkspaceCleanupResult, WorkspaceWorkCompleted};
use sekaio::World;
use workspace_core::*;

#[sekaio::async_task(emits(StartWorkspace, WorkspaceWorkCompleted))]
enum LoadWorkspacesTask {}

#[sekaio::async_task(emits(StartWorkspace, WorkspaceWorkCompleted))]
enum CreateWorkspaceTask {}

#[sekaio::async_task(emits(WorkspaceCleanupResult))]
enum DeleteWorkspaceTask {}

#[sekaio::async_task()]
enum ArchiveAgentTask {}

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
#[sekaio::system(on(CreateWorkspace), spawns(CreateWorkspaceTask))]
pub fn create_workspace_system(w: &mut World) {
    let req: Vec<_> = w
        .event_reader::<CreateWorkspace>()
        .into_iter()
        .cloned()
        .collect();
    for r in req {
        handler::create_workspace(w, r);
    }
}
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
    let completed: Vec<_> = w
        .event_reader::<WorkspaceWorkCompleted>()
        .into_iter()
        .cloned()
        .collect();
    for completion in completed {
        completion
            .token
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}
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
#[sekaio::system(
    on(StartWorkspaceAgent<tool_core::ToolExecuteResponse, tool_core::ToolError>),
    emits(tool_core::ToolExecuteRequest)
)]
pub fn start_agent_system(w: &mut World) {
    let req: Vec<_> = w
        .event_reader::<StartWorkspaceAgent<tool_core::ToolExecuteResponse, tool_core::ToolError>>()
        .into_iter()
        .cloned()
        .collect();
    for r in req {
        handler::start_agent(w, r);
    }
}
#[sekaio::system(on(ArchiveAgent), spawns(ArchiveAgentTask))]
pub fn archive_agent_system(w: &mut World) {
    let req: Vec<_> = w
        .event_reader::<ArchiveAgent>()
        .into_iter()
        .cloned()
        .collect();
    for r in req {
        handler::archive_agent(w, r);
    }
}
#[sekaio::system(on(UpgradeAgentDatabase), spawns(UpgradeDatabaseTask))]
pub fn upgrade_database_system(w: &mut World) {
    let requests: Vec<_> = w
        .event_reader::<UpgradeAgentDatabase>()
        .into_iter()
        .cloned()
        .collect();
    for request in requests {
        handler::upgrade_database(w, request);
    }
}
