use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use core_plugin::{Entity, Event};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::WrapperResourceError;

pub type ImportWrapperReply = Arc<Mutex<Option<oneshot::Sender<Result<(), WrapperResourceError>>>>>;

#[derive(Clone)]
pub struct ImportWrapper {
    pub owner: Entity,
    pub alias: String,
    pub path: PathBuf,
    pub cancel: CancellationToken,
    pub reply: ImportWrapperReply,
}

impl Event for ImportWrapper {}
