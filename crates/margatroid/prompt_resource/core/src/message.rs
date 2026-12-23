use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};

use base64::{engine::general_purpose::STANDARD, Engine};
use margatroid_message::{AgentMessage, MessageSequence};
use serde_json::Value;

use crate::{PromptReadLimits, PromptResourceError as Error, PromptResourceErrorKind as Kind};

/// Read an ordered message resource without registering it or assigning history sequences.
pub fn read_message_resource(
    manifest: &Path,
    limits: &PromptReadLimits,
) -> Result<MessageSequence, Error> {
    let invalid = |reason| Error::new(Kind::InvalidDefinition, reason).with_path(manifest);
    let name = manifest.file_name().ok_or_else(|| invalid_path(manifest))?;
    let root = manifest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    #[cfg(unix)]
    let root = {
        use rustix::fs::{open, Mode, OFlags};
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
        File::from(open(root, flags, Mode::empty()).map_err(|e| io_error(root, e.into()))?)
    };
    let read = |path: &Path, limit| {
        let file = open_relative(&root, path)?;
        read_bytes(file, path, limit)
    };
    let text = utf8(read(Path::new(name), limits.manifest_bytes)?, manifest)?;
    let document: toml::Value =
        toml::from_str(&text).map_err(|_| invalid("invalid message TOML"))?;
    if !json_compatible(&document) {
        return Err(invalid(
            "datetime and non-finite numbers are not message values",
        ));
    }
    let mut document =
        serde_json::to_value(document).map_err(|_| invalid("invalid message value"))?;
    let messages = document
        .as_object_mut()
        .filter(|t| t.len() == 1)
        .and_then(|t| t.remove("messages"));
    let Some(Value::Array(entries)) =
        messages.filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
    else {
        return Err(invalid("expected only a nonempty messages array"));
    };

    let mut remaining = limits.content_bytes;
    let mut messages = Vec::with_capacity(entries.len());
    for (index, mut entry) in entries.into_iter().enumerate() {
        let fields = entry
            .as_object_mut()
            .ok_or_else(|| invalid("expected message table"))?;
        let kind = fields.get("type").and_then(Value::as_str);
        if !matches!(kind, Some("system" | "user" | "assistant" | "tool_call"))
            || fields.contains_key("sequence")
        {
            return Err(invalid("invalid message type or explicit sequence"));
        }
        if fields.contains_key("data") && !matches!(kind, Some("user" | "tool_call")) {
            return Err(invalid("data requires user or tool_call"));
        }
        if let Some(content) = fields.get_mut("content") {
            if let Value::Object(reference) = content {
                let name = reference
                    .get("file")
                    .and_then(Value::as_str)
                    .filter(|_| reference.len() == 1)
                    .ok_or_else(|| invalid("content reference requires only file"))?;
                let path = Path::new(name);
                *content = Value::String(utf8(read(path, remaining)?, path)?);
            }
            let text = content
                .as_str()
                .ok_or_else(|| invalid("expected text or file reference"))?;
            remaining = remaining
                .checked_sub(text.len())
                .ok_or_else(|| too_large(manifest))?;
        }
        if let Some(data) = fields.get_mut("data") {
            for item in data
                .as_array_mut()
                .ok_or_else(|| invalid("expected data array"))?
            {
                let media = item
                    .as_object_mut()
                    .filter(|m| m.len() == 2 && m.get("media_type").is_some_and(Value::is_string))
                    .ok_or_else(|| invalid("expected media_type and file"))?;
                let Some(Value::String(name)) = media.remove("file") else {
                    return Err(invalid("expected media file path"));
                };
                let bytes = read(Path::new(&name), remaining)?;
                remaining -= bytes.len();
                media.insert("data".into(), Value::String(STANDARD.encode(bytes)));
            }
        }
        messages.push(serde_json::from_value::<AgentMessage>(entry).map_err(|e| {
            Error::new(Kind::InvalidDefinition, format!("messages[{index}]: {e}"))
                .with_path(manifest)
        })?);
    }
    Ok(MessageSequence::new(messages))
}

