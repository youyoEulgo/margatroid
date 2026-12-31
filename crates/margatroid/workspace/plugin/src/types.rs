use sekaio::Entity;
use std::path::PathBuf;
use workspace_core::{WorkspaceError, WorkspaceReply};
#[derive(Clone, sekaio::Event)]
pub(crate) struct WorkspaceCleanupResult {
    pub workspace: Entity,
    pub directory: PathBuf,
    pub reply: WorkspaceReply<()>,
    pub result: Result<(), WorkspaceError>,
}

#[derive(Clone, sekaio::Event)]
pub(crate) struct WorkspaceWorkCompleted {
    pub token: std::sync::Arc<std::sync::Mutex<Option<workspace_core::WorkspaceWorkToken>>>,
}
impl WorkspaceWorkCompleted {
    pub fn new(token: workspace_core::WorkspaceWorkToken) -> Self {
        Self {
            token: std::sync::Arc::new(std::sync::Mutex::new(Some(token))),
        }
    }
}
