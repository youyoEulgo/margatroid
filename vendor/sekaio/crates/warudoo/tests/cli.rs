//! Exercise the actual Cargo subcommand boundary without GPUI or a display.
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn cli(root: &Path, args: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cargo-warudoo"));
    cmd.current_dir(root)
        .arg("warudoo")
        .args(args.split_whitespace())
        .arg("--json");
    cmd
}
fn run(root: &Path, args: &str) -> Value {
    let out = cli(root, args).output().unwrap();
    assert!(
        out.status.success(),
        "{args}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}
fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let framework = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    fs::write(dir.path().join("Cargo.toml"),format!("[workspace]\nmembers=[]\nresolver='3'\n[workspace.dependencies]\nsekaio={{path={framework:?},default-features=false}}\n")).unwrap();
    dir
}
#[test]
fn plans_and_applies_combined_source_and_dependency_changes() {
    let dir = workspace();
    let root = dir.path();
    let before = fs::read(root.join("Cargo.toml")).unwrap();
    let plan = run(root, "new-application demo --dry-run");
    assert_eq!(plan["changes"].as_array().unwrap().len(), 5);
    assert_eq!(fs::read(root.join("Cargo.toml")).unwrap(), before);
    assert!(!root.join("apps").exists());
    run(root, "new-application demo");
    run(root, "new-plugin motion");
    let generated = fs::read_to_string(root.join("apps/demo/compose/Cargo.toml")).unwrap();
    assert!(generated.contains("features = [\"macros\"]"));
    assert!(
        run(root, "discover")["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "run_motion")
    );
    run(root, "new-system advance --package motion --apply");
    let mount = "compose mount-system Demo Update motion::advance";
    let plan = run(root, mount);
    assert_eq!(plan["changes"].as_array().unwrap().len(), 2);
    let path = root.join("apps/demo/compose");
    for file in ["Cargo.toml", "src/lib.rs"] {
        assert!(
            !fs::read_to_string(path.join(file))
                .unwrap()
                .contains("motion")
        );
    }
    let invalid = cli(root, &format!("{mount} --dry-run --apply"))
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(serde_json::from_slice::<Value>(&invalid.stderr).unwrap()["error"].is_string());
    run(root, &format!("{mount} --apply"));
    for file in ["Cargo.toml", "src/lib.rs"] {
        assert!(
            fs::read_to_string(path.join(file))
                .unwrap()
                .contains("motion")
        );
    }
    assert_eq!(run(root, "inspect motion::advance")["kind"], "System");
    assert_eq!(run(root, "check")["ok"], true);
}

#[test]
fn composition_edits_add_plugins_only_to_compose() {
    let dir = workspace();
    let root = dir.path();
    run(root, "new-application demo");
    let compose = root.join("apps/demo/compose");
    let app = root.join("apps/demo/app/Cargo.toml");
    let original = fs::read_to_string(&app).unwrap();
    assert!(!original.contains("sekaio ="));
    assert!(!original.contains("sekaio-runtime"));
    let manifest = compose.join("Cargo.toml");
    let source = compose.join("src/lib.rs");
    let initial = fs::read_to_string(&manifest).unwrap();
    assert!(initial.contains("crates/runtime"));
    let bare = initial.split("sekaio-runtime").next().unwrap();
    fs::write(&manifest, bare).unwrap();
    fs::write(&source, "sekaio::compose! { pub Demo { schedules {} } }\n").unwrap();
    let edit = "compose runtime Demo --async";
    assert_eq!(run(root, edit)["changes"].as_array().unwrap().len(), 2);
    assert_eq!(fs::read_to_string(&manifest).unwrap(), bare);
    run(root, &format!("{edit} --apply"));
    let async_only = fs::read_to_string(&manifest).unwrap();
    assert!(async_only.contains("crates/async-runtime"));
    assert!(!async_only.contains("sekaio-runtime"));
    run(root, "compose add-schedule Demo Update --apply");
    assert!(
        fs::read_to_string(&manifest)
            .unwrap()
            .contains("crates/runtime")
    );
    fs::write(&manifest, async_only).unwrap();
    run(
        root,
        "new-builder Game --standard --package demo_compose --apply",
    );
    assert!(
        fs::read_to_string(&manifest)
            .unwrap()
            .contains("crates/runtime")
    );
    fs::write(root.join("apps/demo/app/src/main.rs"), "fn main() {}").unwrap();
    run(root, "entry set demo_app Game --runtime --apply");
    assert_eq!(fs::read_to_string(&app).unwrap(), original);
    assert_eq!(run(root, "entry inspect demo_app")["runtime"], true);
}

#[cfg(unix)]
#[test]
#[ignore = "builds a temporary debug host and exercises commands in separate processes"]
fn run_control_profile_stop() {
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Stdio},
        sync::mpsc,
        thread,
        time::Duration,
    };
    struct Owner(Child);
    impl Drop for Owner {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let dir = workspace();
    let root = dir.path();
    run(root, "new-application demo");
    run(root, "new-plugin motion");
    run(
        root,
        "compose mount-system Demo Update motion::run_motion --apply",
    );
    run(root, "compose runtime Demo --fixed 60 --apply");
    assert_eq!(run(root, "run demo_app")["trusted"], false);
    let mut owner = Owner(
        cli(root, "run demo_app --trusted")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = owner.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            tx.send(line.unwrap()).unwrap();
        }
    });
    let ready = rx.recv_timeout(Duration::from_secs(120)).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&ready).unwrap()["state"],
        "connected"
    );
    let n = run(root, "pause")["frame"].as_u64().unwrap();
    let after = run(root, "step 3");
    assert_eq!(after["frame"], n + 3);
    assert_eq!(after["paused"], true);
    assert_eq!(run(root, "status")["frame"], n + 3);
    assert!(run(root, "frame")["elapsed_ns"].is_number());
    assert_eq!(run(root, &format!("frame {}", n + 1))["systems"], 1);
    assert_eq!(run(root, "stats --last 3")["samples"], 3);
    run(root, "resume");
    let profile = run(root, "profile --frames 5 --export capture.json");
    assert_eq!(profile["systems"][0]["calls"], 5);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(root.join("capture.json")).unwrap()).unwrap(),
        profile
    );
    run(root, "stop");
    assert!(
        rx.recv_timeout(Duration::from_secs(5))
            .is_err_and(|e| matches!(e, mpsc::RecvTimeoutError::Disconnected))
    );
    assert!(owner.0.wait().unwrap().success());
    assert!(!cli(root, "status").output().unwrap().status.success());
}

