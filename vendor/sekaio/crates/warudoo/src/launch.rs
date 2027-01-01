//! Play is not a sandbox. Only call build/start after the user explicitly confirms
//! the trusted project and mode. Running owns child cleanup.
use crate::{entry, manifest, model::Workspace, source::checked_file};
use cargo_metadata::{Dependency, DependencyKind, Message, Package, Target};
use std::{
    fs,
    io::{self, Read},
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use tempfile::TempDir;
use toml_edit::{Array, InlineTable, Value};

mod profiles;
pub(crate) use profiles::load;
pub use profiles::{Profile, ProfileStore, build_profile};
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use std::os::unix::process::CommandExt;
pub mod release;

const HOST: &str = "warudoo-play-host";
const SOCKET: &str = "SEKAIO_DEBUG_SOCKET";

pub struct Launch {
    root: PathBuf,
    executable: PathBuf,
    host: Option<TempDir>,
    profile: Option<(Profile, fs::File)>,
}

impl Launch {
    pub fn start(self, socket: &Path) -> Result<Running, String> {
        self.spawn(socket, Stdio::inherit())
    }
    pub fn start_cli(self, socket: &Path) -> Result<Running, String> {
        // Reserve stdout for the machine-readable CLI protocol.
        let output = std::io::stderr()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|e| e.to_string())?;
        self.spawn(socket, Stdio::from(output))
    }
    fn spawn(self, socket: &Path, output: Stdio) -> Result<Running, String> {
        executable(&self.executable)?;
        let stdin = match self.host {
            Some(dir) => host_stdin(dir).map_err(|e| format!("Cannot retain debug host: {e}"))?,
            None => Stdio::null(),
        };
        let mut cmd = Command::new(self.executable);
        let lock = self.profile.map(|(profile, file)| {
            cmd.process_group(0);
            profile.configure(&mut cmd, &self.root);
            file
        });
        let stdin = if lock.is_some() {
            Stdio::piped()
        } else {
            stdin
        };
        let child = cmd
            .current_dir(self.root)
            .env(SOCKET, socket)
            .stdout(output)
            .stdin(stdin)
            .spawn()
            .map_err(|e| format!("Cannot start Play: {e}"))?;
        Ok(Running { child, lock })
    }
}

/// Keep the profile lock until shutdown, including during a failed handshake.
pub struct Running {
    child: Child,
    lock: Option<fs::File>,
}
impl Running {
    pub fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        self.child.try_wait()
    }
    #[cfg(test)]
    fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        self.child.wait()
    }
    #[cfg(test)]
    fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.lock.is_some() {
            terminate_group(&mut self.child, true);
        } else {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
fn terminate_group(child: &mut Child, graceful: bool) {
    // Launched programs have their own group. Give a profile time to close
    // its managed children after the IPC client and stdin are disconnected.
    drop(child.stdin.take());
    let group = Pid::from_child(child);
    let mut done = |duration| {
        let deadline = std::time::Instant::now() + duration;
        loop {
            if matches!(child.try_wait(), Ok(Some(_)))
                && test_kill_process_group(group) == Err(rustix::io::Errno::SRCH)
            {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    };
    if done(if graceful {
        Duration::from_secs(5)
    } else {
        Duration::ZERO
    }) {
        return;
    }
    let _ = kill_process_group(group, Signal::TERM);
    if !done(Duration::from_secs(1)) {
        let _ = kill_process_group(group, Signal::KILL);
        let _ = child.kill();
        let _ = child.wait();
    }
}

// Unlinking immediately after spawn can race executable validation on macOS.
// Give the host an empty stdin and retain its files until that descriptor
// closes (including failed spawn or kill), without taking ownership of wait.
fn host_stdin(dir: TempDir) -> io::Result<Stdio> {
    let (mut guard, input) = UnixStream::pair()?;
    guard.shutdown(std::net::Shutdown::Write)?;
    thread::Builder::new()
        .name("play-cleanup".into())
        .spawn(move || {
            let _ = io::copy(&mut guard, &mut io::sink());
            drop(dir);
        })?;
    Ok(OwnedFd::from(input).into())
}

fn executable(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("Expected a regular executable".into());
    }
    Ok(())
}

struct Host {
    manifest: String,
    builder: String,
}

struct Plan<'a> {
    app: &'a Package,
    target: &'a Target,
    host: Option<Host>,
}

fn dependency<'a>(package: &'a Package, name: &str) -> Result<&'a Dependency, String> {
    let mut deps = package.dependencies.iter().filter(|d| {
        d.name == name && d.kind == DependencyKind::Normal && !d.optional && d.target.is_none()
    });
    let d = deps
        .next()
        .ok_or_else(|| format!("Missing direct dependency: {name}"))?;
    if deps.next().is_some() {
        return Err(format!("Ambiguous dependency: {name}"));
    }
    Ok(d)
}

