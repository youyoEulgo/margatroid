use std::path::PathBuf;

/// Cargo places integration tests in <profile>/deps, including custom target dirs.
pub fn runner() -> PathBuf {
    let path = std::env::var_os("MARGATROID_TEST_RUNNER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .ancestors()
                .nth(2)
                .unwrap()
                .join(format!("margatroid{}", std::env::consts::EXE_SUFFIX))
        });
    assert!(
        path.is_file(),
        "build margatroid in the test profile or set MARGATROID_TEST_RUNNER: {}",
        path.display()
    );
    path.canonicalize().unwrap()
}
