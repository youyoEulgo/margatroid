mod components;
mod error;
mod events;
mod queue;
pub use queue::{AgentQueue, OperationPermit, OperationMode};
mod sync;
mod types;
pub use components::{Agent, AgentSessionPersistence};
use core_plugin::{Entity, World};
pub use error::{AgentError, AgentErrorKind};
pub use events::{AgentOperationReply, StartAgent, StopAgent};
use serde_json::Value;
pub use sync::{
    remove_agent, AgentObservationWait, AgentPublicUpdate, AgentUpdateContext, PublicModelInfo,
    PublicToolInfo,
};
pub use types::{
    AgentCloseFuture, AgentHandle, AgentReadyState, AgentReply, AgentState, AgentUpdateKind,
    AgentWakeSlot,
};

pub(crate) fn unique_id(prefix: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    static EPOCH: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    let epoch = EPOCH.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    });
    format!(
        "{prefix}:{}:{epoch}:{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}
pub trait WorldAgentExt {
    /// The caller must first authenticate the creator task execution in this World borrow.
    fn agent_set_sync_payload(
        &mut self,
        entity: Entity,
        payload: Option<Value>,
    ) -> Result<(), AgentError>;
    fn agent_notify(&mut self, entity: Entity, value: Value) -> Result<(), AgentError>;
    fn agent_state(&self, entity: Entity) -> Result<&AgentState, AgentError>;
    fn agent_ready(&mut self, entity: Entity) -> Result<(), AgentError>;
    fn agent_start_turn(&mut self, entity: Entity) -> Result<String, AgentError>;
    fn agent_finish_turn(&mut self, entity: Entity, turn: &str) -> Result<(), AgentError>;
    fn agent_abort_turn(&mut self, entity: Entity, turn: &str) -> Result<(), AgentError>;
    fn agent_set_turn(&mut self, entity: Entity, turn: Option<String>) -> Result<(), AgentError>;
    fn agent_set_session_extension(
        &mut self,
        entity: Entity,
        instance: &str,
        value: Option<String>,
    ) -> Result<(), AgentError>;
    fn agent_begin_close(&mut self, entity: Entity) -> Result<(), AgentError>;
}
fn missing() -> AgentError {
    AgentError::new(AgentErrorKind::AgentMissing, "Agent entity missing")
}
fn validate_public_json(value: &Value) -> Result<(), AgentError> {
    fn fits(value: &Value, remaining: usize) -> bool {
        match value {
            Value::Array(a) => remaining > 0 && a.iter().all(|v| fits(v, remaining - 1)),
            Value::Object(o) => remaining > 0 && o.values().all(|v| fits(v, remaining - 1)),
            _ => true,
        }
    }
    if !fits(value, 32) {
        return Err(AgentError::new(
            AgentErrorKind::InvalidRequest,
            "Agent JSON exceeds 32 nesting levels",
        ));
    }
    // Count escaped UTF-8 bytes without allocating a second copy of an oversized value.
    struct Budget(usize);
    impl std::io::Write for Budget {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(bytes.len())
                .ok_or(std::io::ErrorKind::WriteZero)?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Budget(64 * 1024), value)
        .map_err(|_| AgentError::new(AgentErrorKind::InvalidRequest, "Agent JSON exceeds 64 KiB"))
}

fn public_context(world: &World, entity: Entity) -> Result<AgentUpdateContext, AgentError> {
    if *world.agent_state(entity)? == AgentState::Closing {
        return Err(AgentError::new(
            AgentErrorKind::StateRejected,
            "Agent is closing",
        ));
    }
    let context = world.get_resource::<AgentUpdateContext>();
    context.cloned().ok_or_else(|| {
        AgentError::new(AgentErrorKind::StateRejected, "update context missing")
    })
}

impl WorldAgentExt for World {
    fn agent_set_sync_payload(
        &mut self,
        entity: Entity,
        payload: Option<Value>,
    ) -> Result<(), AgentError> {
        let context = public_context(self, entity)?;
        if let Some(value) = &payload {
            validate_public_json(value)?;
        }
        let agent = self
            .get_component_mut::<Agent>(entity)
            .ok_or_else(missing)?;
        if agent.sync_payload != payload {
            agent.sync_payload = payload.clone();
            context.update_public(entity, AgentPublicUpdate::SyncPayload(payload));
        }
        Ok(())
    }
    fn agent_notify(&mut self, entity: Entity, value: Value) -> Result<(), AgentError> {
        let context = public_context(self, entity)?;
        validate_public_json(&value)?;
        context.update_public(entity, AgentPublicUpdate::Notification(value));
        Ok(())
    }
    fn agent_set_session_extension(
        &mut self,
        e: Entity,
        instance: &str,
        value: Option<String>,
    ) -> Result<(), AgentError> {
        let agent = self.get_component_mut::<Agent>(e).ok_or_else(missing)?;
        if agent.instance() != instance || agent.state() == AgentState::Closing {
            return Err(AgentError::new(
                AgentErrorKind::StateRejected,
                "session extension requires the active Agent instance",
            ));
        }
        let changed = agent.session_extension != value;
        if changed {
            if let Some(persist) = &agent.session_persistence {
                persist(value.as_deref())?;
            }
            agent.session_extension = value;
            sync::publish_changed(self, e);
        }
        Ok(())
    }
    fn agent_state(&self, e: Entity) -> Result<&AgentState, AgentError> {
        self.get_component::<Agent>(e)
            .map(|a| &a.state)
            .ok_or_else(missing)
    }
    fn agent_ready(&mut self, e: Entity) -> Result<(), AgentError> {
        let changed = self
            .get_component_mut::<Agent>(e)
            .ok_or_else(missing)?
            .mark_ready()?;
        if changed {
            sync::publish_changed(self, e);
        }
        Ok(())
    }
    fn agent_set_turn(&mut self, e: Entity, turn: Option<String>) -> Result<(), AgentError> {
        let changed = self
            .get_component_mut::<Agent>(e)
            .ok_or_else(missing)?
            .set_turn(turn)?;
        if changed {
            sync::publish_changed(self, e);
        }
        Ok(())
    }
    fn agent_start_turn(&mut self, e: Entity) -> Result<String, AgentError> {
        let a = self.get_component::<Agent>(e).ok_or_else(missing)?;
        if a.state() != AgentState::Running {
            return Err(AgentError::new(
                AgentErrorKind::StateRejected,
                "turn requires a running Agent",
            ));
        }
        if let Some(turn) = a.turn() {
            return Ok(turn.clone());
        }
        let turn = unique_id("turn");
        self.agent_set_turn(e, Some(turn.clone()))?;
        Ok(turn)
    }
    fn agent_finish_turn(&mut self, e: Entity, turn: &str) -> Result<(), AgentError> {
        let a = self.get_component::<Agent>(e).ok_or_else(missing)?;
        if turn.is_empty()
            || a.state() != AgentState::Running
            || a.turn().as_deref().is_some_and(|current| current != turn)
        {
            return Err(AgentError::new(
                AgentErrorKind::StateRejected,
                "turn does not match current Agent",
            ));
        }
        self.agent_set_turn(e, None)
    }
    fn agent_abort_turn(&mut self, e: Entity, turn: &str) -> Result<(), AgentError> {
        if turn.is_empty()
            || self
                .get_component::<Agent>(e)
                .ok_or_else(missing)?
                .turn()
                .as_deref()
                != Some(turn)
        {
            return Err(AgentError::new(
                AgentErrorKind::StateRejected,
                "turn does not match current Agent",
            ));
        }
        self.agent_set_turn(e, None)
    }
    fn agent_begin_close(&mut self, e: Entity) -> Result<(), AgentError> {
        let changed = self
            .get_component_mut::<Agent>(e)
            .ok_or_else(missing)?
            .begin_close();
        if changed {
            sync::publish_changed(self, e);
        }
        Ok(())
    }
}
