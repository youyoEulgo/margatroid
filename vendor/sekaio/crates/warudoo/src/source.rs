//! File guards shared by the composition editor and Cargo dependency edits.
use std::{
    fs,
    io::Write,
    path::{Component, Path},
    sync::Mutex,
};

fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn checked_file(root: &Path, file: &Path) -> Result<fs::Metadata, String> {
    let relative = file
        .strip_prefix(root)
        .map_err(|_| "Source outside workspace")?;
    if !root.is_absolute()
        || !fs::symlink_metadata(root).map_err(message)?.is_dir()
        || !(file.extension().is_some_and(|ext| ext == "rs")
            || file.file_name().is_some_and(|name| name == "Cargo.toml"))
    {
        return Err("Expected workspace Rust source or a Cargo manifest".into());
    }
    let mut path = root.to_owned();
    for part in relative.components() {
        let Component::Normal(name) = part else {
            return Err("Invalid source path".into());
        };
        path.push(name);
        if fs::symlink_metadata(&path).map_err(message)?.is_symlink() {
            return Err("Refusing to follow a source symlink".into());
        }
    }
    let info = fs::symlink_metadata(file).map_err(message)?;
    if !info.is_file()
        || file.canonicalize().map_err(message)?
            != root.canonicalize().map_err(message)?.join(relative)
    {
        return Err("Expected a regular workspace source file".into());
    }
    Ok(info)
}

fn read(root: &Path, file: &Path) -> Result<String, String> {
    checked_file(root, file)?;
    fs::read_to_string(file).map_err(message)
}

pub fn commit(root: &Path, file: &Path, before: &str, after: &str) -> Result<(), String> {
    // Serialize editor writes and recheck the disk snapshot immediately before rename.
    static WRITES: Mutex<()> = Mutex::new(());
    let _guard = WRITES.lock().map_err(message)?;
    let info = checked_file(root, file)?;
    if info.permissions().readonly() {
        return Err("Source is read-only".into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(file.parent().ok_or("Missing source directory")?)
        .map_err(message)?;
    tmp.write_all(after.as_bytes()).map_err(message)?;
    tmp.as_file()
        .set_permissions(info.permissions())
        .map_err(message)?;
    tmp.as_file().sync_all().map_err(message)?;
    if read(root, file)? != before {
        return Err(format!(
            "{} changed; refresh before editing",
            file.display()
        ));
    }
    if before != after {
        tmp.persist(file).map_err(message)?;
    }
    Ok(())
}

/// A planned replacement. A preview and its confirmation share the same byte images.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub root: std::path::PathBuf,
    pub path: std::path::PathBuf,
    pub before: String,
    pub after: String,
}
impl Change {
    pub fn commit(&self) -> Result<(), String> {
        commit(&self.root, &self.path, &self.before, &self.after)
    }
    pub fn rollback(&self) -> Result<(), String> {
        commit(&self.root, &self.path, &self.after, &self.before)
    }
}
