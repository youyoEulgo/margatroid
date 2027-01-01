use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use sekaio::{Entity, Event};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::WrapperResourceError;

pub type ImportWrapperReply = Arc<Mutex<Option<oneshot::Sender<Result<(), WrapperResourceError>>>>>;

/// File material checked on a blocking worker before requesting World access.
#[derive(Clone, Debug)]
pub struct ValidatedWrapper(PathBuf);
impl ValidatedWrapper {
    pub fn read(
        path: &Path,
        limits: &crate::WrapperReadLimits,
    ) -> Result<Self, WrapperResourceError> {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(WrapperResourceError::new(
                crate::WrapperResourceErrorKind::InvalidPath,
                "entry path must be absolute without parent traversal",
            )
            .with_path(path));
        }
        Ok(Self(crate::read_wrapper(path, limits)?.origin))
    }
    pub fn into_inner(self) -> PathBuf {
        self.0
    }
}

/// Publish a validated wrapper under the owner's alias and reply once.
#[derive(Clone, Event)]
pub struct ImportWrapper {
    pub owner: Entity,
    pub alias: String,
    pub material: ValidatedWrapper,
    pub cancel: CancellationToken,
    pub reply: ImportWrapperReply,
}
