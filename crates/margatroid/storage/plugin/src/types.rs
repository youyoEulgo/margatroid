use std::sync::{Arc, Mutex};
use storage_core::{AgentStorage, StorageError, StorageErrorKind, StorageOperation, StorageValue};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub(crate) type Reply = Arc<Mutex<Option<oneshot::Sender<Result<StorageValue, StorageError>>>>>;
pub(crate) struct StorageContext {
    pub storage: AgentStorage,
    pub operation: StorageOperation,
    pub cancel: CancellationToken,
    pub reply: Reply,
    pub pending: Arc<PendingReply>,
}
pub(crate) struct PendingReply {
    pub reply: Reply,
    pub active: std::sync::atomic::AtomicBool,
}
impl Drop for PendingReply {
    fn drop(&mut self) {
        if *self.active.get_mut() {
            if let Some(sender) = self.reply.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = sender.send(Err(StorageError::new(
                    StorageErrorKind::Cancelled,
                    "storage task stopped before worker submission",
                )));
            }
        }
    }
}
