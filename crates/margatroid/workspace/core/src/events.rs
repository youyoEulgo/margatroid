use crate::{WorkspaceDatabase, WorkspaceError};
use sekaio::{Entity, Event};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;

pub type WorkspaceReply<T> = Arc<Mutex<Option<oneshot::Sender<Result<T, WorkspaceError>>>>>;
pub type WorkspaceAgentReply<R, E> = Arc<Mutex<Option<oneshot::Sender<Result<R, E>>>>>;

/// Requests a new workspace database and the resulting workspace entity.
#[derive(Clone, Debug, Event)]
pub struct CreateWorkspace {
    pub address: String,
    pub alias: String,
    pub project_root: PathBuf,
    pub reply: WorkspaceReply<Entity>,
}
/// Supplies an open database and its metadata for workspace installation.
#[derive(Clone, Debug, Event)]
pub struct StartWorkspace {
    pub address: String,
    pub alias: String,
    pub project_root: PathBuf,
    pub database: WorkspaceDatabase,
    pub reply: Option<WorkspaceReply<Entity>>,
    /// Only the last installation in a tracked batch carries this guard.
    pub batch_end: Option<WorkspaceBatchEnd>,
}

/// Event snapshots can outlive installation. Release the guard explicitly once.
#[derive(Clone, Debug)]
pub struct WorkspaceBatchEnd(Arc<Mutex<Option<crate::WorkspaceWorkToken>>>);

impl WorkspaceBatchEnd {
    pub fn new(work: crate::WorkspaceWorkToken) -> Self {
        Self(Arc::new(Mutex::new(Some(work))))
    }

    pub fn finish(self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

/// Requests removal of a workspace entity and its managed data directory.
#[derive(Clone, Debug, Event)]
pub struct DeleteWorkspace {
    pub workspace: Entity,
    pub reply: WorkspaceReply<()>,
}
/// Requests an Agent start using a saved node or a new Driver path and arguments.
#[derive(Debug, Event)]
pub enum StartWorkspaceAgent<R, E> {
    Existing {
        workspace: Entity,
        node_name: String,
        reply: WorkspaceAgentReply<R, E>,
    },
    New {
        workspace: Entity,
        tool_path: PathBuf,
        arguments: serde_json::Value,
        reply: WorkspaceAgentReply<R, E>,
    },
}
impl<R, E> Clone for StartWorkspaceAgent<R, E> {
    fn clone(&self) -> Self {
        match self {
            Self::Existing {
                workspace,
                node_name,
                reply,
            } => Self::Existing {
                workspace: *workspace,
                node_name: node_name.clone(),
                reply: reply.clone(),
            },
            Self::New {
                workspace,
                tool_path,
                arguments,
                reply,
            } => Self::New {
                workspace: *workspace,
                tool_path: tool_path.clone(),
                arguments: arguments.clone(),
                reply: reply.clone(),
            },
        }
    }
}
/// Requests archival of a workspace Agent by node name.
#[derive(Clone, Debug, Event)]
pub struct ArchiveAgent {
    pub workspace: Entity,
    pub node_name: String,
    pub reply: WorkspaceReply<()>,
}

/// Requests a database upgrade between specified versions for a stopped Agent.
#[derive(Clone, Debug, Event)]
pub struct UpgradeAgentDatabase {
    pub workspace: Entity,
    pub agent_id: String,
    pub from_version: i64,
    pub to_version: i64,
    pub reply: WorkspaceReply<()>,
}
