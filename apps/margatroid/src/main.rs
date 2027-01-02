//! Resolve resource and data paths, then run the server assembled by `compose::build_app`.
//! The Desktop and Server launch profiles both inspect this process, not the desktop shell.

#[path = "../../layout.rs"]
mod layout;
use compose::{build_app, ApplicationOptions};
use sekaio::runtime::RuntimeHandle;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
fn main() {
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!("Margatroid Nightly");
        return;
    }
    if std::env::args().nth(1).is_some_and(|arg| {
        matches!(
            arg.as_str(),
            "--margatroid-tool-supervisor" | "--margatroid-tool-worker"
        )
    }) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tool runtime initialization failed");
        std::process::exit(runtime.block_on(tool_plugin::runner_main()));
    }
    if let Err(error) = run() {
        eprintln!("margatroid: {error}");
        std::process::exit(1);
    }
}
fn initialize_home(resources: &std::path::Path, root: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write;
    if resources == root {
        for directory in [
            "bin",
            "agent-drivers",
            "messages",
            "wrappers",
            "tools",
            "skills",
        ] {
            std::fs::create_dir_all(resources.join(directory))?;
        }
    } else if !resources.is_dir() {
        return Err(std::io::Error::other(
            "MARGATROID_HOME must be an existing resource directory",
        ));
    }
    std::fs::create_dir_all(root.join("workspaces"))?;
    for (name, content) in [
        ("config.toml", "[server]\nbind = \"127.0.0.1:3939\"\n"),
        ("models.toml", "models = []\n"),
    ] {
        let path = root.join(name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(mut file) => {
                file.write_all(content.as_bytes())?;
                file.sync_all()?;
            }
            // Windows reports AccessDenied for CREATE_NEW on an existing directory.
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists
                    || (cfg!(windows)
                        && error.kind() == std::io::ErrorKind::PermissionDenied
                        && path.is_dir()) =>
            {
                if !std::fs::metadata(&path)?.is_file() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("{} must be a regular file", path.display()),
                    ));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn configure_allocator() {
    // Keep blocking workers from each retaining a large independent heap. A
    // fixed mmap threshold lets large transient wire buffers return on free.
    // Do not override a deployment's allocator or glibc malloc tuning.
    let tuned = std::env::vars_os().any(|(key, value)| {
        key.as_encoded_bytes().starts_with(b"MALLOC_")
            || key == "LD_PRELOAD"
            || (key == "GLIBC_TUNABLES"
                && value
                    .to_string_lossy()
                    .split(':')
                    .any(|s| s.starts_with("glibc.malloc.")))
    });
    if tuned {
        return;
    }
    // SAFETY: called once by the daemon before any application threads start.
    // Both options are glibc integer settings, not pointers or memory limits.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
    }
}

// Workers inherit this even when the Agent runs without a wrapper.
fn resource_search_path(
    resources: &std::path::Path,
    inherited: Option<&std::ffi::OsStr>,
) -> std::io::Result<std::ffi::OsString> {
    let bin = resources.join("bin");
    let paths = inherited
        .filter(|value| !value.is_empty())
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|path| path != &bin);
    std::env::join_paths(std::iter::once(bin.clone()).chain(paths)).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("cannot build PATH for {}: {error}", bin.display()),
        )
    })
}

fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    configure_allocator();
    #[cfg(all(unix, feature = "warudoo"))]
    let socket = std::env::var_os("SEKAIO_DEBUG_SOCKET").map(std::path::PathBuf::from);
    #[cfg(all(unix, feature = "warudoo"))]
    if let Some(path) = &socket {
        if path.as_os_str().is_empty()
            || std::env::var_os("MARGATROID_HOME").is_none()
            || std::env::var_os("MARGATROID_DATA").is_none()
        {
            return Err("Warudoo requires explicit resource and data roots".into());
        }
        // Never pass the editor endpoint to workers or tools.
        std::env::remove_var("SEKAIO_DEBUG_SOCKET");
    }
    let runner_path = std::env::current_exe()?;
    let roots = layout::Layout::resolve(&runner_path, false)?;
    // Publish the roots and search path before any worker threads start.
    let path = resource_search_path(&roots.resources, std::env::var_os("PATH").as_deref())?;
    std::env::set_var("PATH", path);
    std::env::set_var("MARGATROID_HOME", &roots.resources);
    std::env::set_var("MARGATROID_DATA", &roots.data);
    initialize_home(&roots.resources, &roots.data)?;
    let options = ApplicationOptions {
        resource_root: roots.resources,
        data_root: roots.data,
        runner_path,
    };
    let mut app = build_app(options.clone())?;
    // Validate the resolved configuration before Startup can bind any service.
    #[cfg(all(unix, feature = "warudoo"))]
    if socket.is_some()
        && app
            .world()
            .get_resource::<config_core::MargatroidConfig>()
            .map(|config| config.server_bind())
            != Some(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
    {
        return Err("Warudoo requires server.bind = '127.0.0.1:0'".into());
    }
    tracing::info!(
        "margatroid: starting Nightly (data directory: {})",
        options.data_root.display()
    );
    tracing::info!("resource directory: {}", options.resource_root.display());
    let server = app
        .world()
        .get_resource::<axum_core::AxumHandle>()
        .expect("Axum service installed")
        .clone();
    let reported = std::cell::Cell::new(false);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let stopping = Arc::new(AtomicBool::new(false));
    let handle = app
        .world()
        .get_resource::<RuntimeHandle>()
        .expect("application runtime installed")
        .clone();
    // Only an explicitly managed child watches its private stdin pipe. The
    // desktop closes the write end on quit (also on crash); normal CLI and
    // worker processes keep their existing stdin and signal semantics.
    let desktop =
        std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--desktop-parent"));
    if desktop {
        let stop = stopping.clone();
        let wake = handle.clone();
        std::thread::Builder::new()
            .name("desktop-parent".into())
            .spawn(move || {
                let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
                request_shutdown(&stop, &wake);
            })?;
    }
    let listener = {
        let _entered = runtime.enter();
        listen_for_shutdown(stopping.clone(), handle.clone())?
    };
    #[cfg(all(unix, feature = "warudoo"))]
    let connection = socket
        .as_deref()
        .map(|path| sekaio_runtime::debug::connect(app.driver_mut(), path, false))
        .transpose()?;
    app.run_until(|| {
        #[cfg(all(unix, feature = "warudoo"))]
        if connection.as_ref().is_some_and(|debug| debug.is_finished()) {
            return true;
        }
        if stopping.load(Ordering::Acquire) || server.is_stopped() {
            return true;
        }
        if let Some(address) = server.local_address().filter(|_| !reported.get()) {
            let browser_address = match address.ip() {
                std::net::IpAddr::V4(ip) if ip.is_unspecified() => {
                    std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, address.port()))
                }
                std::net::IpAddr::V6(ip) if ip.is_unspecified() => {
                    std::net::SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, address.port()))
                }
                _ => address,
            };
            tracing::info!("margatroid: started successfully (listening on {address})");
            tracing::info!("Webui:  http://{browser_address}/");
            tracing::info!("WebSocket: ws://{browser_address}/ws");
            if desktop {
                use std::io::Write;
                let mut out = std::io::stdout().lock();
                if writeln!(out, "MARGATROID_READY {browser_address}")
                    .and_then(|_| out.flush())
                    .is_err()
                {
                    request_shutdown(&stopping, &handle);
                }
            }
            reported.set(true);
        }
        false
    });
    #[cfg(all(unix, feature = "warudoo"))]
    drop(connection);
    let shutdown = runtime.block_on(async {
        let result = loop {
            match compose::shutdown_app(&mut app).await {
                Ok(()) => break Ok(()),
                // The installed Axum service reports its final error after domain drain.
                Err(error) if error.domain == "axum" => break Err(error),
                Err(error) => {
                    tracing::error!(
                        "margatroid: cleanup is not complete: {error}; continuing to supervise"
                    );
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            }
        };
        listener.abort();
        let _ = listener.await;
        result
    });
    drop(app);
    if let Err(error) = shutdown {
        return Err(Box::new(error));
    }
    tracing::info!("margatroid: shutdown complete");
    Ok(())
}

