use crate::{StorageError, StorageOperation, StorageValue};
use sekaio::{Entity, Event};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub type StorageReply = Arc<Mutex<Option<oneshot::Sender<Result<StorageValue, StorageError>>>>>;

/// Pairs a storage operation with its owner, cancellation token, and one-shot reply.
#[derive(Clone, Event)]
pub struct StorageRequest {
    pub owner: Entity,
    pub operation: StorageOperation,
    pub cancel: CancellationToken,
    pub reply: StorageReply,
}
