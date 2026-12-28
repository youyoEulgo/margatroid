//! Application entry-point policy shared by the desktop and standalone server.
use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

pub struct Layout {
    pub resources: PathBuf,
    pub data: PathBuf,
}

impl Layout {
    pub fn packaged(exe: &Path, desktop: bool) -> bool {
        let name = exe.file_name().unwrap_or_default().to_string_lossy();
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            return name
                == if desktop {
                    "Margatroid"
                } else {
                    "margatroid-server"
                };
        }
        cfg!(windows)
            && name.eq_ignore_ascii_case(if desktop {
                "margatroid.exe"
            } else {
                "margatroid-server.exe"
            })
    }

    pub fn install_dir(exe: &Path, desktop: bool) -> io::Result<Option<PathBuf>> {
        Ok(if Self::packaged(exe, desktop) {
            let dir = exe
                .parent()
                .ok_or_else(|| io::Error::other("Missing executable directory"))?;
            Some(if desktop && cfg!(target_os = "macos") {
                dir.parent()
                    .ok_or_else(|| io::Error::other("Missing bundle Contents"))?
                    .join("Resources")
            } else if desktop {
                dir.to_owned()
            } else {
                dir.parent()
                    .ok_or_else(|| io::Error::other("Missing installation directory"))?
                    .to_owned()
            })
        } else {
            None
        })
    }

    pub fn resolve(exe: &Path, desktop: bool) -> io::Result<Self> {
        let install = Self::install_dir(exe, desktop)?;
        Self::from_paths(install.as_deref(), |key| env::var_os(key))
    }

    fn from_paths(
        install: Option<&Path>,
        get: impl Fn(&str) -> Option<OsString>,
    ) -> io::Result<Self> {
        let required = |key| {
            get(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| io::Error::other(format!("{key} is not set")))
        };
        let resources = match (get("MARGATROID_HOME"), install) {
            (Some(value), _) => PathBuf::from(value),
            (None, Some(dir)) => dir.to_owned(),
            (None, None) => {
                required(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?.join(".margatroid")
            }
        };
        let data = match get("MARGATROID_DATA") {
            Some(value) => PathBuf::from(value),
            None if install.is_some() && cfg!(target_os = "linux") => {
                let base = match get("XDG_DATA_HOME").map(PathBuf::from) {
                    Some(dir) if dir.is_absolute() => dir,
                    _ => required("HOME")?.join(".local/share"),
                };
                base.join("margatroid")
            }
            None if install.is_some() && cfg!(target_os = "macos") => {
                required("HOME")?.join("Library/Application Support/Margatroid")
            }
            None if install.is_some() => required("APPDATA")?.join("Margatroid"),
            None => resources.clone(),
        };
        for (key, path) in [("MARGATROID_HOME", &resources), ("MARGATROID_DATA", &data)] {
            if !path.is_absolute() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{key} must be an absolute path"),
                ));
            }
        }
        Ok(Self { resources, data })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_bundle_uses_xdg_without_changing_source_installs() {
        assert!(Layout::packaged(Path::new("/opt/Margatroid"), true));
        assert!(Layout::packaged(
            Path::new("/opt/bin/margatroid-server"),
            false
        ));
        assert!(!Layout::packaged(Path::new("/usr/bin/margatroid"), false));
        assert!(!Layout::packaged(
            Path::new("/usr/bin/margatroid-desktop"),
            true
        ));
        for (xdg, expected) in [
            ("/data", "/data/margatroid"),
            ("relative", "/home/test/.local/share/margatroid"),
        ] {
            let layout = Layout::from_paths(Some(Path::new("/opt/app")), |key| match key {
                "XDG_DATA_HOME" => Some(xdg.into()),
                "HOME" => Some("/home/test".into()),
                _ => None,
            })
            .unwrap();
            assert_eq!(layout.resources, Path::new("/opt/app"));
            assert_eq!(layout.data, Path::new(expected));
        }
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn mac_bundle_data_is_outside_the_app() {
        let install = Path::new("/Applications/Margatroid.app/Contents/Resources");
        let launcher = install.parent().unwrap().join("MacOS/Margatroid");
        for (path, desktop) in [
            (launcher, true),
            (install.join("bin/margatroid-server"), false),
        ] {
            assert_eq!(
                Layout::install_dir(&path, desktop).unwrap().as_deref(),
                Some(install)
            );
        }
        let layout = Layout::from_paths(Some(install), |k| {
            (k == "HOME").then(|| "/Users/test".into())
        })
        .unwrap();
        assert_eq!(layout.resources, install);
        assert_eq!(
            layout.data,
            Path::new("/Users/test/Library/Application Support/Margatroid")
        );
    }
    #[cfg(windows)]
    #[test]
    fn installed_data_is_independent_of_install_location() {
        let base = env::temp_dir();
        let install = base.join("Program Files/Margatroid");
        let layout = Layout::from_paths(Some(&install), |k| {
            (k == "APPDATA").then(|| base.join("Roaming").into())
        })
        .unwrap();
        assert_eq!(layout.resources, install);
        assert_eq!(layout.data, base.join("Roaming/Margatroid"));
        assert!(Layout::from_paths(Some(&install), |_| None).is_err());
    }
    #[test]
    fn source_and_explicit_overrides() {
        let base = env::temp_dir();
        let get = |key: &str| (key == "MARGATROID_HOME").then(|| base.clone().into_os_string());
        let source = Layout::from_paths(None, get).unwrap();
        assert_eq!(source.data, source.resources);
        let layout = Layout::from_paths(Some(&base), |key| match key {
            "MARGATROID_DATA" => Some(base.join("数据").into()),
            _ => get(key),
        })
        .unwrap();
        assert_eq!(layout.data, base.join("数据"));
        assert!(
            Layout::from_paths(None, |key| get(key).or_else(|| Some("relative".into()))).is_err()
        );
    }
}
