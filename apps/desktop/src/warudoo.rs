use crate::layout::Layout;
use std::{
    env,
    ffi::OsString,
    io,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

pub const SOCKET: &str = "SEKAIO_DEBUG_SOCKET";
pub const TITLE: &str = "Margatroid · Warudoo Debug";

pub struct Profile {
    pub roots: Layout,
    pub socket: OsString,
}

impl Profile {
    // Called at process entry, before Tauri or any threads start. In particular,
    // WebKit helpers and external link handlers must not inherit the socket.
    pub fn take() -> io::Result<Self> {
        let profile = Self::read(|key| env::var_os(key));
        env::remove_var(SOCKET);
        profile
    }

    fn read(get: impl Fn(&str) -> Option<OsString>) -> io::Result<Self> {
        let required = |key: &str| {
            get(key)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| io::Error::other(format!("Warudoo requires {key}")))
        };
        let absolute = |key: &str| {
            let path = PathBuf::from(required(key)?);
            if !path.is_absolute() {
                return Err(io::Error::other(format!("{key} must be an absolute path")));
            }
            Ok(path)
        };
        Ok(Self {
            socket: required(SOCKET)?,
            roots: Layout {
                data: absolute("MARGATROID_DATA")?,
                resources: absolute("MARGATROID_HOME")?,
            },
        })
    }
}

// One profile per process. Stop is independent of the debugger and WebSocket:
// the editor closes this pipe even if the server is paused before READY.
static STOPPING: AtomicBool = AtomicBool::new(false);

pub fn stopping() -> bool {
    STOPPING.load(Ordering::Acquire)
}

pub fn watch_parent(app: tauri::AppHandle) -> io::Result<()> {
    thread::Builder::new()
        .name("warudoo-parent".into())
        .spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            STOPPING.store(true, Ordering::Release);
            app.exit(0);
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_profile_defaults() {
        let root = env::current_dir().unwrap().into_os_string();
        let valid = |key: &str| match key {
            SOCKET => Some(OsString::from("test.sock")),
            "MARGATROID_DATA" | "MARGATROID_HOME" => Some(root.clone()),
            _ => None,
        };
        assert_eq!(Profile::read(valid).unwrap().socket, "test.sock");
        for key in [SOCKET, "MARGATROID_DATA", "MARGATROID_HOME"] {
            for bad in [None, Some(OsString::new()), Some("relative".into())] {
                if key == SOCKET && bad.as_ref().is_some_and(|v| !v.is_empty()) {
                    continue;
                }
                assert!(Profile::read(|k| if k == key { bad.clone() } else { valid(k) }).is_err());
            }
        }
    }
}
