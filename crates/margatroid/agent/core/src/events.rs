use crate::{AgentError, AgentHandle};
use sekaio::{Entity, Event};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;

pub type AgentOperationReply = Arc<Mutex<Option<oneshot::Sender<Result<AgentHandle, AgentError>>>>>;
/// Requests an Agent bound to a parent task and a handle for tracking readiness.
#[derive(Clone, Debug, Event)]
pub struct StartAgent<P: Send + Sync + 'static> {
    pub workspace: Entity,
    pub parent: Entity,
    pub task_id: String,
    pub address: String,
    pub project_root: PathBuf,
    pub ui_path: PathBuf,
    pub persistence: P,
    pub reply: AgentOperationReply,
}
pub type AgentStopReply = Arc<Mutex<Option<oneshot::Sender<Result<(), AgentError>>>>>;
/// Requests shutdown of an Agent through its owning task.
#[derive(Clone, Debug, Event)]
pub struct StopAgent {
    pub entity: Entity,
    pub reply: AgentStopReply,
}
