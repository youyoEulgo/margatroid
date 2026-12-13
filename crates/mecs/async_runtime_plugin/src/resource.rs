use std::future::Future;
use std::pin::Pin;
use std::thread::JoinHandle;

use core_plugin::Resource;
use tokio::sync::mpsc::UnboundedSender;

use crate::AsyncRuntimeError;

pub(crate) type ErasedExecutionTask = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

pub struct AsyncRuntimeHandle {
    sender: Option<UnboundedSender<ErasedExecutionTask>>,
    thread: Option<JoinHandle<()>>,
}

impl AsyncRuntimeHandle {
    pub(crate) fn new(
        sender: UnboundedSender<ErasedExecutionTask>,
        thread: JoinHandle<()>,
    ) -> Self {
        Self {
            sender: Some(sender),
            thread: Some(thread),
        }
    }

    /// Submit an owned future. The caller owns its context and any result delivery.
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        self.sender
            .as_ref()
            .expect("async executor sender must exist before drop")
            .send(Box::pin(task))
            .unwrap_or_else(|_| AsyncRuntimeError::ExecutorDisconnected.panic());
    }
}

impl Drop for AsyncRuntimeHandle {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            thread.join().expect("async executor thread panicked");
        }
    }
}

impl Resource for AsyncRuntimeHandle {}
