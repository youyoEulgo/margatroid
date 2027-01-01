mod components;
mod error;
mod events;
pub mod types;

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sekaio::{Entity, World};

pub use components::{Wrappers, SelectedWrapper};
pub use error::{WrapperResourceError, WrapperResourceErrorKind};
pub use events::{ImportWrapper, ImportWrapperReply, ValidatedWrapper};
pub use types::{WrapperInput, WrapperReadLimits};

use WrapperResourceErrorKind as Kind;

pub trait WorldWrapperResourceExt {
    fn wrapper_path(&self, owner: Entity, alias: &str) -> Result<&Path, WrapperResourceError>;
    fn wrapper_select(
        &mut self,
        owner: Entity,
        alias: Option<String>,
    ) -> Result<(), WrapperResourceError>;
}

impl WorldWrapperResourceExt for World {
    fn wrapper_path(&self, owner: Entity, alias: &str) -> Result<&Path, WrapperResourceError> {
        if !self.is_alive(owner) {
            return Err(WrapperResourceError::new(
                Kind::OwnerMissing,
                "owner entity is no longer alive",
            ));
        }
        validate_alias(alias)?;
        self.get_component::<Wrappers>(owner)
            .and_then(|entries| entries.get(alias))
            .ok_or_else(|| {
                WrapperResourceError::new(Kind::AliasMissing, format!("unregistered alias {alias}"))
            })
    }
    fn wrapper_select(
        &mut self,
        owner: Entity,
        alias: Option<String>,
    ) -> Result<(), WrapperResourceError> {
        if !self.is_alive(owner) {
            return Err(WrapperResourceError::new(
                Kind::OwnerMissing,
                "owner entity is no longer alive",
            ));
        }
        if let Some(alias) = alias.as_deref() {
            self.wrapper_path(owner, alias)?;
        }
        self.get_component_mut::<SelectedWrapper>(owner)
            .ok_or_else(|| {
                WrapperResourceError::new(
                    WrapperResourceErrorKind::OwnerMissing,
                    "wrapper selection context missing",
                )
            })?
            .set(alias);
        Ok(())
    }
}

fn validate_alias(alias: &str) -> Result<(), WrapperResourceError> {
    if alias.trim().is_empty()
        || matches!(alias, "." | "..")
        || alias
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\' | ':'))
    {
        return Err(WrapperResourceError::new(
            Kind::InvalidAlias,
            "invalid alias",
        ));
    }
    Ok(())
}

fn io_error(path: &Path, error: io::Error) -> WrapperResourceError {
    let kind = if error.kind() == io::ErrorKind::NotFound {
        Kind::FileMissing
    } else {
        Kind::ReadFailed
    };
    WrapperResourceError::new(kind, error.to_string()).with_path(path)
}

fn canonical_file(path: &Path) -> Result<PathBuf, WrapperResourceError> {
    let canonical = fs::canonicalize(path).map_err(|error| io_error(path, error))?;
    if !fs::metadata(&canonical)
        .map_err(|error| io_error(path, error))?
        .is_file()
    {
        return Err(
            WrapperResourceError::new(Kind::InvalidPath, "expected a regular file").with_path(path),
        );
    }
    Ok(canonical)
}

fn read_text(path: &Path, maximum: usize) -> Result<String, WrapperResourceError> {
    let canonical = canonical_file(path)?;
    let mut file = File::open(&canonical).map_err(|error| io_error(path, error))?;
    let metadata = file.metadata().map_err(|error| io_error(path, error))?;
    if !metadata.is_file() {
        return Err(
            WrapperResourceError::new(Kind::InvalidPath, "expected a regular file").with_path(path),
        );
    }
    if metadata.len() > maximum as u64 {
        return Err(
            WrapperResourceError::new(Kind::TooLarge, "file exceeds byte limit").with_path(path),
        );
    }
    let mut bytes = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| io_error(path, error))?;
        if count == 0 {
            break;
        }
        if count > maximum.saturating_sub(bytes.len()) {
            return Err(
                WrapperResourceError::new(Kind::TooLarge, "file exceeds byte limit")
                    .with_path(path),
            );
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    String::from_utf8(bytes).map_err(|_| {
        WrapperResourceError::new(Kind::InvalidUtf8, "file is not UTF-8").with_path(path)
    })
}

pub fn read_wrapper(
    path: &Path,
    limits: &WrapperReadLimits,
) -> Result<WrapperInput, WrapperResourceError> {
    let origin = canonical_file(path)?;
    let source = read_text(&origin, limits.script_bytes)?;
    if source.trim().is_empty() {
        return Err(WrapperResourceError::new(
            Kind::InvalidDefinition,
            "wrapper script must be nonempty",
        )
        .with_path(&origin));
    }
    Ok(WrapperInput {
        script: source,
        origin,
    })
}

pub type WrapperChanged = std::sync::Arc<dyn Fn(Vec<(String, PathBuf)>) + Send + Sync>;
pub type WrapperSelectionChanged = std::sync::Arc<dyn Fn(Option<String>) + Send + Sync>;
/// Creates callbacks for an owner's wrapper registry and selection changes.
#[derive(Clone, sekaio::Resource)]
pub struct WrapperObserverFactory {
    bind: std::sync::Arc<dyn Fn(Entity) -> (WrapperChanged, WrapperSelectionChanged) + Send + Sync>,
}
impl WrapperObserverFactory {
    pub fn new(
        bind: impl Fn(Entity) -> (WrapperChanged, WrapperSelectionChanged) + Send + Sync + 'static,
    ) -> Self {
        Self {
            bind: std::sync::Arc::new(bind),
        }
    }
    pub fn for_owner(&self, owner: Entity) -> (WrapperChanged, WrapperSelectionChanged) {
        (self.bind)(owner)
    }
}

/// Script budget captured by the execution supervisor before starting import I/O.
#[derive(Default, sekaio::Resource)]
pub struct WrapperImportConfig {
    pub limits: WrapperReadLimits,
}
