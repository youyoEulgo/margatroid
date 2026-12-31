//! Copy one normal Assistant, upgrade only the copy, then round-trip the MGA.
//! Invoked by scripts/export-assistant.sh. No Driver or startup tool is executed.
#[path = "../src/package.rs"]
mod package;

use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use std::{
    env,
    error::Error,
    fs,
    path::{Component, Path},
    time::Duration,
};
use tempfile::{NamedTempFile, tempdir_in};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const DRIVER: &str = "driver:margatroid/assistant:dev";

fn segment(name: &str) -> Result<()> {
    if !matches!(
        Path::new(name).components().collect::<Vec<_>>().as_slice(),
        [Component::Normal(_)]
    ) || name.contains(['/', '\\'])
    {
        return Err("expected a single workspace or node name".into());
    }
    Ok(())
}

// Pin a read snapshot. Rollback journal mode lets the shared lock also prevent
// commits to the catalog while copying the separately stored timeline files.
fn reader(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_secs(2))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; BEGIN DEFERRED;")?;
    let mode: String = db.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    if mode != "delete" {
        return Err("expected rollback-journal SQLite storage".into());
    }
    db.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
    Ok(db)
}

fn copy_db(source: &Connection, path: &Path) -> Result<()> {
    let mut out = Connection::open(path)?;
    if !matches!(Backup::new(source, &mut out)?.step(-1)?, StepResult::Done) {
        return Err("database busy; retry while the Agent is idle".into());
    }
    Ok(())
}

fn counts(db: &Connection) -> Result<(i64, i64)> {
    Ok(db.query_row(
        "SELECT (SELECT count(*) FROM pages),
                (SELECT count(*) FROM block_snapshots WHERE snapshot_id > 0)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

fn capture(workspace: &Path, node: &str, driver: &Path, dst: &Path) -> Result<(i64, i64)> {
    let registry = reader(&workspace.join("workspace.sqlite"))?;
    let registered: String = registry.query_row(
        "SELECT tool_path FROM agents
         WHERE category='Normal' AND node_name=?1 AND directory_name=?1",
        [node],
        |r| r.get(0),
    )?;
    if fs::canonicalize(registered)? != driver {
        return Err("node does not use the bundled Assistant Driver".into());
    }
    let src = workspace.join("agents/normal").join(node);
    let snapshots = src.join("snapshots");
    if snapshots.canonicalize()? != snapshots {
        return Err("refusing a linked Agent directory".into());
    }
    let state = reader(&src.join("state.sqlite"))?;
    let version: i64 = state.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !matches!(version, 11 | 12) {
        return Err("expected a v11 or v12 database".into());
    }
    let pending: bool =
        state.query_row("SELECT EXISTS(SELECT 1 FROM snapshot_intent)", [], |r| {
            r.get(0)
        })?;
    if pending {
        return Err("snapshot operation in progress; retry later".into());
    }
    let current = reader(&snapshots.join("@.sqlite"))?;
    let dest = dst.join("snapshots");
    fs::create_dir(&dest)?;
    let settings = src.join("setting.toml");
    if version == 11 && settings.try_exists()? {
        if !settings.symlink_metadata()?.is_file() {
            return Err("expected regular legacy settings".into());
        }
        fs::copy(settings, dst.join("setting.toml"))?;
    }
    copy_db(&state, &dst.join("state.sqlite"))?;
    copy_db(&current, &dest.join("@.sqlite"))?;
    for item in fs::read_dir(&snapshots)? {
        let item = item?;
        if item.file_name() == "@.sqlite" {
            continue;
        }
        if !item.file_type()?.is_file() || item.path().extension().is_none_or(|ext| ext != "sqlite")
        {
            return Err("unexpected snapshot entry; retry after writes finish".into());
        }
        // Published historical indexes are immutable.
        fs::copy(item.path(), dest.join(item.file_name()))?;
    }
    let n = counts(&state)?;
    println!(
        "Captured v{version}: {} pages, {} snapshots plus the current timeline",
        n.0, n.1
    );
    Ok(n)
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [home, workspace, node, output] = args.as_slice() else {
        return Err("use scripts/export-assistant.sh WORKSPACE NODE [NEW_FILE.mga]".into());
    };
    let home = fs::canonicalize(home)?;
    let workspace = workspace.to_str().ok_or("invalid workspace")?;
    let node = node.to_str().ok_or("invalid node")?;
    segment(workspace)?;
    segment(node)?;
    let source = home.join("workspaces").join(workspace);
    if source.canonicalize()? != source {
        return Err("refusing a linked workspace".into());
    }
    let driver = address::resolve_file(&home.join("agent-drivers"), DRIVER)?;
    let output = Path::new(output);
    let parent = output
        .parent()
        .ok_or("missing output directory")?
        .canonicalize()?;
    if parent.starts_with(&home)
        || output.extension().is_none_or(|s| s != "mga")
        || output.try_exists()?
    {
        return Err("choose a NEW .mga path outside MARGATROID_HOME".into());
    }
    let stage = tempdir_in(&parent)?;
    let original = capture(&source, node, &driver, stage.path())?;
    storage_core::validate_package_storage(stage.path())?;
    let defaults = fs::read_to_string(driver.with_file_name("setting.toml"))?;
    let state = stage.path().join("state.sqlite");
    let settings = stage.path().join("setting.toml");
    if storage_core::inspect_storage(&state)?.can_upgrade {
        // Keep the temporary backup outside the tree encoded into the MGA.
        let backup = tempdir_in(&parent)?;
        storage_core::upgrade_storage(
            &state,
            &settings,
            &defaults,
            &backup.path().join("state.sqlite"),
        )?;
    }
    let storage = storage_core::open_storage(&state, &settings, &defaults)?;
    storage_core::close_storage(&storage)?;
    storage_core::validate_package_storage(stage.path())?;
    let mut file = NamedTempFile::new_in(&parent)?;
    package::encode(stage.path(), DRIVER, file.as_file_mut())?;
    file.as_file().sync_all()?;
    let check = tempdir_in(parent)?;
    if package::decode(file.as_file_mut(), check.path())? != DRIVER {
        return Err("Driver mismatch".into());
    }
    storage_core::validate_package_storage(check.path())?;
    let verified = reader(&check.path().join("state.sqlite"))?;
    let version: i64 = verified.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != 12 || counts(&verified)? != original {
        return Err("archive verification failed".into());
    }
    file.persist_noclobber(output)?;
    println!(
        "Verified v{version}: {}\nPrivate, unencrypted archive. Keep a copy outside target/ before cargo clean.",
        output.display()
    );
    Ok(())
}