fn host_dependency(w: &Workspace, owner: usize, d: &Dependency) -> Result<InlineTable, String> {
    let mut table = InlineTable::new();
    table.insert("package", Value::from(d.name.as_str()));
    if let Some(path) = &d.path {
        table.insert("path", Value::from(path.as_str()));
    } else {
        // Preserve the project's source and Git selector, not a guessed version
        // or the implementation linked into the editor.
        let root = fs::read_to_string(w.root.join("Cargo.toml"))
            .map_err(|e| e.to_string())?
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| e.to_string())?;
        if root.contains_key("patch") || root.contains_key("replace") {
            return Err("Cannot verify a patched remote runtime for the debug host".into());
        }
        let key = d.rename.as_deref().unwrap_or(&d.name);
        let (_, doc) = manifest::read(w, owner)?;
        let spec = doc
            .get("dependencies")
            .and_then(|deps| deps.get(key))
            .ok_or("Missing runtime dependency")?;
        let spec = if spec.get("workspace").and_then(|v| v.as_bool()) == Some(true) {
            root.get("workspace")
                .and_then(|ws| ws.get("dependencies"))
                .and_then(|deps| deps.get(key))
                .ok_or("Missing workspace runtime dependency")?
        } else {
            spec
        };
        if d.source
            .as_ref()
            .is_some_and(|s| s.repr.starts_with("git+"))
        {
            for field in ["git", "branch", "rev", "tag"] {
                if let Some(value) = spec.get(field).and_then(|v| v.as_str()) {
                    table.insert(field, Value::from(value));
                }
            }
            if !table.contains_key("git") {
                return Err("Missing runtime Git URL".into());
            }
        } else if !d.source.as_ref().is_some_and(|s| s.is_crates_io()) {
            return Err("Unsupported runtime registry for the debug host".into());
        }
        table.insert("version", Value::from(d.req.to_string()));
    }
    table.insert("default-features", Value::from(d.uses_default_features));
    let mut features: Array = d.features.iter().map(String::as_str).collect();
    if d.name == "sekaio-runtime" && !d.features.iter().any(|f| f == "debug-ipc") {
        features.push("debug-ipc");
    }
    if d.name == "sekaio-async-runtime" && !d.features.iter().any(|f| f == "inspector") {
        features.push("inspector");
    }
    table.insert("features", Value::Array(features));
    Ok(table)
}

fn selection(w: &Workspace, i: usize, target: usize) -> Result<(&Package, &Target), String> {
    let (_, t) = entry::targets(w, i)
        .find(|(id, _)| *id == target)
        .ok_or("Select an App binary or executable example")?;
    let app = manifest::package(w, i).ok_or("Missing App")?;
    checked_file(&w.root, &w.root.join("Cargo.toml"))?;
    manifest::read(w, i)?;
    let file = t.src_path.as_std_path();
    checked_file(&w.root, file)?;
    if !file.starts_with(
        app.manifest_path
            .parent()
            .ok_or("Missing package directory")?
            .as_std_path(),
    ) || file.extension().is_none_or(|s| s != "rs")
        || [&t.name[..], app.name.as_str()].iter().any(|s| {
            s.is_empty()
                || s.starts_with('-')
                || !s
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
        })
    {
        return Err("Unsafe App target or package name/path".into());
    }
    Ok((app, t))
}

fn plan(w: &Workspace, i: usize, target: usize) -> Result<Plan<'_>, String> {
    let (app, t) = selection(w, i, target)?;
    let mut plan = Plan {
        app,
        target: t,
        host: None,
    };
    if t.is_example() {
        return Ok(plan);
    }
    let Ok(entry) = entry::Entry::inspect(w, i, target) else {
        return Ok(plan);
    };
    let Some(b) = entry
        .builders
        .iter()
        .find(|b| Some(b.index) == entry.current && b.runtime)
    else {
        return Ok(plan);
    };
    let assembly = &w.assemblies[b.index];
    let dep = dependency(app, &assembly.package)?;
    let owner = manifest::member(w, dep).ok_or("Missing Compose member")?;
    let compose = manifest::package(w, owner).ok_or("Missing Compose package")?;
    manifest::read(w, owner)?;
    if !compose
        .targets
        .iter()
        .any(|t| t.is_lib() && t.src_path.as_std_path() == assembly.file)
    {
        return Err("Missing Compose library".into());
    }
    let library = host_dependency(w, i, dep)?;
    let runtime = host_dependency(w, owner, dependency(compose, "sekaio-runtime")?)?;
    let executor = if assembly.setup.executor {
        let dep = dependency(compose, "sekaio-async-runtime")?;
        format!("sekaio-async-runtime = {}", host_dependency(w, owner, dep)?)
    } else {
        String::new()
    };
    let (_, builder) = b.path.split_once("::").ok_or("Invalid Compose builder")?;
    plan.host = Some(Host {
        manifest: format!(
            r#"[workspace]
[package]
name = "{HOST}"
version = "0.0.0"
edition = "2024"
[dependencies]
play_compose = {library}
sekaio-runtime = {runtime}
{executor}
"#
        ),
        builder: builder.to_owned(),
    });
    Ok(plan)
}

