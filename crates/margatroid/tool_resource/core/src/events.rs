use crate::ToolEntry;
use std::path::{Component, Path};
use std::sync::{Arc, Mutex};

use sekaio::{Entity, Event};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::ToolResourceError;

pub type ImportToolReply = Arc<Mutex<Option<oneshot::Sender<Result<(), ToolResourceError>>>>>;

/// File material checked on a blocking worker before requesting World access.
#[derive(Clone, Debug)]
pub struct ValidatedTool(ToolEntry);
impl ValidatedTool {
    pub fn read(path: &Path) -> Result<Self, ToolResourceError> {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(ToolResourceError::new(
                crate::ToolResourceErrorKind::InvalidPath,
                "entry path must be absolute without parent traversal",
            )
            .with_path(path));
        }
        let input = crate::read_tool(&crate::canonical_file(path)?)?;
        Ok(Self(ToolEntry {
            description: input.description,
            input_schema: input.input_schema,
            script_path: input.script_path,
            owner_agent: None,
            owner_task_id: None,
            binding: None,
        }))
    }
    pub fn into_inner(self) -> ToolEntry {
        self.0
    }
}

/// Publish a validated tool under the owner's alias and reply once.
#[derive(Clone, Event)]
pub struct ImportTool {
    pub owner: Entity,
    pub alias: String,
    pub material: ValidatedTool,
    pub cancel: CancellationToken,
    pub reply: ImportToolReply,
}
