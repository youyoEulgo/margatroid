use crate::{ExecutionSource, Expression, Invocation};
use sekaio::{Entity, Resource};
use margatroid_message::MessageSequence;
use serde_json::Value;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Debug)]
pub enum HostAction {
    Invoke {
        step: Invocation,
        input: crate::MessageInput,
    },
    Materialize(MessageSequence),
    BlockTransaction(Vec<crate::BlockOperation>),
    Send(MessageSequence),
    DriverSend(Value),
    SetSyncPayload(Option<Value>),
    Notify(Value),
    Create {
        blocks: Vec<String>,
    },
    BlockRead {
        block: String,
    },
    BlockEdit {
        block: String,
        index: u64,
        revision: String,
        messages: MessageSequence,
    },
    Set {
        block: String,
        messages: MessageSequence,
    },
    Append {
        block: String,
        messages: MessageSequence,
    },
    Insert {
        block: String,
        index: i64,
        messages: MessageSequence,
    },
    Remove {
        block: String,
        start: i64,
        end: i64,
    },
    Clear {
        block: String,
    },
    Move {
        from: String,
        to: String,
    },
    Take {
        block: String,
    },
    Snapshot {
        name: Option<String>,
    },
    Snapshots,
    Restore {
        id: u64,
    },
    ConfigRead,
    ConfigUpdate {
        content: String,
        revision: String,
    },
    ConfigGet,
    ConfigSet {
        path: String,
        value: Value,
    },
    ConfigDelete {
        path: String,
    },
    ConfigReset {
        path: String,
    },
    SetModel(Value),
    ImportTool {
        address: String,
        alias: String,
    },
    ImportWrapper {
        address: String,
        alias: String,
    },
    SetWrapper(Option<String>),
    StartTurn,
    FinishTurn(String),
    Ready,
}
#[derive(Clone, Debug)]
pub enum HostOutput {
    Message(MessageSequence),
    Value(Value),
}
pub struct HostCall {
    pub id: String,
    pub source: ExecutionSource,
    pub target: Entity,
    pub cancel: CancellationToken,
    pub action: HostAction,
    pub reply: oneshot::Sender<Result<HostOutput, MessageFailure>>,
}
fn next_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    format!(
        "message:{}:{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

pub enum MessageAction {
    Evaluate(Expression),
    Execute(Arc<Invocation>, MessageSequence),
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MessageFailure {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub kind: String,
    pub message: String,
    pub retryable: bool,
    pub details: Option<serde_json::Value>,
}
impl MessageFailure {
    pub fn new(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            request_id: None,
            kind: kind.into(),
            message: message.into(),
            retryable: false,
            details: None,
        }
    }
}
pub struct MessageCall {
    pub id: String,
    pub source: ExecutionSource,
    pub target: Entity,
    pub cancel: CancellationToken,
    pub action: MessageAction,
    pub reply: oneshot::Sender<Result<MessageSequence, MessageFailure>>,
}

/// Sends cancellable message and host calls to the execution plugin and awaits their replies.
#[derive(Clone, Resource)]
pub struct ExecutionGateway(
    Arc<dyn Fn(MessageCall) + Send + Sync>,
    Option<Arc<dyn Fn(HostCall) + Send + Sync>>,
);
impl ExecutionGateway {
    pub fn new(send: impl Fn(MessageCall) + Send + Sync + 'static) -> Self {
        Self(Arc::new(send), None)
    }
    pub fn with_host(mut self, send: impl Fn(HostCall) + Send + Sync + 'static) -> Self {
        self.1 = Some(Arc::new(send));
        self
    }
    pub async fn host(
        &self,
        source: ExecutionSource,
        target: Entity,
        cancel: CancellationToken,
        action: HostAction,
    ) -> Result<HostOutput, MessageFailure> {
        self.host_with_id(next_id(), source, target, cancel, action)
            .await
    }
    pub async fn host_with_id(
        &self,
        id: String,
        source: ExecutionSource,
        target: Entity,
        cancel: CancellationToken,
        action: HostAction,
    ) -> Result<HostOutput, MessageFailure> {
        let send = self
            .1
            .as_ref()
            .ok_or_else(|| MessageFailure::new("Unavailable", "host not installed"))?;
        if cancel.is_cancelled() {
            return Err(MessageFailure::new("Cancelled", "operation cancelled"));
        }
        let (reply, rx) = oneshot::channel();
        let child = cancel.child_token();
        let _guard = child.clone().drop_guard();
        send(HostCall {
            id,
            source,
            target,
            cancel: child,
            action,
            reply,
        });
        rx.await
            .map_err(|_| MessageFailure::new("CleanupFailed", "host reply lost"))?
    }
    pub async fn call(
        &self,
        source: ExecutionSource,
        target: Entity,
        cancel: CancellationToken,
        action: MessageAction,
    ) -> Result<MessageSequence, MessageFailure> {
        self.call_with_id(next_id(), source, target, cancel, action)
            .await
    }
    pub async fn call_with_id(
        &self,
        id: String,
        source: ExecutionSource,
        target: Entity,
        cancel: CancellationToken,
        action: MessageAction,
    ) -> Result<MessageSequence, MessageFailure> {
        if cancel.is_cancelled() {
            return Err(MessageFailure::new("Cancelled", "operation cancelled"));
        }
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
