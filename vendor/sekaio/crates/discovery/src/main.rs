use std::path::PathBuf;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let manifest = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| "Cargo.toml".into());
    let index = sekaio_discovery::discover(&manifest)?;
    serde_json::to_writer_pretty(std::io::stdout().lock(), &index)?;
    println!();
    if !index.diagnostics.is_empty() {
        return Err("incomplete source index; see diagnostics".into());
    }
    Ok(())
}
