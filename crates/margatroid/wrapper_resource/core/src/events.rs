use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use sekaio::{Entity, Event};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::WrapperResourceError;

pub type ImportWrapperReply = Arc<Mutex<Option<oneshot::Sender<Result<(), WrapperResourceError>>>>>;

/// Requests validation and registration of a wrapper script under an owner's alias.
#[derive(Clone, Event)]
pub struct ImportWrapper {
    pub owner: Entity,
    pub alias: String,
    pub path: PathBuf,
    pub cancel: CancellationToken,
    pub reply: ImportWrapperReply,
}
