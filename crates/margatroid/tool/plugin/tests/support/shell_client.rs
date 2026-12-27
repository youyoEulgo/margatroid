use std::path::{Path, PathBuf};
use std::sync::OnceLock;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|path| {
            path.join("resources/tools/margatroid/bash/dev/shell.lua")
                .is_file()
        })
        .expect("workspace resources must be available to integration tests")
        .to_owned()
}

/// Build only as test preparation; products always launch the packaged binary.
pub fn shell_client() -> &'static Path {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| {
        let root = workspace_root();
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .map(|path| {
                if path.is_absolute() {
                    path
                } else {
                    root.join(path)
                }
            })
            .unwrap_or_else(|| root.join("target"));
        let status = std::process::Command::new(env!("CARGO"))
            .args([
                "build",
                "--offline",
                "-q",
                "-p",
                "shell-client",
                "--bin",
                "shell-client",
            ])
            .current_dir(&root)
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .expect("build the standalone shell-client test fixture");
        assert!(
            status.success(),
            "shell-client fixture build failed: {status}"
        );
        let binary = target
            .join("debug")
            .join(format!("shell-client{}", std::env::consts::EXE_SUFFIX));
        assert!(
            binary.is_file(),
            "missing shell-client: {}",
            binary.display()
        );
        binary
    })
}

/// Copy the resource script and install its shared executable in the application home.
pub fn install_shell(resource: &Path, application_home: &Path) {
    std::fs::create_dir_all(application_home.join("bin")).unwrap();
    std::fs::copy(
        workspace_root().join("resources/tools/margatroid/bash/dev/shell.lua"),
        resource.join("shell.lua"),
    )
    .unwrap();
    std::fs::copy(shell_client(), application_home.join("bin/shell-client")).unwrap();
}

// This shared module also serves integration binaries that create only Lua fixtures.
#[allow(dead_code)]
pub fn copy_resource(source: &Path, destination: &Path, application_home: &Path) {
    std::fs::create_dir_all(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            // Packaged executables are installed only for resources that own them.
            if entry.file_name() != "bin" {
                copy_resource(&entry.path(), &target, application_home);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
    if source
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|alias| alias == "bash" || alias == "bash-exec")
    {
        install_shell(destination, application_home);
    }
}
