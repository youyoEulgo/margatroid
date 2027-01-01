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
