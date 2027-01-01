mod error;

pub use error::AsyncRuntimeError;

use sekaio_core::Resource;
use std::future::Future;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

/// A single reply shared by readers of one event. Only the first send can succeed.
pub struct Reply<T>(Arc<Mutex<Option<oneshot::Sender<T>>>>);

impl<T> Clone for Reply<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Reply<T> {
    pub fn new(sender: oneshot::Sender<T>) -> Self {
        Self(Arc::new(Mutex::new(Some(sender))))
    }
    pub fn channel() -> (Self, oneshot::Receiver<T>) {
        let (sender, receiver) = oneshot::channel();
        (Self::new(sender), receiver)
    }
    pub fn send(&self, value: T) -> Result<(), T> {
        let sender = self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        match sender {
            Some(sender) => sender.send(value),
            None => Err(value),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsyncRuntimeState {
    Running,
    Draining,
    Closed,
}

/// Point-in-time accounting for directly submitted futures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AsyncRuntimeSnapshot {
    pub state: AsyncRuntimeState,
    pub queued_tasks: usize,
    /// Tasks in the JoinSet, including finished tasks awaiting reap.
    pub active_tasks: usize,
    pub submitted_tasks: u64,
    /// Normally returned tasks, excluding panics.
    pub completed_tasks: u64,
    pub panicked_tasks: u64,
}

/// Executor integration boundary. Handles never own the executor thread.
#[doc(hidden)]
pub mod backend {
    use super::*;
    use std::pin::Pin;

    pub type Task = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

    pub trait Submission: Send + Sync {
        fn submit(&self, task: Task) -> Result<(), AsyncRuntimeError>;
        fn snapshot(&self) -> AsyncRuntimeSnapshot;
    }

    pub fn handle(submission: Arc<dyn Submission>) -> AsyncRuntimeHandle {
        AsyncRuntimeHandle(submission)
    }
}

/// Submission and observation only. All clones share one admission gate.
#[derive(Clone)]
pub struct AsyncRuntimeHandle(Arc<dyn backend::Submission>);

impl Resource for AsyncRuntimeHandle {}

impl AsyncRuntimeHandle {
    /// Submit an owned future. The caller owns its context and any result delivery.
    pub fn spawn(
        &self,
        task: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), AsyncRuntimeError> {
        self.0.submit(Box::pin(task))
    }

    pub fn snapshot(&self) -> AsyncRuntimeSnapshot {
        self.0.snapshot()
    }

    pub fn state(&self) -> AsyncRuntimeState {
        self.snapshot().state
    }
}
