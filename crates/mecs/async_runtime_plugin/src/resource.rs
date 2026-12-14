use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use tokio::sync::oneshot;

use core_plugin::Resource;
use tokio::sync::mpsc::UnboundedSender;

use crate::AsyncRuntimeError;

pub(crate) type ErasedExecutionTask = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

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

pub struct AsyncRuntimeHandle {
    sender: Option<UnboundedSender<ErasedExecutionTask>>,
    thread: Option<JoinHandle<()>>,
    abort: Option<oneshot::Sender<()>>,
}

impl AsyncRuntimeHandle {
    pub(crate) fn new(
        sender: UnboundedSender<ErasedExecutionTask>,
        thread: JoinHandle<()>,
        abort: oneshot::Sender<()>,
    ) -> Self {
        Self {
            sender: Some(sender),
            thread: Some(thread),
            abort: Some(abort),
        }
    }

    /// Submit an owned future. The caller owns its context and any result delivery.
    pub fn spawn(
        &self,
        task: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), AsyncRuntimeError> {
        self.sender
            .as_ref()
            .ok_or(AsyncRuntimeError::NotAccepting)?
            .send(Box::pin(task))
            .map_err(|_| AsyncRuntimeError::ExecutorDisconnected)
    }

    pub fn state(&self) -> AsyncRuntimeState {
        if self.thread.is_none() {
            AsyncRuntimeState::Closed
        } else if self.sender.is_none() {
            AsyncRuntimeState::Draining
        } else {
            AsyncRuntimeState::Running
        }
    }

    pub fn begin_drain(&mut self) {
        self.sender.take();
    }

    /// Never block the World while a task can still require a reply from it.
    pub fn try_join(&mut self) -> Result<bool, AsyncRuntimeError> {
        if self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            return Ok(false);
        }
        if let Some(thread) = self.thread.take() {
            self.sender.take();
            thread
                .join()
                .map_err(|_| AsyncRuntimeError::ExecutorPanicked)?;
        }
        Ok(true)
    }
}

impl Drop for AsyncRuntimeHandle {
    fn drop(&mut self) {
        if let Some(abort) = self.abort.take() {
            let _ = abort.send(());
        }
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() {
                tracing::error!("async executor thread panicked during drop");
            }
        }
    }
}

impl Resource for AsyncRuntimeHandle {}