#[cfg(unix)]
#[test]
#[ignore = "builds and checks native release artifacts with and without transitive inspection"]
fn release_requires_trust_and_rejects_transitive_inspection() {
    let dir = workspace();
    let root = dir.path();
    run(root, "new-application demo");
    // A native main has an observable effect that a temporary composition host lacks.
    let main = root.join("apps/demo/app/src/main.rs");
    fs::write(
        &main,
        r#"fn main(){
        let mut app=demo_compose::build_app();
        app.tick();
        std::fs::write("ran", "native").unwrap();
    }"#,
    )
    .unwrap();
    let export = root.join("standalone");
    let preview = "build demo_app --release --export standalone";
    assert_eq!(run(root, preview)["built"], false);
    assert!(!export.exists());
    let build = format!("{preview} --trusted");
    let lock = || {
        assert!(
            Command::new("cargo")
                .current_dir(root)
                .args(["generate-lockfile", "--offline"])
                .status()
                .unwrap()
                .success()
        )
    };
    lock();
    let result = run(root, &build);
    assert_eq!(result["built"], true);
    assert!(!root.join("ran").exists());
    assert!(
        Command::new(&export)
            .current_dir(root)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(fs::read(root.join("ran")).unwrap(), b"native");
    let bytes = fs::read(&export).unwrap();
    assert!(!cli(root, &build).output().unwrap().status.success());
    assert_eq!(fs::read(&export).unwrap(), bytes);
    let manifest = root.join("apps/demo/compose/Cargo.toml");
    let clean = fs::read_to_string(&manifest).unwrap();
    for feature in ["inspector", "debug-ipc"] {
        fs::write(
            &manifest,
            clean.replace(
                "sekaio-runtime = {",
                &format!("sekaio-runtime = {{ features = ['{feature}'],"),
            ),
        )
        .unwrap();
        lock();
        for _ in 0..2 {
            let out = cli(root, "build demo_app --release --trusted --export blocked")
                .output()
                .unwrap();
            assert!(!out.status.success());
            let error = String::from_utf8_lossy(&out.stderr);
            assert!(
                error.contains("inspector")
                    || error.contains("debug-protocol")
                    || error.contains("debug-ipc"),
                "{error}"
            );
            assert!(!root.join("blocked").exists());
        }
    }
}

