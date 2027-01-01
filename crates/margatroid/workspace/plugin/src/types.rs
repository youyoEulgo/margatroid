use sekaio::Entity;
use std::path::PathBuf;
use workspace_core::{WorkspaceError, WorkspaceReply};
/// Returns the cleanup outcome and managed directory for the final deletion step.
#[derive(Clone, sekaio::Event)]
pub(crate) struct WorkspaceDeleteDrainResult {
    pub workspace: Entity,
    pub directory: PathBuf,
    pub reply: WorkspaceReply<()>,
    pub result: Result<(), WorkspaceError>,
}

/// Release pending work only after all open databases from this batch are installed.
#[derive(sekaio::Event)]
pub(crate) struct WorkspaceOpenBatchFinished {
    pub token: std::sync::Mutex<Option<workspace_core::WorkspaceWorkToken>>,
}
impl WorkspaceOpenBatchFinished {
    pub fn new(token: workspace_core::WorkspaceWorkToken) -> Self {
        Self {
            token: std::sync::Mutex::new(Some(token)),
        }
    }
}
