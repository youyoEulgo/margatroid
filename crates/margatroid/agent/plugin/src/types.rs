use agent_core::{AgentError, AgentObservationWait};
use sekaio::{Entity, Event};
use sekaio_async_runtime_core::Reply;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// Coordinates shutdown, source cleanup, and entity removal with the World.
#[derive(Clone, Event)]
pub(crate) enum AgentCloseEvent {
    Begin {
        entity: Entity,
        control: Arc<CloseControl>,
    },
    CloseSources {
        entity: Entity,
        reply: Reply<Result<Vec<AgentObservationWait>, AgentError>>,
    },
    Remove {
        entity: Entity,
        reply: Reply<Result<(), AgentError>>,
    },
}

#[derive(Clone)]
pub(crate) enum CloseStatus {
    Idle,
    Running,
    Failed(AgentError),
    Closed,
}

pub(crate) struct CloseControl {
    pub status: Mutex<CloseStatus>,
    pub result: watch::Sender<CloseStatus>,
    // Observer waits survive a cancelled waiter and are drained by the independent supervisor.
    pub observations: Mutex<Vec<AgentObservationWait>>,
}
impl CloseControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            status: Mutex::new(CloseStatus::Idle),
            result: watch::channel(CloseStatus::Idle).0,
            observations: Mutex::new(Vec::new()),
        })
    }
}