/// Inspection only. No Cargo invocation, source generation or execution.
pub fn mode(w: &Workspace, i: usize, target: usize) -> Result<String, String> {
    Ok(match plan(w, i, target)?.host {
        Some(host) => format!("Temporary debug host: run Composition {} continuously, not the App main function. Offline build with debug-ipc.", host.builder),
        None => "Native entry: offline, locked Cargo build. For inspection, main must call debug::connect using SEKAIO_DEBUG_SOCKET.".into(),
    })
}

impl Host {
    fn write(&self, root: &Path) -> io::Result<TempDir> {
        let dir = tempfile::tempdir()?;
        let path = dir.path();
        fs::create_dir(path.join("src"))?;
        fs::write(path.join("Cargo.toml"), &self.manifest)?;
        // Seed resolution when available; Cargo may update only the private copy.
        let lock = root.join("Cargo.lock");
        if lock.symlink_metadata().is_ok_and(|m| m.is_file()) {
            fs::copy(lock, path.join("Cargo.lock"))?;
        }
        fs::write(
            path.join("src/main.rs"),
            format!(
                r#"fn main() -> std::io::Result<()> {{
    let socket = std::path::PathBuf::from(std::env::var_os("{SOCKET}").expect("missing debug socket"));
    let mut app = play_compose::{}();
    let connection = sekaio_runtime::debug::connect(app.driver_mut(), &socket, false)?;
    app.run_until(|| connection.is_finished());
    connection.close()
}}
"#,
                self.builder
            ),
        )?;
        Ok(dir)
    }
}

pub fn build(
    w: &Workspace,
    i: usize,
    target: usize,
    cancel: &AtomicBool,
) -> Result<Launch, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("Build cancelled".into());
    }
    let plan = plan(w, i, target)?;
    let mut cargo = Command::new("cargo");
    cargo
        .current_dir(&w.root)
        .stdin(Stdio::null())
        .env_remove(SOCKET)
        .args([
            "build",
            "--offline",
            "--message-format=json-render-diagnostics",
        ]);
    let host = plan
        .host
        .map(|h| h.write(&w.root))
        .transpose()
        .map_err(|e| format!("Cannot create debug host: {e}"))?;
    let (manifest, name, example) = if let Some(dir) = &host {
        let path = dir.path().canonicalize().map_err(|e| e.to_string())?;
        cargo
            .arg("--target-dir")
            .arg(path.join("target"))
            .args(["--bin", HOST]);
        (path.join("Cargo.toml"), HOST, false)
    } else {
        let t = plan.target;
        cargo.args([
            "--locked",
            "--package",
            plan.app.name.as_str(),
            if t.is_example() { "--example" } else { "--bin" },
            &t.name,
        ]);
        for feature in &t.required_features {
            cargo.arg("--features").arg(feature);
        }
        (
            plan.app.manifest_path.clone().into_std_path_buf(),
            t.name.as_str(),
            t.is_example(),
        )
    };
    cargo.arg("--manifest-path").arg(&manifest);
    let mut output = None;
    let (status, diagnostics) = run(&mut cargo, cancel, |line| {
        if let Some(Ok(Message::CompilerArtifact(a))) = Message::parse_stream(line).next()
            && a.manifest_path.as_std_path() == manifest
            && a.target.name == name
            && (if example {
                a.target.is_example()
            } else {
                a.target.is_bin()
            })
            && let Some(path) = a.executable
        {
            output = Some(path.into_std_path_buf());
        }
    })
    .map_err(|e| format!("Cargo build failed: {e}"))?;
    if !status.success() {
        return Err(format!(
            "Cargo build failed ({}): {}",
            status,
            String::from_utf8_lossy(&diagnostics)
        ));
    }
    let Some(path) = output else {
        return Err("Cargo did not report the selected executable".into());
    };
    executable(&path)?;
    Ok(Launch {
        root: w.root.clone(),
        executable: path,
        profile: None,
        host,
    })
}

