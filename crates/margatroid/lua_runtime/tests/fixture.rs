//! Shared by the core unit tests and the Driver integration tests, never installed.
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

pub fn program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        // Keep products beside the test executable, including with CARGO_TARGET_DIR.
        let test = std::env::current_exe().unwrap();
        let dir = test.parent().unwrap();
        let output = dir.join(format!(
            "{}-process-fixture{}",
            test.file_stem().unwrap().to_str().unwrap(),
            std::env::consts::EXE_SUFFIX
        ));
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/process_fixture.rs");
        let status = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args(["--edition=2024", "--crate-name", "process_fixture"])
            .arg(source)
            .arg("-o")
            .arg(&output)
            .status()
            .expect("compile process test fixture");
        assert!(status.success(), "process fixture build failed: {status}");
        output
    })
}
