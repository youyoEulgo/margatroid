//! WKWebView and WebKitGTK lack showSaveFilePicker, so the workbench downloads a local blob.
//! Keep the chosen path native; no filesystem API is exposed to web content.
use std::{collections::HashMap, io, path::PathBuf, sync::Mutex};
use tauri::{webview::DownloadEvent, Url};
use tempfile::{TempDir, TempPath};

#[derive(Default)]
pub struct Saves(Mutex<HashMap<Url, Pending>>);

struct Pending {
    staging: TempDir,
    target: PathBuf,
    replace: bool,
}

impl Saves {
    pub fn handle(
        &self,
        event: DownloadEvent<'_>,
        local: &Url,
        pick: impl FnOnce(&str) -> Option<PathBuf>,
    ) -> io::Result<bool> {
        match event {
            DownloadEvent::Requested { url, destination }
                if url.scheme() == "blob"
                    && url.origin() == local.origin()
                    && destination
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("mga")) =>
            {
                let name = destination.file_name().unwrap().to_string_lossy();
                let Some(target) = pick(&name) else {
                    return Ok(false);
                };
                // WKDownload requires a nonexistent destination, even when the
                // native panel has confirmed replacement. Publish only on success.
                let replace = target.try_exists()?;
                let parent = target
                    .parent()
                    .ok_or_else(|| io::Error::other("Invalid destination"))?;
                let staging = tempfile::tempdir_in(parent)?;
                *destination = staging.path().join("export.mga");
                self.0.lock().unwrap().insert(
                    url,
                    Pending {
                        staging,
                        target,
                        replace,
                    },
                );
            }
            DownloadEvent::Finished { url, success, .. } => {
                // macOS reports no path at completion. Each export has its own blob URL.
                let Some(save) = self.0.lock().unwrap().remove(&url) else {
                    return Ok(true);
                };
                if !success {
                    return Err(io::Error::other("Download failed"));
                }
                let file = TempPath::try_from_path(save.staging.path().join("export.mga"))?;
                if save.replace {
                    file.persist(save.target)?;
                } else {
                    file.persist_noclobber(save.target)?;
                }
            }
            _ => {}
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn cancel_stops_package_download_without_affecting_other_downloads() {
        let saves = Saves::default();
        let local = Url::parse("http://127.0.0.1:3939/").unwrap();
        for (source, name, prompt) in [
            ("blob:http://127.0.0.1:3939/id", "助手 (1).mga", true),
            ("blob:http://127.0.0.1:3939/id", "report.txt", false),
            ("blob:http://127.0.0.1:3940/id", "agent.mga", false),
            ("http://127.0.0.1:3939/file", "agent.mga", false),
        ] {
            let mut destination = PathBuf::from("/Downloads").join(name);
            let event = DownloadEvent::Requested {
                url: Url::parse(source).unwrap(),
                destination: &mut destination,
            };
            let allowed = saves
                .handle(event, &local, |suggested| {
                    assert!(prompt);
                    assert_eq!(suggested, name);
                    None
                })
                .unwrap();
            assert_eq!(allowed, !prompt);
            assert_eq!(destination, PathBuf::from("/Downloads").join(name));
        }
    }

    #[test]
    fn publish_only_complete_exports_and_keep_old_file_on_failure() {
        let saves = Saves::default();
        let dir = tempfile::tempdir().unwrap();
        let local = Url::parse("http://127.0.0.1:3939/").unwrap();
        let url = Url::parse("blob:http://127.0.0.1:3939/id").unwrap();
        let target = dir.path().join("另存为.mga");
        for (success, bytes) in [(true, "first"), (false, "partial"), (true, "replacement")] {
            let mut path = PathBuf::from("/Downloads/agent.mga");
            let request = DownloadEvent::Requested {
                url: url.clone(),
                destination: &mut path,
            };
            assert!(saves
                .handle(request, &local, |_| Some(target.clone()))
                .unwrap());
            assert!(!path.exists());
            fs::write(&path, bytes).unwrap();
            let finish = DownloadEvent::Finished {
                url: url.clone(),
                path: None,
                success,
            };
            assert_eq!(
                saves.handle(finish, &local, |_| unreachable!()).is_ok(),
                success
            );
            assert_eq!(
                fs::read_to_string(&target).unwrap(),
                if success { bytes } else { "first" }
            );
            assert!(!path.parent().unwrap().exists());
        }
    }
}