fn json_compatible(value: &toml::Value) -> bool {
    match value {
        toml::Value::Datetime(_) => false,
        toml::Value::Float(n) => n.is_finite(),
        toml::Value::Array(a) => a.iter().all(json_compatible),
        toml::Value::Table(t) => t.values().all(json_compatible),
        _ => true,
    }
}

fn io_error(path: &Path, error: std::io::Error) -> Error {
    let kind = if error.kind() == std::io::ErrorKind::NotFound {
        Kind::FileMissing
    } else {
        Kind::ReadFailed
    };
    Error::new(kind, error.to_string()).with_path(path)
}

fn invalid_path(path: &Path) -> Error {
    Error::new(
        Kind::InvalidPath,
        "expected a relative path to a regular file",
    )
    .with_path(path)
}

fn too_large(path: &Path) -> Error {
    Error::new(Kind::TooLarge, "message resource exceeds byte limit").with_path(path)
}

fn utf8(bytes: Vec<u8>, path: &Path) -> Result<String, Error> {
    String::from_utf8(bytes)
        .map_err(|_| Error::new(Kind::InvalidUtf8, "file is not UTF-8").with_path(path))
}

fn read_bytes(file: File, path: &Path, limit: usize) -> Result<Vec<u8>, Error> {
    let stat = file.metadata().map_err(|e| io_error(path, e))?;
    if !stat.is_file() {
        return Err(invalid_path(path));
    }
    if stat.len() > limit as u64 {
        return Err(too_large(path));
    }
    let mut bytes = Vec::new();
    file.take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| io_error(path, e))?;
    if bytes.len() > limit {
        return Err(too_large(path));
    }
    Ok(bytes)
}

fn open_relative(
    #[cfg(unix)] root: &File,
    #[cfg(not(unix))] root: &Path,
    path: &Path,
) -> Result<File, Error> {
    if path.as_os_str().is_empty()
        || path.to_string_lossy().contains(['\\', ':'])
        || !path.components().all(|c| matches!(c, Component::Normal(_)))
    {
        return Err(invalid_path(path));
    }
    #[cfg(unix)]
    {
        use rustix::fs::{openat, statat, AtFlags, FileType, Mode, OFlags};
        // Pin each directory while descending; never follow links or block on a FIFO.
        let mut parent = None::<File>;
        let mut components = path.iter().peekable();
        while let Some(name) = components.next() {
            let directory = parent.as_ref().unwrap_or(root);
            let mut flags = OFlags::RDONLY
                | OFlags::NOFOLLOW
                | OFlags::CLOEXEC
                | OFlags::NONBLOCK
                | OFlags::NOCTTY;
            if components.peek().is_some() {
                flags |= OFlags::DIRECTORY;
            } else {
                let stat = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|e| io_error(path, e.into()))?;
                if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
                    return Err(invalid_path(path));
                }
            }
            let fd = openat(directory, name, flags, Mode::empty()).map_err(|e| match e {
                rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR => invalid_path(path),
                _ => io_error(path, e.into()),
            })?;
            parent = Some(File::from(fd));
        }
        parent.ok_or_else(|| invalid_path(path))
    }
    #[cfg(not(unix))]
    {
        let mut candidate = root.to_owned();
        for name in path.iter() {
            candidate.push(name);
            let metadata = candidate
                .symlink_metadata()
                .map_err(|e| io_error(path, e))?;
            if metadata.is_symlink() || !(metadata.is_dir() || metadata.is_file()) {
                return Err(invalid_path(path));
            }
        }
        let canonical = candidate.canonicalize().map_err(|e| io_error(path, e))?;
        if !canonical
            .metadata()
            .map_err(|e| io_error(path, e))?
            .is_file()
        {
            return Err(invalid_path(path));
        }
        if !canonical.starts_with(root.canonicalize().map_err(|e| io_error(root, e))?) {
            return Err(invalid_path(path));
        }
        File::open(canonical).map_err(|e| io_error(path, e))
    }
}
