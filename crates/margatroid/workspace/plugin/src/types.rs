use sekaio::Entity;
use std::path::PathBuf;
use workspace_core::{WorkspaceError, WorkspaceReply};
/// Returns the cleanup outcome and managed directory for the final deletion step.
#[derive(Clone, sekaio::Event)]
pub(crate) struct WorkspaceCleanupResult {
    pub workspace: Entity,
    pub directory: PathBuf,
    pub reply: WorkspaceReply<()>,
    pub result: Result<(), WorkspaceError>,
}

/// Holds a pending work token until the startup system processes workspace starts.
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