#[test]
fn documentation_follows_each_definition_and_survives_edits() {
    let dir = workspace();
    let root = dir.path();
    run(root, "new-application demo");
    let lib = root.join("apps/demo/compose/src/lib.rs");
    let main = root.join("apps/demo/app/src/main.rs");
    fs::write(&main, "//! Native entry.\n\nfn main() {}\n").unwrap();
    let compose = fs::read_to_string(&lib).unwrap().replace(
        "pub Demo {",
        "/// Client loop.\n    /// Runs locally.\n    pub Demo {",
    );
    fs::write(
        &lib,
        format!(
            r#"//! Composition library.
{compose}
/// Component docs
#[derive(sekaio::Component)] struct Position;
/// Event docs
#[derive(sekaio::Event)] struct Ping;
/// Resource docs
#[derive(sekaio::Resource)] struct Clock;
/// Schedule docs
#[derive(sekaio::Schedule)] #[sekaio(once)] struct Init;
/// System docs
#[sekaio::system(always)] fn step(_: &mut sekaio::World) {{}}
/// AsyncTask docs
#[sekaio::async_task] async fn fetch() {{}}
"#
        ),
    )
    .unwrap();
    let items = run(root, "list definitions");
    let items = items.as_array().unwrap();
    assert_eq!(items.len(), 6);
    for d in items {
        assert_eq!(d["docs"], format!("{} docs", d["kind"].as_str().unwrap()));
    }
    assert_eq!(run(root, "inspect Ping")["docs"], "Event docs");
    assert_eq!(
        run(root, "list packages --package demo_compose")[0]["target_docs"][0]["docs"],
        "Composition library."
    );
    assert_eq!(
        run(root, "list compositions")[0]["docs"],
        "Client loop.\nRuns locally."
    );
    run(root, "compose runtime Demo --fixed 30 --apply");
    assert_eq!(
        run(root, "compose inspect Demo")["docs"],
        "Client loop.\nRuns locally."
    );
    run(root, "entry set demo_app Demo --tick --apply");
    assert_eq!(run(root, "entry inspect demo_app")["docs"], "Native entry.");
    assert!(
        fs::read_to_string(main)
            .unwrap()
            .starts_with("//! Native entry.\n\n")
    );
}

#[test]
#[cfg(unix)]
fn profile_discovery_and_preview_do_not_run_commands() {
    let dir = workspace();
    let root = dir.path();
    fs::write(root.join("Warudoo.toml"),"[launch.gui]\nentry='target/gui'\nprepare=['touch','prepared']\nenv={EXAMPLE='private-value'}\n").unwrap();
    assert_eq!(run(root, "launches")[0]["id"], "gui");
    let preview = run(root, "run --launch gui");
    assert_eq!(preview["trusted"], false);
    assert!(!preview.to_string().contains("private-value"));
    assert!(!root.join("prepared").exists());
}

#[test]
fn project_search_and_directed_event_focus() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='sekaio'\nversion='0.1.0'\nedition='2024'\n[workspace]\n",
    )
    .unwrap();
    fs::write(
        root.join("src/lib.rs"),
        r#"
        #[derive(Event)] struct Begin;
        #[derive(Event)] struct Done;
        #[derive(Event)] struct Other;
        #[derive(Component)] struct Data;
        #[system(always, emits(Begin, Other))] fn produce() {}
        #[system(on(Begin), spawns(Worker))] fn start() {}
        #[async_task(emits(Done))] enum Worker {}
        #[system(on(Done))] fn finish() {}
    "#,
    )
    .unwrap();
    let rows = run(
        root,
        "search t:system ON:begin spawns:work --package sekaio",
    );
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["name"], "start");
    let graph = run(root, "trace Begin --package sekaio");
    assert_eq!(graph["mode"], "static");
    assert_eq!(
        graph["nodes"][graph["focus"].as_u64().unwrap() as usize]["name"],
        "Begin"
    );
    assert_eq!(graph["edges"].as_array().unwrap().len(), 5);
    assert!(
        !graph["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Other")
    );
    let part = run(root, "trace sekaio::Begin --upstream 0 --downstream 2");
    assert_eq!(part["edges"].as_array().unwrap().len(), 2);
    assert!(
        part["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "Worker")
    );
    let only = run(root, "trace Done --upstream 0 --downstream 0");
    assert_eq!(only["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(only["edges"], serde_json::json!([]));
    assert_eq!(
        run(root, "graph events"),
        run(root, "graph events --mode static")
    );
    for bad in [
        "trace Data",
        "trace Begin --upstream -1",
        "trace Begin --mode invalid",
        "trace Begin --apply",
        "trace Begin --upstream 1 --upstream 2",
        "search --apply",
    ] {
        assert!(!cli(root, bad).output().unwrap().status.success(), "{bad}");
    }
}
