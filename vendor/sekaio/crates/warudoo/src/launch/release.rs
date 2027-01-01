//! Native release builds for trusted projects. Never substitute the Play host.
use crate::model::Workspace;
use cargo_metadata::{Artifact, Message, Package, Target, diagnostic::DiagnosticLevel};
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
};

fn selection(w: &Workspace, i: usize, t: usize) -> Result<(&Package, &Target), String> {
    let (app, target) = super::selection(w, i, t)?;
    if !target.is_bin() || target.is_example() {
        return Err("Release requires an App binary, not an example".into());
    }
    Ok((app, target))
}

pub fn describe(w: &Workspace, i: usize, t: usize) -> Result<String, String> {
    let (app, target) = selection(w, i, t)?;
    Ok(format!(
        "Build {} / {} from its native main, without running it. Requires Cargo.lock and cached dependencies. Reject Sekaio inspection and debug IPC.",
        app.name, target.name
    ))
}

// Cargo package IDs are opaque and library names can differ from package names.
// Check the actual package for every artifact, including fresh dependencies.
fn guard(a: &Artifact) -> Result<(), String> {
    let text = fs::read_to_string(&a.manifest_path)
        .map_err(|e| format!("Cannot verify {}: {e}", a.manifest_path))?;
    let doc = toml_edit::ImDocument::parse(text).map_err(|e| e.to_string())?;
    let name = doc
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .ok_or_else(|| format!("Cannot identify package in {}", a.manifest_path))?;
    guard_features(name, &a.features)
}

// Also guard pre-consolidation packages when inspecting older applications.
fn guard_features(name: &str, features: &[String]) -> Result<(), String> {
    if name == "sekaio-debug-protocol" {
        return Err("Release rejected: sekaio-debug-protocol is included; check debug-ipc".into());
    }
    if matches!(
        name,
        "sekaio"
            | "sekaio-core"
            | "sekaio-runtime"
            | "sekaio-async-runtime"
            | "sekaio-async-runtime-core"
    ) && let Some(feature) = features
        .iter()
        .find(|f| matches!(f.as_str(), "debug-ipc" | "inspector" | "debug-protocol"))
    {
        return Err(format!(
            "Release rejected: {name} feature {feature} is enabled ({features:?})"
        ));
    }
    Ok(())
}

#[derive(Default)]
struct Evidence {
    output: Option<PathBuf>,
    finished: bool,
}

impl Evidence {
    fn record(&mut self, line: &[u8], app: &Package, target: &Target) -> Result<(), String> {
        if self.finished {
            return Err("Unexpected output after Cargo build-finished".into());
        }
        match serde_json::from_slice::<Message>(line)
            .map_err(|e| format!("Invalid Cargo message: {e}"))?
        {
            Message::CompilerArtifact(a) => {
                guard(&a)?;
                if a.package_id == app.id
                    && a.manifest_path == app.manifest_path
                    && a.target.is_bin()
                    && a.target.name == target.name
                    && a.target.src_path == target.src_path
                {
                    if self.output.is_some() || a.profile.test {
                        return Err("Unexpected release artifact".into());
                    }
                    self.output = Some(
                        a.executable
                            .ok_or("Missing Cargo executable")?
                            .into_std_path_buf(),
                    );
                }
            }
            Message::BuildFinished(result) if result.success => self.finished = true,
            Message::CompilerMessage(m)
                if matches!(
                    m.message.level,
                    DiagnosticLevel::Error | DiagnosticLevel::Ice
                ) =>
            {
                return Err(m.message.message);
            }
            Message::BuildScriptExecuted(_) | Message::CompilerMessage(_) => (),
            _ => return Err("Unsuccessful or unexpected Cargo message".into()),
        }
        Ok(())
    }

