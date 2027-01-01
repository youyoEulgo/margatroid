use sekaio_architecture::{analyze, check, Mode, Role};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[test]
fn every_pair_has_an_explicit_policy() {
    use Role::*;
    let roles = [Foundation, Core, Plugin, Compose, App];
    for (i, source) in roles.iter().enumerate() {
        for (j, target) in roles.iter().enumerate() {
            assert_eq!(
                source.permits(*target),
                j == 0 || (i > j && !(*source == App && *target == Plugin)),
                "{source:?} -> {target:?}"
            );
        }
    }
}

fn fixture(name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    for (pkg, settings) in [
        (
            "base",
            r#"
[dependencies]
renamed = { workspace = true, optional = true }
[dev-dependencies]
logic = { path = "../logic" }
[build-dependencies]
assembly = { path = "../assembly" }
[target.'cfg(windows)'.dependencies]
application = { path = "../application" }
"#,
        ),
        ("logic", "[package.metadata.sekaio]\nrole='core'"),
        (
            "worker",
            "[package.metadata.sekaio]\nrole='plugin'\n[dependencies]\nlogic={path='../logic'}",
        ),
        ("assembly", "[package.metadata.sekaio]\nrole='compose'"),
        ("application", "[package.metadata.sekaio]\nrole='app'"),
        (
            "gate",
            &format!(
                "[build-dependencies]\nsekaio-architecture = {{ path = {:?} }}",
                env!("CARGO_MANIFEST_DIR")
            ),
        ),
    ] {
        let dir = root.join(pkg);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname='{pkg}'\nversion='0.1.0'\nedition='2021'\n{settings}\n"),
        )
        .unwrap();
    }
    fs::write(
        root.join("gate/build.rs"),
        "fn main(){sekaio_architecture::check_build();}",
    )
    .unwrap();
    configure(&root, "strict");
    root
}
fn configure(root: &Path, mode: &str) {
    fs::write(
        root.join("Cargo.toml"),
        format!(
            r#"[workspace]
resolver='2'
members=['gate','base','logic','worker','assembly','application']
default-members=['gate']
[workspace.metadata.sekaio]
architecture='{mode}'
[workspace.dependencies]
renamed={{package='worker',path='worker'}}
"#
        ),
    )
    .unwrap();
}

#[test]
fn aggregate_inactive_edges_from_other_members_and_preserve_context() {
    let root = fixture("edges");
    let report = check(&root.join("gate/Cargo.toml")).unwrap();
    assert!(report.failed());
    assert_eq!(report.checked_edges, 5);
    assert_eq!(report.violations.len(), 4);
    for text in [
        "alias=renamed, optional",
        "[dev]",
        "[build]",
        "target=cfg(windows)",
    ] {
        assert!(
            report.violations.iter().any(|e| e.contains(text)),
            "{report:?}"
        );
    }
    let output = Command::new(env!("CARGO_BIN_EXE_sekaio-architecture"))
        .arg(root.join("Cargo.toml"))
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["violations"], serde_json::json!(report.violations));
}

#[test]
fn invalid_config_and_package_exemptions_do_not_silently_disable_checks() {
    let root = fixture("settings");
    let mut meta = cargo_metadata::MetadataCommand::new()
        .manifest_path(root.join("Cargo.toml"))
        .no_deps()
        .other_options(vec!["--offline".into()])
        .exec()
        .unwrap();
    meta.workspace_metadata = serde_json::json!({"sekaio":{"architecture":"strcit"}});
    assert!(analyze(&meta).failed());
    meta.workspace_metadata = serde_json::json!({"sekaio":{"architecture":"warn"}});
    let report = analyze(&meta);
    assert_eq!(report.mode, Mode::Warn);
    assert!(!report.failed());
    assert_eq!(report.violations.len(), 4);
    for pkg in &mut meta.packages {
        match pkg.name.as_str() {
            "application" => pkg.metadata = serde_json::json!({"sekaio":{"role":"unknown"}}),
            "logic" => {
                pkg.metadata = serde_json::json!({"sekaio":{"role":"core","allow":["worker"]}})
            }
            _ => {}
        }
    }
    let report = analyze(&meta);
    assert!(report.failed());
    assert_eq!(report.errors.len(), 2);
    meta.workspace_metadata = serde_json::Value::Null;
    let report = analyze(&meta);
    assert_eq!(report.mode, Mode::Off);
    assert!(!report.failed());
    assert_eq!(report.checked_edges, 0);
}

#[test]
fn real_build_rechecks_workspace_and_sibling_manifests() {
    let root = fixture("build");
    let run = |success: bool| {
        let output = Command::new(env!("CARGO"))
            .current_dir(&root)
            .args(["check", "--offline", "--color", "never"])
            .env("CARGO_TARGET_DIR", root.join("target"))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert_eq!(output.status.success(), success, "{stderr}");
        stderr
    };
    configure(&root, "off");
    assert!(!run(true).contains("is not allowed"));
    configure(&root, "warn");
    let warnings = run(true);
    assert!(
        warnings.contains("warning:") && warnings.contains("is not allowed"),
        "{warnings}"
    );
    configure(&root, "strict");
    let errors = run(false);
    for kind in ["alias=renamed", "[dev]", "[build]", "target=cfg(windows)"] {
        assert!(errors.contains(kind), "{errors}");
    }
    fs::write(
        root.join("base/Cargo.toml"),
        "[package]\nname='base'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    assert!(!run(true).contains("is not allowed"));
    // A change outside the gate's Cargo dependency graph must invalidate a successful build.
    fs::write(root.join("logic/Cargo.toml"), "[package]\nname='logic'\nversion='0.1.0'\nedition='2021'\n[package.metadata.sekaio]\nrole='plugin'\n").unwrap();
    assert!(run(false).contains("worker (Plugin) -> logic (Plugin)"));
}

#[test]
fn nested_runtime_plugins_are_not_a_facade_escape() {
    let root = fixture("external");
    let manifest = root.join("Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        manifest,
        text.replace("[workspace]", "[workspace]\nexclude=['vendor/runtime']"),
    )
    .unwrap();
    let vendor = root.join("vendor/runtime");
    fs::create_dir_all(vendor.join("src")).unwrap();
    fs::write(vendor.join("src/lib.rs"), "").unwrap();
    fs::write(vendor.join("Cargo.toml"),"[workspace]\n[package]\nname='runtime'\nversion='1.0.0'\nedition='2021'\n[package.metadata.sekaio]\nrole='plugin'\n").unwrap();
    let file = root.join("worker/Cargo.toml");
    let mut text = fs::read_to_string(&file).unwrap();
    text.push_str("hidden={path='../vendor/runtime',package='runtime',optional=true}\n");
    fs::write(file, text).unwrap();
    let report = check(&root.join("Cargo.toml")).unwrap();
    assert!(
        report
            .violations
            .iter()
            .any(|v| v.contains("worker (Plugin) -> runtime (Plugin)")),
        "{report:?}"
    );
}