// Nonblocking pipes keep cancellation responsive even for a silent build or
// descendants that inherit Cargo's descriptors. Never wait for their EOF.
fn pipe() -> io::Result<(UnixStream, Stdio)> {
    let (reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    Ok((reader, OwnedFd::from(writer).into()))
}

fn run(
    cmd: &mut Command,
    cancel: &AtomicBool,
    mut message: impl FnMut(&[u8]),
) -> io::Result<(std::process::ExitStatus, Vec<u8>)> {
    let (mut stdout, out) = pipe()?;
    let (mut stderr, err) = pipe()?;
    if cancel.load(Ordering::Acquire) {
        return Err(io::Error::other("Build cancelled"));
    }
    let mut child = cmd.process_group(0).stdout(out).stderr(err).spawn()?;
    let mut line = Vec::new();
    let mut tail = Vec::new();
    let mut status = None;
    let mut buf = [0; 16384];
    let result = (|| loop {
        if cancel.load(Ordering::Acquire) {
            return Err(io::Error::other("Build cancelled"));
        }
        let mut idle = true;
        for (stream, json) in [(&mut stdout, true), (&mut stderr, false)] {
            let n = match stream.read(&mut buf) {
                Ok(0) => continue,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(e),
            };
            idle = false;
            if json {
                for part in buf[..n].split_inclusive(|&b| b == b'\n') {
                    if line.len() + part.len() > 1024 * 1024 {
                        return Err(io::Error::other("Oversized build output line"));
                    }
                    line.extend_from_slice(part);
                    if line.ends_with(b"\n") {
                        message(&line);
                        line.clear();
                    }
                }
            } else {
                tail.extend_from_slice(&buf[..n]);
                tail.drain(..tail.len().saturating_sub(8192));
            }
        }
        if idle {
            if let Some(code) = status {
                if !line.is_empty() {
                    message(&line);
                }
                return Ok((code, tail));
            }
            status = child.try_wait()?;
            if status.is_none() {
                thread::sleep(Duration::from_millis(25));
            }
        }
    })();
    if result.is_err() && status.is_none() {
        terminate_group(&mut child, false);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scaffold::{self, Kind};
    use sekaio_debug_protocol::{Command as Request, Endpoint};

    #[test]
    fn cancel_silent_build() {
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(100));
                cancel.store(true, Ordering::Release);
            });
            let err = run(Command::new("sleep").arg("10"), &cancel, |_| {}).unwrap_err();
            assert!(err.to_string().contains("cancelled"));
        });
    }

    fn scaffold_project() -> (TempDir, Workspace, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let foundation = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        fs::write(root.join("Cargo.toml"), format!("[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio={{path={}}}\n", Value::from(foundation.to_str().unwrap()))).unwrap();
        scaffold::create(Kind::Application, &root, Path::new("apps"), "demo").unwrap();
        let w = Workspace::load(&root).unwrap();
        let (i, _) = w.entries[0];
        let main = w.members[i].manifest.parent().unwrap().join("src/main.rs");
        (temp, w, main)
    }

    #[test]
    fn trusted_profile_lifecycle() {
        let (_dir, w, _) = scaffold_project();
        let config = w.root.join("Warudoo.toml");
        let text = r#"[launch.gui]
entry='launcher'
prepare=['sh','prepare']
args=['two words']
env={ROOT='{workspace}'}
"#;
        fs::write(&config, text).unwrap();
        fs::write(
            w.root.join("prepare"),
            r#"set -eu
[ -z "${SEKAIO_DEBUG_SOCKET:-}" ]
cat >launcher <<'SH'
#!/bin/sh
cat >/dev/null
printf '%s' "$ROOT:$SEKAIO_DEBUG_SOCKET:$1" >closed
SH
chmod +x launcher"#,
        )
        .unwrap();
        let w = Workspace::load(&w.root).unwrap();
        let build = || build_profile(&w, &w.profiles[0], &AtomicBool::new(false));
        fs::write(&config, text.replace("gui", "other")).unwrap();
        assert!(build().is_err());
        assert!(!w.root.join("launcher").exists());
        fs::write(&config, text).unwrap();
        let running = build().unwrap().start(Path::new("demo.sock")).unwrap();
        assert!(build().is_err());
        drop(running);
        assert_eq!(
            fs::read_to_string(w.root.join("closed")).unwrap(),
            format!("{}:demo.sock:two words", w.root.display())
        );
    }

    #[test]
    fn runtime_template_and_source_guards() {
        let (_dir, w, main) = scaffold_project();
        let (i, t) = w.entries[0];
        let host = plan(&w, i, t).unwrap().host.unwrap();
        let manifest = host.manifest.parse::<toml_edit::DocumentMut>().unwrap();
        assert!(manifest["dependencies"].get("sekaio").is_none());
        assert_eq!(
            manifest["dependencies"]["sekaio-runtime"]["features"][0].as_str(),
            Some("debug-ipc")
        );
        let dir = host.write(&w.root).unwrap();
        let source = fs::read_to_string(dir.path().join("src/main.rs")).unwrap();
        assert!(
            source.contains("sekaio_runtime::debug::connect(app.driver_mut(), &socket, false)?")
        );
        assert!(source.contains("app.run_until("));
        let entry = entry::Entry::inspect(&w, i, t).unwrap();
        let runtime = entry.plan(&w.root, entry.current.unwrap(), true).unwrap();
        fs::write(&main, runtime.after).unwrap();
        assert!(mode(&w, i, t).unwrap().contains("debug host"));
        assert!(mode(&w, i, usize::MAX).is_err());
        let saved = main.with_extension("bak");
        fs::rename(&main, &saved).unwrap();
        std::os::unix::fs::symlink(saved, main).unwrap();
        assert!(mode(&w, i, t).is_err());
    }

    #[test]
    #[ignore = "requires permission to bind a Unix socket"]
    fn play_ipc() {
        let endpoint = Endpoint::bind().unwrap();
        let (_dir, w, _) = scaffold_project();
        let (i, t) = w.entries[0];
        let launch = build(&w, i, t, &AtomicBool::new(false)).unwrap();
        let mut child = launch.start(endpoint.path()).unwrap();
        let result = endpoint.accept(Duration::from_secs(5)).and_then(|mut c| {
            let before = c.request(Request::Pause)?;
            let next = c.request(Request::Step)?;
            let frames = c.poll(before.total_frames)?;
            Ok((before, next, frames))
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("host did not exit on detach");
            }
            thread::sleep(Duration::from_millis(10));
        }
        let (before, next, frames) = result.unwrap();
        assert!(child.wait().unwrap().success());
        assert!(before.paused && next.paused && frames.paused);
        assert_eq!(next.total_frames, before.total_frames + 1);
        assert_eq!(frames.frames.len(), 1);
    }

    #[test]
    #[ignore = "builds and runs a local scaffold and native targets offline"]
    fn play_local_project() {
        fn send<T: Send>() {}
        send::<Launch>();
        let (_dir, w, main) = scaffold_project();
        let root = w.root.clone();
        let (i, t) = w.entries[0];
        let original = fs::read(&main).unwrap();
        assert!(mode(&w, i, t).unwrap().contains("debug host"));
        assert!(build(&w, i, t, &AtomicBool::new(true)).is_err());
        let cancel = AtomicBool::new(false);
        let launch = build(&w, i, t, &cancel).unwrap();
        // A missing endpoint must fail, unlike the original tick-once main.
        let mut child = launch.start(&root.join("missing.sock")).unwrap();
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(1), "{status}");
        assert_eq!(fs::read(&main).unwrap(), original);
        assert!(!root.join("Cargo.lock").exists());

        let examples = w.members[i].manifest.parent().unwrap().join("examples");
        fs::create_dir(&examples).unwrap();
        fs::write(
            examples.join("probe.rs"),
            "fn main() { std::process::exit(42) }",
        )
        .unwrap();
        fs::write(&main, r#"fn main() { assert_eq!(std::env::var("SEKAIO_DEBUG_SOCKET").unwrap(), "test.sock"); }"#).unwrap();
        let w = Workspace::load(&root).unwrap();
        let (i, t) = w
            .entries
            .iter()
            .copied()
            .find(|&(i, t)| manifest::package(&w, i).unwrap().targets[t].is_bin())
            .unwrap();
        assert!(mode(&w, i, t).unwrap().contains("Native"));
        assert!(build(&w, i, t, &cancel).is_err());
        assert!(
            Command::new("cargo")
                .current_dir(&root)
                .args(["generate-lockfile", "--offline"])
                .status()
                .unwrap()
                .success()
        );
        let launch = build(&w, i, t, &cancel).unwrap();
        assert!(
            launch
                .start(Path::new("test.sock"))
                .unwrap()
                .wait()
                .unwrap()
                .success()
        );
        let (i, example) = w.entries.iter().copied().find(|&(_, id)| id != t).unwrap();
        let launch = build(&w, i, example, &cancel).unwrap();
        let mut child = launch.start(Path::new("test.sock")).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(42));
    }
}
