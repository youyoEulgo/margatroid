use crate::{EffectStep, Expression, MclSource};
use core_plugin::{Entity, Resource};
use margatroid_message::Message;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub enum MessageAction {
    Evaluate(Expression),
    Execute(Arc<EffectStep>, Message),
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MessageFailure {
    pub kind: String,
    pub message: String,
    pub retryable: bool,
    pub details: Option<serde_json::Value>,
}
impl MessageFailure {
    pub fn new(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
            retryable: false,
            details: None,
        }
    }
}
pub struct MessageCall {
    pub id: String,
    pub source: MclSource,
    pub target: Entity,
    pub cancel: CancellationToken,
    pub action: MessageAction,
    pub reply: oneshot::Sender<Result<Message, MessageFailure>>,
}

#[derive(Clone)]
pub struct MessageGateway(Arc<dyn Fn(MessageCall) + Send + Sync>);
impl Resource for MessageGateway {}
impl MessageGateway {
    pub fn new(send: impl Fn(MessageCall) + Send + Sync + 'static) -> Self {
        Self(Arc::new(send))
    }
    pub async fn call(
        &self,
        source: MclSource,
        target: Entity,
        cancel: CancellationToken,
        action: MessageAction,
    ) -> Result<Message, MessageFailure> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if cancel.is_cancelled() {
            return Err(MessageFailure::new("Cancelled", "operation cancelled"));
        }
        let id = format!(
            "message:{}:{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let (reply, rx) = oneshot::channel();
        let child = cancel.child_token();
        let _cancel_on_drop = child.clone().drop_guard();
        (self.0)(MessageCall {
            id,
            source,
            target,
            cancel: child,
            action,
            reply,
        });
        rx.await
            .map_err(|_| MessageFailure::new("CleanupFailed", "message operation response lost"))?
    }
}