    fn verified(self) -> Result<PathBuf, String> {
        if !self.finished {
            return Err("Missing successful Cargo build-finished message".into());
        }
        let path = self
            .output
            .ok_or("Cargo did not report the selected executable")?;
        super::executable(&path)?;
        Ok(path)
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("Build cancelled".into())
    } else {
        Ok(())
    }
}

fn copy_binary(source: &Path, dest: &Path, cancel: &AtomicBool, managed: bool) -> io::Result<()> {
    let mut input = fs::File::open(source)?;
    let parent = dest
        .parent()
        .ok_or_else(|| io::Error::other("Expected a file path"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    io::copy(&mut input, &mut tmp)?;
    let mode = input.metadata()?.permissions().mode() & 0o777;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    check_cancel(cancel).map_err(io::Error::other)?;
    if managed {
        tmp.persist(dest)
    } else {
        tmp.persist_noclobber(dest)
    }
    .map_err(|e| e.error)?;
    Ok(())
}

pub fn build(
    w: &Workspace,
    i: usize,
    t: usize,
    destination: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    check_cancel(cancel)?;
    let (app, target) = selection(w, i, t)?;
    if let Some(dest) = destination {
        match dest.symlink_metadata() {
            Ok(_) => return Err(format!("Destination already exists: {}", dest.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("Cannot check destination: {e}")),
        }
    }
    // Feature evidence arrives only after compilation. Keep this cache separate
    // from the project's ordinary Cargo release outputs, even on rejection.
    let cache = w
        .metadata
        .as_ref()
        .ok_or("Missing Cargo metadata")?
        .target_directory
        .join("warudoo-release");
    // Cargo releases its own lock before we verify and copy the executable.
    fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let lock = fs::File::options()
        .create(true)
        .append(true)
        .open(cache.join(".warudoo-lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|e| format!("Cannot lock release cache: {e}"))?;
    let mut cmd = Command::new("cargo");
    cmd.current_dir(&w.root)
        .stdin(Stdio::null())
        .env_remove(super::SOCKET)
        .args([
            "build",
            "--release",
            "--offline",
            "--locked",
            "--message-format=json-render-diagnostics",
            "--target",
            "host-tuple",
            "--target-dir",
        ])
        .arg(cache.join("cargo"))
        .arg("--manifest-path")
        .arg(&app.manifest_path)
        .args(["--package", app.name.as_str(), "--bin", &target.name]);
    for feature in &target.required_features {
        cmd.arg("--features").arg(feature);
    }
    let mut evidence = Evidence::default();
    let mut verified = Ok(());
    let (status, diagnostics) = super::run(&mut cmd, cancel, |line| {
        if verified.is_ok() {
            verified = evidence.record(line, app, target);
        }
    })
    .map_err(|e| format!("Cargo release build failed: {e}"))?;
    if !status.success() {
        return Err(format!(
            "Cargo release build failed ({status}): {}",
            String::from_utf8_lossy(&diagnostics)
        ));
    }
    verified?;
    check_cancel(cancel)?;
    let path = evidence.verified()?;
    if !path.starts_with(cache.join("cargo").as_std_path())
        || fs::metadata(&path)
            .map_err(|e| e.to_string())?
            .permissions()
            .mode()
            & 0o111
            == 0
    {
        return Err("Unexpected Cargo release executable path or permissions".into());
    }
    // Cargo can replace its binary before the feature evidence is checked on a
    // later build. Expose only verified copies, never the mutable staging path.
    let dest = if let Some(dest) = destination {
        dest.to_owned()
    } else {
        let dir = cache.join("verified").join(app.name.as_str());
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        dir.join(&target.name).into_std_path_buf()
    };
    copy_binary(&path, &dest, cancel, destination.is_none())
        .map_err(|e| format!("Cannot export to {}: {e}", dest.display()))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest;

    #[test]
    fn debug_packages_and_features() {
        assert!(guard_features("sekaio-debug-protocol", &[]).is_err());
        for name in [
            "sekaio",
            "sekaio-runtime",
            "sekaio-core",
            "sekaio-async-runtime",
            "sekaio-async-runtime-core",
        ] {
            for feature in ["inspector", "debug-ipc"] {
                assert!(guard_features(name, &[feature.into()]).is_err());
            }
        }
        assert!(guard_features("unrelated", &["inspector".into()]).is_ok());
    }

    #[test]
    fn export_is_exclusive_and_preserves_mode() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let dest = dir.path().join("dest");
        fs::write(&src, b"first").unwrap();
        fs::set_permissions(&src, fs::Permissions::from_mode(0o751)).unwrap();
        let cancel = AtomicBool::new(false);
        copy_binary(&src, &dest, &cancel, false).unwrap();
        assert_eq!(dest.metadata().unwrap().permissions().mode() & 0o777, 0o751);
        fs::write(&src, b"second").unwrap();
        assert!(copy_binary(&src, &dest, &cancel, false).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"first");
    }

    #[test]
    fn native_build_and_transitive_feature_guard() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for sub in ["src", "examples", "bridge/src", "engine/src"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        fs::write(
            root.join("Cargo.toml"),
            r#"[package]
name = "probe"
version = "0.1.0"
edition = "2024"
[package.metadata.sekaio]
role = "app"
[dependencies]
bridge = { path = "bridge" }
[[bin]]
name = "probe"
required-features = ["required"]
[features]
required = []
[workspace]
"#,
        )
        .unwrap();
        fs::write(root.join("src/main.rs"), "fn main() { panic!() }").unwrap();
        fs::write(root.join("examples/sample.rs"), "fn main() {}").unwrap();
        fs::write(
            root.join("engine/Cargo.toml"),
            r#"[package]
name = "sekaio-core"
version = "0.1.0"
[lib]
name = "renamed"
[features]
inspector = []
"#,
        )
        .unwrap();
        for file in ["engine/src/lib.rs", "bridge/src/lib.rs"] {
            fs::write(root.join(file), "").unwrap();
        }
        let bridge = root.join("bridge/Cargo.toml");
        let deps = "[package]\nname='bridge'\nversion='0.1.0'\n[dependencies.sekaio-core]\npath='../engine'\n";
        fs::write(&bridge, deps).unwrap();
        let w = Workspace::load(&root).unwrap();
        let (i, t) = w
            .entries
            .iter()
            .copied()
            .find(|&(i, t)| describe(&w, i, t).is_ok())
            .unwrap();
        assert!(
            w.entries
                .iter()
                .any(|&(i, t)| describe(&w, i, t).is_err_and(|e| e.contains("example")))
        );
        let app = manifest::package(&w, i).unwrap();
        let mut evidence = Evidence::default();
        assert!(evidence.record(b"not JSON", app, &app.targets[t]).is_err());
        assert!(evidence.verified().is_err());
        assert!(
            Command::new("cargo")
                .current_dir(&root)
                .args(["generate-lockfile", "--offline"])
                .status()
                .unwrap()
                .success()
        );
        let cancel = AtomicBool::new(false);
        let path = build(&w, i, t, None, &cancel).unwrap();
        assert!(path.is_file());
        assert!(path.starts_with(root.join("target/warudoo-release/verified")));
        let clean = fs::read(&path).unwrap();
        let dest = root.join("export");
        assert_eq!(build(&w, i, t, Some(&dest), &cancel).unwrap(), dest);
        fs::remove_file(&dest).unwrap();
        fs::write(bridge, format!("{deps}features=['inspector']\n")).unwrap();
        for _ in 0..2 {
            let err = build(&w, i, t, Some(&dest), &cancel).unwrap_err();
            assert!(err.contains("inspector"), "{err}");
            assert!(!dest.exists());
            assert_eq!(fs::read(&path).unwrap(), clean);
            assert!(!root.join("target/release/probe").exists());
        }
    }
}
