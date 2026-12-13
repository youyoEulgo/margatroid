use std::path::PathBuf;

use core_plugin::{Entity, Event, Resource};
use prompt_resource_core::{ImportPromptReply, PromptReadLimits, PromptResourceError};
use tokio_util::sync::CancellationToken;

pub(crate) struct ImportConfig {
    pub limits: PromptReadLimits,
}

impl Resource for ImportConfig {}

#[derive(Clone)]
pub(crate) struct ImportContext {
    pub owner: Entity,
    pub alias: String,
    pub path: PathBuf,
    pub cancel: CancellationToken,
    pub limits: PromptReadLimits,
    pub reply: ImportPromptReply,
}

#[derive(Clone)]
pub(crate) struct ImportOutput {
    pub context: ImportContext,
    pub path: PathBuf,
}

#[derive(Clone)]
pub(crate) struct ImportError {
    pub context: ImportContext,
    pub error: PromptResourceError,
}

/// Infrastructure failures are covered by the closure's owned reply guard.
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
