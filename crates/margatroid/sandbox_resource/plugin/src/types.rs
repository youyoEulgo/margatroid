use std::path::PathBuf;
use std::sync::Arc;

use core_plugin::{Entity, Event, Resource};
use sandbox_resource_core::{ImportSandboxReply, SandboxReadLimits, SandboxResourceError};
use tokio_util::sync::CancellationToken;

pub(crate) struct ImportConfig {
    pub limits: SandboxReadLimits,
}

impl Resource for ImportConfig {}

pub(crate) struct ImportContext {
    pub owner: Entity,
    pub alias: String,
    pub path: PathBuf,
    pub cancel: CancellationToken,
    pub limits: SandboxReadLimits,
    pub reply: ImportSandboxReply,
}

#[derive(Clone)]
pub(crate) struct ImportOutput {
    pub context: Arc<ImportContext>,
    pub path: PathBuf,
}

#[derive(Clone)]
pub(crate) struct ImportError {
    pub context: Arc<ImportContext>,
    pub error: SandboxResourceError,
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

#[derive(Clone)]
pub(crate) struct ImportResult(pub Result<ImportOutput, ImportTaskError>);

impl Event for ImportResult {}
