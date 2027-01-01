use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_and_wait(command: &mut Command, root: &Path) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let config = format!("[server]\nbind='{address}'\n");
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("config.toml"), &config).unwrap();
    let log = std::fs::File::create(root.parent().unwrap().join("daemon.log")).unwrap();
    let mut child = Daemon(
        command
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if std::net::TcpStream::connect_timeout(&address, Duration::from_millis(50)).is_ok() {
            break;
        }
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "daemon exited before listening"
        );
        assert!(Instant::now() < deadline, "daemon did not become ready");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        std::fs::read_to_string(root.join("config.toml")).unwrap(),
        config
    );
    let models: toml::Value =
        toml::from_str(&std::fs::read_to_string(root.join("models.toml")).unwrap()).unwrap();
    assert!(models["models"].as_array().unwrap().is_empty());
    for directory in [
        "bin",
        "workspaces",
        "agent-drivers",
        "messages",
        "wrappers",
        "tools",
    ] {
        assert!(root.join(directory).is_dir());
        assert_eq!(std::fs::read_dir(root.join(directory)).unwrap().count(), 0);
    }
    for directory in ["prompts", "sandboxes"] {
        assert!(!root.join(directory).exists());
    }
    #[cfg(unix)]
    {
        assert!(Command::new("/bin/kill")
            .args(["-TERM", &child.0.id().to_string()])
            .status()
            .unwrap()
            .success());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = child.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline, "daemon did not shut down");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn daemon_initializes_missing_models_and_runtime_directories_with_default_home() {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_margatroid"));
    command
        .env(
            if cfg!(windows) { "USERPROFILE" } else { "HOME" },
            home.path(),
        )
        .env_remove("MARGATROID_DATA")
        .env_remove("MARGATROID_HOME");
    let root = home.path().join(".margatroid");
    start_and_wait(&mut command, &root);
    start_and_wait(&mut command, &root);
}

#[test]
fn daemon_uses_explicit_application_home_without_requiring_user_home() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("application");
    let mut command = Command::new(env!("CARGO_BIN_EXE_margatroid"));
    command
        .env_remove("MARGATROID_DATA")
        .env("MARGATROID_HOME", &root)
        .env_remove("HOME")
        .env_remove("USERPROFILE");
    start_and_wait(&mut command, &root);
    assert!(!directory.path().join(".margatroid").exists());
}

#[test]
fn daemon_preserves_invalid_existing_configuration_and_reports_the_error() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("application");
    std::fs::create_dir(&root).unwrap();
    let invalid = "[invalid TOML document";
    std::fs::write(root.join("config.toml"), invalid).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_margatroid"))
        .env_remove("MARGATROID_DATA")
        .env("MARGATROID_HOME", &root)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("config"));
    assert_eq!(
        std::fs::read_to_string(root.join("config.toml")).unwrap(),
        invalid
    );
}

#[test]
fn daemon_rejects_relative_application_home_before_creating_directories() {
    let directory = tempfile::tempdir().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_margatroid"))
        .current_dir(directory.path())
        .env_remove("MARGATROID_DATA")
        .env("MARGATROID_HOME", "relative")
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr)
        .contains("MARGATROID_HOME must be an absolute path"));
    assert!(!directory.path().join("relative").exists());
}

#[test]
fn relative_data_is_rejected_before_initializing_either_directory() {
    let temp = tempfile::tempdir().unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_margatroid"))
        .current_dir(temp.path())
        .env("MARGATROID_HOME", temp.path().join("resources"))
        .env("MARGATROID_DATA", "relative")
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr)
        .contains("MARGATROID_DATA must be an absolute path"));
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[cfg(windows)]
#[test]
fn packaged_server_initializes_only_the_roaming_data_directory() {
    let temp = tempfile::tempdir().unwrap();
    let install = temp.path().join("自选位置/Program Files/Margatroid");
    let roaming = temp.path().join("用户/Roaming");
    let data = roaming.join("Margatroid");
    std::fs::create_dir_all(install.join("bin")).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let exe = install.join("bin/margatroid-server.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_margatroid"), &exe).unwrap();
    std::fs::write(data.join("config.toml"), "[server]\nbind='127.0.0.1:0'\n").unwrap();
    let mut child = Daemon(
        Command::new(exe)
            .arg("--desktop-parent")
            .current_dir(temp.path())
            .env_remove("MARGATROID_HOME")
            .env_remove("MARGATROID_DATA")
            .env("APPDATA", &roaming)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    while !data.join("models.toml").is_file() {
        assert!(child.0.try_wait().unwrap().is_none() && Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(data.join("workspaces").is_dir());
    assert_eq!(std::fs::read_dir(&data).unwrap().count(), 3);
    assert_eq!(std::fs::read_dir(&install).unwrap().count(), 1);
    drop(child.0.stdin.take());
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(all(unix, feature = "warudoo"))]
#[test]
fn debug_session_requires_isolated_roots_and_ephemeral_loopback() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_margatroid"));
    command
        .env("HOME", &root)
        .env("SEKAIO_DEBUG_SOCKET", root.join("test.sock"))
        .env_remove("MARGATROID_DATA")
        .env_remove("MARGATROID_HOME");
    let out = command.output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("explicit resource and data roots"));
    assert!(!root.join(".margatroid").exists());
    let data = root.join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(
        data.join("config.toml"),
        "[server]\nbind='127.0.0.1:3939'\n",
    )
    .unwrap();
    let out = command
        .env("MARGATROID_HOME", &root)
        .env("MARGATROID_DATA", &data)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("127.0.0.1:0"));
}
