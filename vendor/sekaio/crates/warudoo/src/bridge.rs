//! One foreground owner (GUI worker or CLI) serializes requests to the app.
//! Clients never own the app socket, PID or launch rights. Same-user, local only.
use serde_json::Value;
use std::{
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

const LIMIT: u64 = 16 * 1024 * 1024;
fn directory(manifest: &Path, create: bool) -> io::Result<PathBuf> {
    let mut key = DefaultHasher::new();
    crate::model::manifest(manifest)
        .canonicalize()?
        .hash(&mut key);
    let uid = rustix::process::geteuid().as_raw();
    let dir = std::env::temp_dir().join(format!("wd-{uid}-{:016x}", key.finish()));
    if create
        && let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
    }
    let info = dir.symlink_metadata()?;
    if !info.is_dir() || info.uid() != uid || info.mode() & 0o077 != 0 {
        return Err(io::Error::other("Expected a private session directory"));
    }
    Ok(dir)
}

pub struct Reservation {
    path: PathBuf,
    lock: File,
}
pub struct Bridge {
    listener: UnixListener,
    _owner: Reservation,
}
impl Drop for Reservation {
    fn drop(&mut self) {
        if self
            .path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket())
        {
            let _ = fs::remove_file(&self.path);
        }
        // A concurrently spawned process may briefly hold a duplicate until exec.
        let _ = self.lock.unlock();
    }
}
impl Bridge {
    pub fn reserve(manifest: &Path) -> io::Result<Reservation> {
        let dir = directory(manifest, true)?;
        let lock = File::open(&dir)?;
        lock.try_lock()
            .map_err(|_| io::Error::other("Session already running for this manifest"))?;
        let path = dir.join("ctl");
        // Only reclaim a stale socket while holding the directory lock.
        if path
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_socket())
        {
            fs::remove_file(&path)?;
        }
        Ok(Reservation { path, lock })
    }
}
impl Reservation {
    pub fn listen(self) -> io::Result<Bridge> {
        let listener = UnixListener::bind(&self.path)?;
        listener.set_nonblocking(true)?;
        Ok(Bridge {
            listener,
            _owner: self,
        })
    }
}
pub fn serve(bridge: &Bridge, client: &mut sekaio_debug_protocol::Client) -> std::io::Result<bool> {
    bridge.service(|args| {
        if let [cmd, after] = args
            && cmd == "poll"
        {
            let n = after.parse().map_err(|_| "Invalid cursor")?;
            return client
                .poll(n)
                .map(|batch| serde_json::json!(batch))
                .map_err(|e| e.to_string());
        }
        crate::debug::request(client, args)
    })
}
impl Bridge {
    /// Handle at most one client per iteration, never retry controls after an I/O error.
    pub fn service(
        &self,
        mut request: impl FnMut(&[String]) -> Result<Value, String>,
    ) -> io::Result<bool> {
        let mut stream = match self.listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(true),
            Err(e) => return Err(e),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut buf = Vec::new();
        let mut stop = false;
        let result = match (&mut stream).take(4097).read_to_end(&mut buf) {
            Ok(n) if n <= 4096 => match serde_json::from_slice::<Vec<String>>(&buf) {
                Ok(args) if args == ["stop"] => {
                    stop = true;
                    Ok(serde_json::json!({"session":"stopping"}))
                }
                Ok(args) => request(&args),
                Err(e) => Err(e.to_string()),
            },
            _ => Err("Invalid local request".to_string()),
        };
        // A client leaving early must not terminate the owner or replay the request.
        if let Ok(bytes) = serde_json::to_vec(&result) {
            let _ = stream.write_all(&bytes);
        }
        Ok(!stop)
    }
}

pub fn call(manifest: &Path, args: &[String]) -> Result<Value, String> {
    let mut s = directory(manifest, false)
        .and_then(|dir| UnixStream::connect(dir.join("ctl")))
        .map_err(|e| {
            format!(
                "No active session for {} ({e}). Start run or listen with the same manifest.",
                manifest.display()
            )
        })?;
    let exchange = || -> io::Result<Result<Value, String>> {
        s.set_read_timeout(Some(Duration::from_secs(30)))?;
        s.set_write_timeout(Some(Duration::from_secs(2)))?;
        s.write_all(&serde_json::to_vec(args)?)?;
        s.shutdown(std::net::Shutdown::Write)?;
        let mut buf = Vec::new();
        s.take(LIMIT + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > LIMIT {
            return Err(io::Error::other("Oversized session response"));
        }
        Ok(serde_json::from_slice(&buf)?)
    };
    exchange()
        .map_err(|e| format!("Session exchange failed ({e}); an accepted command may have run"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exclusive_owner_releases_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Cargo.toml");
        fs::write(&path, "").unwrap();
        let owner = Bridge::reserve(&path).unwrap().listen().unwrap();
        assert!(Bridge::reserve(&path).is_err());
        let worker = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while owner.service(|a| Ok(serde_json::json!(a))).unwrap() {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
        });
        assert_eq!(call(&path, &["hello".into()]).unwrap()[0], "hello");
        call(&path, &["stop".into()]).unwrap();
        worker.join().unwrap();
        assert!(call(&path, &[]).is_err());
        drop(Bridge::reserve(&path).unwrap());
    }
}
