use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

// Cargo does not expose CARGO_BIN_EXE_* for examples. Ask it for the artifact
// instead of guessing the target directory, profile, or platform extension.
pub fn server() -> &'static Path {
    static SERVER: OnceLock<PathBuf> = OnceLock::new();
    SERVER.get_or_init(|| {
        let output = Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "build",
                "--locked",
                "--offline",
                "--example",
                "mcp-fixture",
                "--message-format=json-render-diagnostics",
            ])
            .stderr(std::process::Stdio::inherit())
            .output()
            .expect("build MCP fixture");
        assert!(output.status.success(), "MCP fixture build failed");
        output
            .stdout
            .split(|&b| b == b'\n')
            .filter_map(|line| serde_json::from_slice::<serde_json::Value>(line).ok())
            .find_map(|v| {
                (v["target"]["name"] == "mcp-fixture")
                    .then(|| v["executable"].as_str().map(PathBuf::from))
                    .flatten()
            })
            .expect("missing MCP fixture executable")
    })
}
