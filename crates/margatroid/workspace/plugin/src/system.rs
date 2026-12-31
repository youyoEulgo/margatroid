use crate::handler;
use crate::types::{WorkspaceCleanupResult, WorkspaceWorkCompleted};
use sekaio::World;
use workspace_core::*;

/// Discover persisted workspaces once, including when shutdown drives the first tick.
#[sekaio::system(always)]
pub(crate) fn load_workspace_system(w: &mut World) {
    handler::load_workspaces(w);
}
#[sekaio::system(on(CreateWorkspace))]
pub(crate) fn create_workspace_system(w: &mut World) {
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
pub(crate) fn start_workspace_system(w: &mut World) {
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
#[sekaio::system(on(WorkspaceCleanupResult, DeleteWorkspace))]
pub(crate) fn delete_workspace_system(w: &mut World) {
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
#[sekaio::system(on(StartWorkspaceAgent<tool_core::ToolExecuteResponse, tool_core::ToolError>))]
pub(crate) fn start_agent_system(w: &mut World) {
    let req: Vec<_> = w
        .event_reader::<StartWorkspaceAgent<tool_core::ToolExecuteResponse, tool_core::ToolError>>()
        .into_iter()
        .cloned()
        .collect();
    for r in req {
        handler::start_agent(w, r);
    }
}
#[sekaio::system(on(ArchiveAgent))]
pub(crate) fn archive_agent_system(w: &mut World) {
    let req: Vec<_> = w
        .event_reader::<ArchiveAgent>()
        .into_iter()
        .cloned()
        .collect();
    for r in req {
        handler::archive_agent(w, r);
    }
}
#[sekaio::system(on(UpgradeAgentDatabase))]
pub(crate) fn upgrade_database_system(w: &mut World) {
    let requests: Vec<_> = w
        .event_reader::<UpgradeAgentDatabase>()
        .into_iter()
        .cloned()
        .collect();
    for request in requests {
        handler::upgrade_database(w, request);
    }
}