fn request_shutdown(stopping: &AtomicBool, handle: &RuntimeHandle) {
    if !stopping.swap(true, Ordering::AcqRel) {
        tracing::info!("margatroid: shutdown requested; waiting for tasks and child processes to finish cleanup");
        handle.wake();
    } else {
        tracing::info!("margatroid: cleanup is still in progress");
    }
}

#[cfg(unix)]
fn listen_for_shutdown(
    stopping: Arc<AtomicBool>,
    handle: RuntimeHandle,
) -> std::io::Result<tokio::task::JoinHandle<()>> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(tokio::spawn(async move {
        loop {
            tokio::select! {
                value = interrupt.recv() => if value.is_none() { break; },
                value = terminate.recv() => if value.is_none() { break; },
            }
            request_shutdown(&stopping, &handle);
        }
    }))
}

#[cfg(not(unix))]
fn listen_for_shutdown(
    stopping: Arc<AtomicBool>,
    handle: RuntimeHandle,
) -> std::io::Result<tokio::task::JoinHandle<()>> {
    Ok(tokio::spawn(async move {
        loop {
            if let Err(error) = tokio::signal::ctrl_c().await {
                tracing::error!("margatroid: signal listener failed: {error}");
                request_shutdown(&stopping, &handle);
                break;
            }
            request_shutdown(&stopping, &handle);
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_bin_precedes_inherited_paths_without_adding_empty_entries() {
        let dir = tempfile::tempdir().unwrap();
        let resources = dir.path().join("资源 home");
        let bin = resources.join("bin");
        let other = dir.path().join("other bin");
        let last = dir.path().join("last");
        let original = std::env::join_paths([&other, &bin, &last]).unwrap();
        let path = resource_search_path(&resources, Some(&original)).unwrap();
        assert_eq!(
            std::env::split_paths(&path).collect::<Vec<_>>(),
            [bin.clone(), other, last]
        );
        for inherited in [None, Some(std::ffi::OsStr::new(""))] {
            assert_eq!(
                resource_search_path(&resources, inherited).unwrap(),
                bin.as_os_str()
            );
        }
    }

    #[test]
    fn initial_home_contains_empty_routes_and_only_runtime_structure() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("application");
        initialize_home(&root, &root).unwrap();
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
        let config: toml::Value =
            toml::from_str(&std::fs::read_to_string(root.join("config.toml")).unwrap()).unwrap();
        assert_eq!(config["server"]["bind"].as_str(), Some("127.0.0.1:3939"));
        let models: toml::Value =
            toml::from_str(&std::fs::read_to_string(root.join("models.toml")).unwrap()).unwrap();
        assert!(models["models"].as_array().unwrap().is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in ["config.toml", "models.toml"] {
                assert_eq!(
                    std::fs::metadata(root.join(name))
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o777,
                    0o600
                );
            }
        }
    }

    #[test]
    fn initial_home_preserves_existing_files_and_only_fills_missing_ones() {
        let root = tempfile::tempdir().unwrap();
        let custom = "[server]\nbind='127.0.0.1:0'\n";
        std::fs::write(root.path().join("config.toml"), custom).unwrap();
        initialize_home(root.path(), root.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.path().join("config.toml")).unwrap(),
            custom
        );
        let invalid = "existing invalid model document";
        std::fs::write(root.path().join("models.toml"), invalid).unwrap();
        initialize_home(root.path(), root.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.path().join("models.toml")).unwrap(),
            invalid
        );
    }

    #[test]
    fn initial_home_rejects_configuration_paths_that_are_directories() {
        for name in ["config.toml", "models.toml"] {
            let root = tempfile::tempdir().unwrap();
            std::fs::create_dir(root.path().join(name)).unwrap();
            assert_eq!(
                initialize_home(root.path(), root.path())
                    .unwrap_err()
                    .kind(),
                std::io::ErrorKind::InvalidInput
            );
            assert!(root.path().join(name).is_dir());
        }
    }
}
