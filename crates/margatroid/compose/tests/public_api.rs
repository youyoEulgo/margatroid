use compose::{ApplicationOptions, build_app};
use std::fs;

#[test]
fn assembly_reports_domain_and_path_before_starting_services() {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("workspaces")).unwrap();
    let options = ApplicationOptions {
        resource_root: root.path().to_owned(),
        data_root: root.path().to_owned(),
        runner_path: std::env::current_exe().unwrap(),
    };
    let error = build_app(options.clone())
        .err()
        .expect("missing config should fail");
    assert_eq!(error.domain, "config");
    assert_eq!(
        error.path,
        root.path().canonicalize().unwrap().join("config.toml")
    );
    fs::write(
        root.path().join("config.toml"),
        "[server]\nbind='127.0.0.1:0'\n",
    )
    .unwrap();
    let error = build_app(options)
        .err()
        .expect("missing model routes should fail");
    assert_eq!(error.domain, "inference");
    assert_eq!(
        error.path,
        root.path().canonicalize().unwrap().join("models.toml")
    );
    assert!(!root.path().join("workspaces/agents").exists());
}

#[test]
fn domain_cores_are_independent_and_plugins_only_depend_on_cores() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let report = sekaio_architecture::check(&root.join("compose/Cargo.toml")).unwrap();
    assert_eq!(report.mode, sekaio_architecture::Mode::Strict);
    assert!(!report.failed(), "{report:?}");
    // Include the actual runtime plugins, not just same-workspace dependencies.
    for plugin in ["runtime", "async-runtime"] {
        assert!(
            report
                .manifests
                .iter()
                .any(|path| path.ends_with(format!("vendor/sekaio/crates/{plugin}/Cargo.toml")))
        );
    }
    for package in ["protocol_next", "protocol", "message"] {
        let manifest = root.join(package).join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let document: toml::Value = fs::read_to_string(manifest).unwrap().parse().unwrap();
        if package == "protocol" && root.join("protocol_next").is_dir() {
            continue;
        }
        for (_, dep) in document["dependencies"].as_table().unwrap() {
            assert!(
                dep.get("path").is_none(),
                "{package} must have only general library dependencies"
            );
        }
    }
}

#[tokio::test]
async fn server_plan_is_complete_before_the_first_tick() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("config.toml"),
        "[server]\nbind='127.0.0.1:0'\n",
    )
    .unwrap();
    fs::write(root.path().join("models.toml"), "models=[]\n").unwrap();
    let mut app = build_app(ApplicationOptions {
        resource_root: root.path().into(),
        data_root: root.path().into(),
        runner_path: std::env::current_exe().unwrap(),
    })
    .unwrap();
    // Production Drivers are tool tasks; execution accesses storage directly.
    assert!(app.has_listener::<tool_core::ToolExecuteRequest>());
    assert!(app.has_listener::<inference_core::InferenceRequest>());
    assert!(app.has_listener::<client_core::RegisterClient>());
    assert!(app.has_listener::<client_core::ClientDisconnected>());
    assert!(!app.has_listener::<storage_core::StorageRequest>());
    assert!(!app.has_listener::<lua_runtime_core::StartDriverLuaVm>());
    assert!(
        !app.world()
            .contains_resource::<lua_runtime_plugin::VmThreads>()
    );
    assert_eq!(app.schedule_snapshot().total_frames, 0);
    assert!(
        app.world()
            .contains_resource::<sekaio_runtime_core::RuntimeHandle>()
    );
    assert!(
        app.world()
            .contains_resource::<sekaio_async_runtime_core::AsyncRuntimeHandle>()
    );
    assert!(
        app.world()
            .get_resource::<axum_core::AxumHandle>()
            .unwrap()
            .local_address()
            .is_none()
    );
    compose::shutdown_app(&mut app).await.unwrap();
}
