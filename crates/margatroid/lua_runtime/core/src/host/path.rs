//! Native filesystem paths supplied by Lua. Never apply this to URLs, argv or Agent addresses.
use std::path::PathBuf;

/// Convert separators only. Registration must still see and reject parent components.
pub fn native_separators(value: &str) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(value.replace('/', r"\"))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(value)
    }
}

/// Win32 skips separator and dot processing for canonical verbatim paths.
pub(super) fn local_path(value: &str) -> PathBuf {
    let path = native_separators(value);
    #[cfg(windows)]
    {
        use std::{
            ffi::OsStr,
            path::{Component, Prefix},
        };
        let mut parts = path.components();
        if let Some(Component::Prefix(prefix)) = parts.next()
            && matches!(
                prefix.kind(),
                Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)
            )
            && path.is_absolute()
            && parts
                .clone()
                .any(|p| matches!(p, Component::CurDir | Component::ParentDir))
        {
            // Retain the volume root, even for paths containing excess `..`.
            let mut names = Vec::new();
            for part in parts {
                match part {
                    Component::ParentDir => {
                        names.pop();
                    }
                    Component::Normal(name) => names.push(name),
                    _ => (),
                }
            }
            let mut normalized = prefix.as_os_str().to_owned();
            normalized.push(r"\");
            normalized.push(names.join(OsStr::new(r"\")));
            return normalized.into();
        }
    }
    path
}
