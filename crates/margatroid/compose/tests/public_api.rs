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
fn workspace_policy_rejects_registry_runtime_dependencies_in_business_plugins() {
    let root: toml::Value = include_str!("../../../../Cargo.toml").parse().unwrap();
    let fixture = tempfile::tempdir().unwrap();
    let manifest = fixture.path().join("Cargo.toml");
    fs::write(fixture.path().join("lib.rs"), "").unwrap();
    let mut config: toml::Value = r#"
[workspace]
[package]
name = "business-plugin"
version = "0.1.0"
edition = "2024"
[package.metadata.sekaio]
role = "plugin"
[lib]
path = "lib.rs"
[dependencies]
driver = { package = "sekaio-runtime", version = "0.1", optional = true }
[dev-dependencies]
sekaio-async-runtime = "0.1"
"#
    .parse()
    .unwrap();
    config["workspace"]
        .as_table_mut()
        .unwrap()
        .insert("metadata".into(), root["workspace"]["metadata"].clone());
    fs::write(&manifest, toml::to_string(&config).unwrap()).unwrap();
    let report = sekaio_architecture::check(&manifest).unwrap();
    assert!(report.errors.is_empty(), "{report:?}");
    assert!(report.failed());
    for name in ["sekaio-runtime", "sekaio-async-runtime"] {
        assert!(
            report
                .violations
                .iter()
                .any(|v| v.contains(&format!("business-plugin (Plugin) -> {name} (Plugin)"))),
            "{report:?}"
        );
    }
}

#[test]
fn domain_cores_are_independent_and_plugins_only_depend_on_cores() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let report = sekaio_architecture::check(&root.join("compose/Cargo.toml")).unwrap();
    assert_eq!(report.mode, sekaio_architecture::Mode::Strict);
    assert!(!report.failed(), "{report:?}");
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
            .contains_resource::<sekaio::runtime::RuntimeHandle>()
    );
    assert!(
        app.world()
            .contains_resource::<sekaio::executor::AsyncRuntimeHandle>()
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
