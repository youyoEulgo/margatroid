//! Task submission handles and one-shot replies for Sekaio applications.

mod error;

pub use error::AsyncRuntimeError;

use crate::Resource;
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

    #[cfg(feature = "inspector")]
    pub use crate::{FlowSource, Resource, TaskInfo, TaskSnapshot, TaskSource, TaskState};

    pub type Task = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

    pub trait Submission: Send + Sync {
        fn submit(&self, task: Task) -> Result<(), AsyncRuntimeError>;
        fn snapshot(&self) -> AsyncRuntimeSnapshot;

        fn submit_named(&self, _name: &'static str, task: Task) -> Result<(), AsyncRuntimeError> {
            self.submit(task)
        }

        #[cfg(feature = "inspector")]
        fn submit_tracked(
            &self,
            name: &'static str,
            task: Task,
            _flow: Option<&FlowSource>,
        ) -> Result<(), AsyncRuntimeError> {
            self.submit_named(name, task)
        }

        #[cfg(feature = "inspector")]
        fn task_source(&self) -> Option<TaskSource> {
            None
        }
    }

    pub fn handle(submission: Arc<dyn Submission>) -> AsyncRuntimeHandle {
        AsyncRuntimeHandle(
            submission,
            #[cfg(feature = "inspector")]
            Default::default(),
        )
    }
}

/// Submission and observation only. All clones share one admission gate.
#[derive(Clone)]
pub struct AsyncRuntimeHandle(
    Arc<dyn backend::Submission>,
    #[cfg(feature = "inspector")] Arc<std::sync::OnceLock<crate::FlowSource>>,
);

impl Resource for AsyncRuntimeHandle {
    #[cfg(feature = "inspector")]
    fn __sekaio_attach_flow(&mut self, flow: &crate::FlowSource) {
        // Bind pre-existing clones on first insertion. Inserting a clone into
        // another world must not redirect submissions from the original world.
        if let Err(flow) = self.1.set(flow.clone()) {
            self.1 = Arc::new(std::sync::OnceLock::from(flow));
        }
    }

    #[cfg(feature = "inspector")]
    fn __sekaio_tasks(&self) -> Option<crate::TaskSource> {
        self.0.task_source()
    }
}

impl AsyncRuntimeHandle {
    /// Submit an owned future. The caller owns its context and any result delivery.
    pub fn spawn(
        &self,
        task: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), AsyncRuntimeError> {
        #[cfg(feature = "inspector")]
        {
            let name = std::any::type_name_of_val(&task);
            // Nested async blocks can append several compiler-generated scopes.
            let name = name.split_once("::{{").map_or(name, |(path, _)| path);
            self.spawn_named(name, task)
        }
        #[cfg(not(feature = "inspector"))]
        self.0.submit(Box::pin(task))
    }

    /// Submit with an explicit inspector label. Available without the inspector too.
    pub fn spawn_named(
        &self,
        name: &'static str,
        task: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), AsyncRuntimeError> {
        #[cfg(feature = "inspector")]
        {
            self.0.submit_tracked(name, Box::pin(task), self.1.get())
        }
        #[cfg(not(feature = "inspector"))]
        self.0.submit_named(name, Box::pin(task))
    }

    pub fn snapshot(&self) -> AsyncRuntimeSnapshot {
        self.0.snapshot()
    }

    pub fn state(&self) -> AsyncRuntimeState {
        self.snapshot().state
    }
}
