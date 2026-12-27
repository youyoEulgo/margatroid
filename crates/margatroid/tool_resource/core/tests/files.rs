use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use tool_resource_core::{
    read_injected_definition, read_tool_definition, read_tool_files, InjectedToolDefinition,
    ToolResourceErrorKind,
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "margatroid-three-files-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str, value: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, value).unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.0.parent() == Some(std::env::temp_dir().as_path())
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("margatroid-three-files-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn explicit_files_can_live_in_separate_directories_and_definition_does_not_load_script() {
    let descriptions = Fixture::new();
    let schemas = Fixture::new();
    let programs = Fixture::new();
    let desc = descriptions.file("description.md", "first description");
    let schema = schemas.file("input.schema.json", r#"{"type":"object"}"#);
    let script = programs.file("handler.lua", "return 1");
    let input = read_tool_files(&desc, &schema, &script).unwrap();
    assert_eq!(input.description_path, desc.canonicalize().unwrap());
    assert_eq!(input.schema_path, schema.canonicalize().unwrap());
    assert_eq!(input.script_path, script.canonicalize().unwrap());
    fs::remove_file(script).unwrap();
    fs::write(&desc, "changed description").unwrap();
    assert_eq!(
        read_tool_definition(&desc, &schema).unwrap().0,
        "changed description"
    );
    assert_eq!(
        read_tool_files(&desc, &schema, &programs.0.join("handler.lua"))
            .unwrap_err()
            .kind,
        ToolResourceErrorKind::FileMissing
    );
}

#[test]
fn dynamic_registration_accepts_inline_or_file_sources_and_requires_each_source_once() {
    let descriptions = Fixture::new();
    let schemas = Fixture::new();
    let desc = descriptions.file("description.md", "file description");
    let schema = schemas.file("input.schema.json", r#"{"type":"object"}"#);
    let files = serde_json::json!({"alias":"sample","description_path":desc,"schema_path":schema,"script_path":desc.with_file_name("main.lua")});
    let files: InjectedToolDefinition = serde_json::from_value(files.clone()).unwrap();
    assert_eq!(
        read_injected_definition(&files).unwrap(),
        (
            "file description".into(),
            serde_json::json!({"type":"object"})
        )
    );
    let inline = serde_json::json!({"alias":"sample","description":"inline description","input_schema":{"type":"object"},"script_path":desc.with_file_name("main.lua")});
    let valid: InjectedToolDefinition = serde_json::from_value(inline.clone()).unwrap();
    assert_eq!(
        read_injected_definition(&valid).unwrap().0,
        "inline description"
    );
    for field in ["description", "input_schema"] {
        let mut missing = inline.clone();
        missing.as_object_mut().unwrap().remove(field);
        let invalid: InjectedToolDefinition = serde_json::from_value(missing).unwrap();
        assert_eq!(
            read_injected_definition(&invalid).unwrap_err().kind,
            ToolResourceErrorKind::InvalidDefinition
        );
    }
    for (key, value) in [
        ("description_path", serde_json::json!(desc)),
        ("schema_path", serde_json::json!(schema)),
    ] {
        let mut mixed = inline.clone();
        mixed[key] = value;
        let invalid: InjectedToolDefinition = serde_json::from_value(mixed).unwrap();
        assert_eq!(
            read_injected_definition(&invalid).unwrap_err().kind,
            ToolResourceErrorKind::InvalidDefinition
        );
    }
    let mut missing_script = inline;
    missing_script
        .as_object_mut()
        .unwrap()
        .remove("script_path");
    assert!(serde_json::from_value::<InjectedToolDefinition>(missing_script).is_err());
}
