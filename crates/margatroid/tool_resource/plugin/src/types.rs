use std::path::PathBuf;
use std::sync::Arc;

use core_plugin::{Entity, Event, Resource};
use tokio_util::sync::CancellationToken;
use tool_resource_core::{ImportToolReply, ToolResourceError};

pub(crate) struct ImportConfig {}

impl Resource for ImportConfig {}

pub(crate) struct ImportContext {
    pub owner: Entity,
    pub alias: String,
    pub path: PathBuf,
    pub cancel: CancellationToken,
    pub reply: ImportToolReply,
}

#[derive(Clone)]
pub(crate) struct ImportOutput {
    pub context: Arc<ImportContext>,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub script_path: PathBuf,
}

#[derive(Clone)]
pub(crate) struct ImportError {
    pub context: Arc<ImportContext>,
    pub error: ToolResourceError,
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
