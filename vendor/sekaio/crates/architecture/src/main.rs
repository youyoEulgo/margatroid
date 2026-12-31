use std::{path::PathBuf, process::ExitCode};
fn main() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut manifest = None;
    let mut json = false;
    for arg in std::env::args_os().skip(1) {
        if arg == "--json" {
            json = true;
        } else if manifest.replace(PathBuf::from(arg)).is_some() {
            return Err("usage: sekaio-architecture [Cargo.toml] [--json]".into());
        }
    }
    let report = sekaio_architecture::check(&manifest.unwrap_or_else(|| "Cargo.toml".into()))?;
    if json {
        serde_json::to_writer_pretty(std::io::stdout().lock(), &report)?;
        println!();
    } else {
        for error in &report.errors {
            eprintln!("configuration error: {error}");
        }
        for violation in &report.violations {
            eprintln!("{violation}");
        }
        eprintln!(
            "Sekaio {:?}: {} workspace dependencies, {} violations, {} configuration errors",
            report.mode,
            report.checked_edges,
            report.violations.len(),
            report.errors.len()
        );
    }
    Ok(if report.failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
