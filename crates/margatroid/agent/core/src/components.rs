use crate::{AgentError, AgentErrorKind, AgentReadyState, AgentState, AgentWakeSlot};
use sekaio::{Component, Entity};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::watch;

/// Commits an opaque session extension before the Agent changes its memory state.
pub type AgentSessionPersistence =
    Arc<dyn Fn(Option<&str>) -> Result<(), AgentError> + Send + Sync>;

/// Tracks an Agent's owning task, session, operation queue, and lifecycle state.
#[derive(Component)]
pub struct Agent {
    operations: crate::AgentQueue,
    memory_revision: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) workspace: Entity,
    pub(crate) parent: Entity,
    pub(crate) task_id: String,
    creator_execution_id: Option<String>,
    pub(crate) sync_payload: Option<serde_json::Value>,
    pub(crate) instance: String,
    pub(crate) project_root: PathBuf,
    pub(crate) state: AgentState,
    pub(crate) turn: Option<String>,
    pub(crate) session_identity: String,
    pub(crate) session_extension: Option<String>,
    pub(crate) session_persistence: Option<AgentSessionPersistence>,
    pub(crate) ready: watch::Sender<AgentReadyState>,
    pub(crate) wake: Arc<Mutex<AgentWakeSlot>>,
}
impl Agent {
    pub fn new(workspace: Entity, parent: Entity, task_id: String, project_root: PathBuf) -> Self {
        Self {
            operations: crate::AgentQueue::default(),
            memory_revision: Arc::default(),
            workspace,
            parent,
            task_id,
            creator_execution_id: None,
            sync_payload: None,
            instance: crate::unique_id("agent"),
            project_root,
            state: AgentState::Starting,
            turn: None,
            session_identity: crate::unique_id("session"),
            session_extension: None,
            session_persistence: None,
            ready: watch::channel(AgentReadyState::Pending).0,
            wake: Arc::new(Mutex::new(AgentWakeSlot::new())),
        }
    }
    pub fn memory_notifier(
        &self,
        owner: Entity,
        context: &crate::AgentUpdateContext,
    ) -> Arc<dyn Fn() + Send + Sync> {
        let context = context.scoped(owner);
        let revision = self.memory_revision.clone();
        Arc::new(move || {
            let value = revision.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
            context.update_public(owner, crate::AgentPublicUpdate::MemoryChanged(value));
        })
    }
    pub fn operations(&self) -> &crate::AgentQueue {
        &self.operations
    }
    pub fn workspace(&self) -> Entity {
        self.workspace
    }
    pub fn parent(&self) -> Entity {
        self.parent
    }
    pub fn task_id(&self) -> &str {
        &self.task_id
    }
    pub fn task_owner(&self) -> (Entity, &str) {
        (self.parent, &self.task_id)
    }
    /// Set from the task binding handle before publishing the Agent.
    pub fn with_creator_execution_id(mut self, execution_id: String) -> Self {
        self.creator_execution_id = Some(execution_id);
        self
    }
    pub fn creator_execution_id(&self) -> Option<&str> {
        self.creator_execution_id.as_deref()
    }
    pub fn sync_payload(&self) -> Option<serde_json::Value> {
        self.sync_payload.clone()
    }
    pub fn instance(&self) -> &str {
        &self.instance
    }
    pub fn project_root(&self) -> &std::path::Path {
        &self.project_root
    }
    pub fn state(&self) -> AgentState {
        self.state
    }
    pub fn turn(&self) -> &Option<String> {
        &self.turn
    }
    /// Installs restored session state and its commit callback before entity publication.
    pub fn with_session_state(
        mut self,
        identity: String,
        extension: Option<String>,
        persistence: AgentSessionPersistence,
    ) -> Self {
        self.session_identity = identity;
        self.session_extension = extension;
        self.session_persistence = Some(persistence);
        self
    }
    /// Stable cache identity, independent of this runtime instance.
    pub fn session_identity(&self) -> &str {
        &self.session_identity
    }
    pub fn session_extension(&self) -> Option<&str> {
        self.session_extension.as_deref()
    }
    pub fn ready_receiver(&self) -> watch::Receiver<AgentReadyState> {
        self.ready.subscribe()
    }
    pub fn wake_slot(&self) -> Arc<Mutex<AgentWakeSlot>> {
        self.wake.clone()
    }
    pub(crate) fn mark_ready(&mut self) -> Result<bool, AgentError> {
        match self.state {
            AgentState::Starting => {
                self.state = AgentState::Running;
                self.ready.send_replace(AgentReadyState::Ready);
                Ok(true)
            }
            AgentState::Running => Ok(false),
            AgentState::Closing => Err(AgentError::new(
                AgentErrorKind::StateRejected,
                "Agent is closing",
            )),
        }
    }
    pub(crate) fn set_turn(&mut self, turn: Option<String>) -> Result<bool, AgentError> {
        if self.state != AgentState::Running || turn.as_ref().is_some_and(|v| v.trim().is_empty()) {
            return Err(AgentError::new(
                AgentErrorKind::StateRejected,
                "turn requires a running Agent",
            ));
        }
        let changed = self.turn != turn;
        self.turn = turn;
        Ok(changed)
    }
    pub(crate) fn begin_close(&mut self) -> bool {
        self.operations.close();
        let changed = self.state != AgentState::Closing || self.turn.is_some();
        self.state = AgentState::Closing;
        self.turn = None;
        self.ready.send_replace(AgentReadyState::Closed);
        self.wake.lock().unwrap_or_else(|e| e.into_inner()).close();
        changed
    }
}
impl Drop for Agent {
    fn drop(&mut self) {
        self.operations.close();
        self.ready.send_replace(AgentReadyState::Closed);
        self.wake.lock().unwrap_or_else(|e| e.into_inner()).close();
    }
}
impl std::fmt::Debug for Agent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Agent")
            .field("workspace", &self.workspace)
            .field("parent", &self.parent)
            .field("task_id", &self.task_id)
            .field("instance", &self.instance)
            .field("project_root", &self.project_root)
            .field("state", &self.state)
            .field("turn", &self.turn)
            .field("session_identity", &self.session_identity)
            .field("session_extension", &self.session_extension)
            .field("ready", &self.ready)
            .field("wake", &self.wake)
            .finish_non_exhaustive()
    }
}
