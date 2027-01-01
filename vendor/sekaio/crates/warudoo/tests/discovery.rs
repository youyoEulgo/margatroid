use std::path::Path;
use warudoo_core::discovery::discover;

#[test]
fn indexes_sources_without_compiling_or_registering_them() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture/Cargo.toml");
    let index = discover(&path).unwrap();
    assert_eq!(index.definitions.len(), 4);
    let find = |name: &str| index.definitions.iter().find(|d| d.name == name).unwrap();
    assert_eq!(find("Unused").requires_listener, Some(false));
    let sys = find("dormant");
    assert_eq!(sys.module, "index_fixture::hidden::nested");
    assert_eq!(sys.line, 4);
    assert_eq!(sys.file, Path::new("src/custom.rs"));
    assert!(sys.docs.contains("Not installed"));
    assert_eq!(sys.always, Some(false));
    assert_eq!(sys.relations["on"], sys.relations["emits"]);
    assert_eq!(find("NeverCompiled").conditions.len(), 1);
    assert_eq!(index.diagnostics.len(), 2);
    assert!(
        index
            .diagnostics
            .iter()
            .any(|e| e.contains("duplicate `Unused` in `on`"))
    );
    assert!(
        index
            .diagnostics
            .iter()
            .any(|e| e.contains("both `reads` and `writes`"))
    );
    assert_eq!(
        serde_json::to_string(&index).unwrap(),
        serde_json::to_string(&discover(&path).unwrap()).unwrap()
    );
}

#[test]
fn indexes_every_kind_across_workspace_targets() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let index = discover(&path).unwrap();
    assert!(index.diagnostics.is_empty(), "{:?}", index.diagnostics);
    for kind in [
        "Component",
        "Resource",
        "Event",
        "Schedule",
        "System",
        "AsyncTask",
    ] {
        assert!(
            index
                .definitions
                .iter()
                .any(|d| d.target == "definitions" && d.kind == kind),
            "{kind}"
        );
    }
    assert!(index.definitions.iter().any(|d| d.target == "counter"
        && d.name == "increment"
        && d.relations["writes"] == ["Counter"]));
}
