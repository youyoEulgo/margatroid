use std::path::PathBuf;
use std::sync::Arc;

use sekaio::{Entity, Event, Resource};
use tokio_util::sync::CancellationToken;
use wrapper_resource_core::{ImportWrapperReply, WrapperReadLimits, WrapperResourceError};

/// Sets the byte limit for reading wrapper scripts during import.
#[derive(Default, Resource)]
pub struct WrapperImportConfig {
    pub limits: WrapperReadLimits,
}

pub(crate) struct ImportContext {
    pub owner: Entity,
    pub alias: String,
    pub path: PathBuf,
    pub cancel: CancellationToken,
    pub limits: WrapperReadLimits,
    pub reply: ImportWrapperReply,
}

#[derive(Clone)]
pub(crate) struct ImportOutput {
    pub context: Arc<ImportContext>,
    pub path: PathBuf,
}

#[derive(Clone)]
pub(crate) struct ImportError {
    pub context: Arc<ImportContext>,
    pub error: WrapperResourceError,
}

/// Infrastructure failures are covered by the shared import context.
#[derive(Clone)]
pub(crate) enum ImportTaskError {
    Validation(ImportError),
    Runtime,
}
impl From<tokio::task::JoinError> for ImportTaskError {
    fn from(_: tokio::task::JoinError) -> Self {
        Self::Runtime
    }
}

/// Returns the validated wrapper path or an import task error to the World.
#[derive(Clone, Event)]
pub(crate) struct WrapperImportResult(pub Result<ImportOutput, ImportTaskError>);
