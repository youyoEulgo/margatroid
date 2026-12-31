//! Offline management database upgrades. Never open a PageStore here: even
//! snapshot recovery would mutate files outside the publication boundary.
use super::*;
use rusqlite::OpenFlags;
use tempfile::NamedTempFile;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageVersion {
    pub version: i64,
    pub current: i64,
    pub can_upgrade: bool,
}

// One strictly increasing successor per source. Registry order is immaterial.
#[derive(Clone, Copy)]
struct Migration {
    from: i64,
    to: i64,
    source_ddl: fn() -> String,
    apply: fn(&Connection, &Path, &serde_json::Value) -> Result<(), StorageError>,
}
const MIGRATIONS: &[Migration] = &[Migration {
    from: 11,
    to: 12,
    source_ddl: || management_ddl(AGENT_DATA),
    apply: config::migrate,
}];

fn plan(registry: &[Migration], mut version: i64) -> Option<Vec<&Migration>> {
    let mut steps = Vec::new();
    while version < SCHEMA_VERSION {
        let mut candidates = registry.iter().filter(|step| step.from == version);
        let step = candidates.next()?;
        if candidates.next().is_some() || step.to <= version || step.to > SCHEMA_VERSION {
            return None;
        }
        steps.push(step);
        version = step.to;
    }
    (!steps.is_empty()).then_some(steps)
}

pub(super) fn can_upgrade(version: i64) -> bool {
    plan(MIGRATIONS, version).is_some()
}

fn check_schema(db: &Connection, version: i64, ddl: &str) -> Result<(), StorageError> {
    if schema_version(db)? != version || schema(db)? != expected(ddl)? {
        return Err(schema_err(format!(
            "database does not match AgentStorage schema version {version}"
        )));
    }
    Ok(())
}

pub(super) fn check_current(db: &Connection) -> Result<(), StorageError> {
    check_schema(db, SCHEMA_VERSION, &management_ddl(AGENT_CONFIG))
}

pub(super) fn describe(db: &Connection) -> Result<StorageVersion, StorageError> {
    let version = schema_version(db)?;
    let steps = plan(MIGRATIONS, version);
    if version == SCHEMA_VERSION {
        check_current(db)?;
    } else if let Some(first) = steps.as_ref().and_then(|steps| steps.first()) {
        check_schema(db, version, &(first.source_ddl)())?;
    }
    Ok(StorageVersion {
        version,
        current: SCHEMA_VERSION,
        can_upgrade: steps.is_some(),
    })
}

fn state_path(path: &Path) -> Result<PathBuf, StorageError> {
    if !path.symlink_metadata().map_err(read_err)?.is_file() {
        return Err(schema_err("expected regular management database"));
    }
    path.canonicalize().map_err(read_err)
}

/// Read only the version and known DDL. No recovery, page scan or snapshot I/O.
/// External writers must be stopped. Unknown versions are not upgradeable.
pub fn inspect_storage(database_path: &Path) -> Result<StorageVersion, StorageError> {
    let path = state_path(database_path)?;
    let slot = path_slot(&DATABASES, &path)?;
    let current = slot
        .lock()
        .map_err(|_| err(K::Closed, "database open lock poisoned"))?;
    if let Some(shared) = current.upgrade() {
        let guard = shared
            .connection
            .lock()
            .map_err(|_| err(K::Closed, "database lock poisoned"))?;
        if guard.is_some() {
            return describe(open_connection(&shared, &guard)?);
        }
    }
    blocks::sidecars(&path, false)?;
    describe(&blocks::immutable(&path)?)
}

fn copy(source: &Path, dir: &Path) -> Result<NamedTempFile, StorageError> {
    let mut out = NamedTempFile::new_in(dir).map_err(write_err)?;
    let mut input = fs::File::open(source).map_err(read_err)?;
    std::io::copy(&mut input, &mut out).map_err(write_err)?;
    Ok(out)
}

fn sync_dir(dir: &Path) -> Result<(), StorageError> {
    #[cfg(not(windows))]
    fs::File::open(dir)
        .and_then(|f| f.sync_all())
        .map_err(|e| err(K::CommitUnknown, e))?;
    #[cfg(windows)]
    let _ = dir;
    Ok(())
}

fn destination(path: &Path) -> Result<PathBuf, StorageError> {
    let name = path
        .file_name()
        .ok_or_else(|| err(K::InvalidRequest, "missing filename"))?;
    Ok(parent(path).canonicalize().map_err(read_err)?.join(name))
}

fn save_backup(
    path: &Path,
    snapshots: &Path,
    version: i64,
    backup: &Path,
) -> Result<(), StorageError> {
    let backup_dir = parent(backup);
    blocks::sidecars(backup, false)?;
    let saved = copy(path, backup_dir)?;
    saved.as_file().sync_all().map_err(write_err)?;
    check_contents(
        &blocks::package_connection(saved.path(), version)?,
        snapshots,
    )?;
    saved.persist_noclobber(backup).map_err(write_err)?;
    sync_dir(backup_dir)
}

fn migrate_copy(
    staged: &Path,
    steps: &[&Migration],
    settings: &Path,
    defaults: &serde_json::Value,
) -> Result<(), StorageError> {
    let db = Connection::open_with_flags(
        staged,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(write_err)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; BEGIN EXCLUSIVE")
        .map_err(write_err)?;
    let result = (|| {
        for step in steps {
            check_schema(&db, step.from, &(step.source_ddl)())?;
            (step.apply)(&db, settings, defaults)?;
            db.pragma_update(None, "user_version", step.to)
                .map_err(write_err)?;
        }
        check_current(&db)
    })();
    finish_transaction(&db, &AtomicBool::new(false), result)?;
    db.close().map_err(|(_, e)| err(K::CloseFailed, e))
}

/// Upgrade a stopped Agent. Caller must keep the directory and settings stable.
/// `backup_path` must be a new file outside snapshots, in an existing directory.
/// Only state.sqlite is replaced; the validated original is retained on failure.
pub fn upgrade_storage(
    database_path: &Path,
    settings_path: &Path,
    default_settings: &str,
    backup_path: &Path,
) -> Result<(), StorageError> {
    let path = state_path(database_path)?;
    let slot = path_slot(&DATABASES, &path)?;
    let current = slot
        .lock()
        .map_err(|_| err(K::Closed, "database open lock poisoned"))?;
    if let Some(shared) = current.upgrade() {
        if shared
            .connection
            .lock()
            .map_err(|_| err(K::Closed, "database lock poisoned"))?
            .is_some()
        {
            return Err(err(K::InvalidRequest, "close storage before upgrading"));
        }
    }
    blocks::sidecars(&path, false)?;
    let info = describe(&blocks::immutable(&path)?)?;
    let steps = plan(MIGRATIONS, info.version)
        .ok_or_else(|| schema_err(format!("no upgrade from v{}", info.version)))?;
    let defaults = config::parse(default_settings)?;
    let root = parent(&path);
    let snapshots = root.join("snapshots");
    let backup = destination(backup_path)?;
    let settings = destination(settings_path)?;
    if backup.starts_with(&snapshots)
        || backup.as_os_str().eq_ignore_ascii_case(&settings)
        || path == settings
        || ["-journal", "-wal", "-shm"].iter().any(|suffix| {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            backup.as_os_str().eq_ignore_ascii_case(&name)
        })
    {
        return Err(err(K::InvalidRequest, "unsafe backup or settings path"));
    }
    match settings.symlink_metadata() {
        Ok(m) if m.is_file() => (),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        _ => return Err(err(K::InvalidRequest, "unsafe legacy settings")),
    }
    save_backup(&path, &snapshots, info.version, &backup)?;

    // A failed transaction (including uncertain commit) or a process crash
    // before the final rename affects only an unreferenced private copy.
    let staged = copy(&path, root)?;
    migrate_copy(staged.path(), &steps, &settings, &defaults)?;
    staged.as_file().sync_all().map_err(write_err)?;
    blocks::sidecars(staged.path(), false)?;
    {
        let verified = blocks::package_connection(staged.path(), SCHEMA_VERSION)?;
        if schema_version(&verified)? != SCHEMA_VERSION {
            return Err(schema_err("upgrade did not reach current schema"));
        }
        check_contents(&verified, &snapshots)?;
        config::execute(&verified, &defaults, StorageOperation::ReadConfig)?;
    }
    staged.persist(&path).map_err(write_err)?;
    sync_dir(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Test-only predecessor: production must continue rejecting v10.
    const PREVIOUS: Migration = Migration {
        from: 10,
        to: 11,
        source_ddl: || management_ddl("CREATE TABLE old_data(value TEXT);"),
        apply: |db, _, _| {
            db.execute_batch(&format!(
                "{AGENT_DATA}
                INSERT INTO agent_data SELECT 'test',value,'private' FROM old_data;
                DROP TABLE old_data;"
            ))
            .map_err(write_err)
        },
    };

    #[test]
    fn chain_requires_a_unique_complete_forward_path() {
        assert!(!can_upgrade(10));
        assert!(can_upgrade(11));
        assert!(!can_upgrade(12));
        assert!(!can_upgrade(13));
        assert!(plan(&[PREVIOUS], 10).is_none());
        let last = MIGRATIONS[0];
        for to in [9, 10, 13] {
            assert!(plan(&[PREVIOUS, Migration { to, ..last }], 10).is_none());
        }
        assert!(plan(&[PREVIOUS, last, last], 10).is_none());
    }

    #[test]
    fn chain_checks_intermediate_schema_and_rolls_back_all_steps() {
        let dir = tempfile::tempdir().unwrap();
        let staged = dir.path().join("staged.sqlite");
        let settings = dir.path().join("setting.toml");
        let defaults = config::parse("").unwrap();
        let db = Connection::open(&staged).unwrap();
        db.execute_batch(&(PREVIOUS.source_ddl)()).unwrap();
        db.execute_batch("INSERT INTO old_data VALUES('42'); PRAGMA user_version=10;")
            .unwrap();
        drop(db);
        let registry = [MIGRATIONS[0], PREVIOUS];
        let steps = plan(&registry, 10).unwrap();
        assert_eq!(
            steps.iter().map(|m| (m.from, m.to)).collect::<Vec<_>>(),
            [(10, 11), (11, 12)]
        );
        let bad_first = Migration {
            apply: |_, _, _| Ok(()),
            ..PREVIOUS
        };
        let invalid = [bad_first, MIGRATIONS[0]];
        let bad_steps = plan(&invalid, 10).unwrap();
        assert_eq!(
            migrate_copy(&staged, &bad_steps, &settings, &defaults)
                .unwrap_err()
                .kind,
            K::SchemaMismatch
        );
        fs::write(&settings, "[").unwrap();
        assert_eq!(
            migrate_copy(&staged, &steps, &settings, &defaults)
                .unwrap_err()
                .kind,
            K::ConfigInvalid
        );
        let db = blocks::immutable(&staged).unwrap();
        check_schema(&db, 10, &(PREVIOUS.source_ddl)()).unwrap();
        drop(db);
        fs::remove_file(&settings).unwrap();
        migrate_copy(&staged, &steps, &settings, &defaults).unwrap();
        let db = blocks::immutable(&staged).unwrap();
        check_current(&db).unwrap();
        assert_eq!(
            config::read_patch(&db).unwrap()["legacy_agent_data"]["test"],
            "42"
        );
    }

    #[test]
    fn inspect_never_creates_or_recovers_and_checks_known_ddl() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.sqlite");
        let settings = dir.path().join("setting.toml");
        let backup = dir.path().join("original");
        assert_eq!(inspect_storage(&path).unwrap_err().kind, K::ReadFailed);
        assert!(!path.exists());
        for version in [10, 11, 12, 13] {
            Connection::open(&path)
                .unwrap()
                .pragma_update(None, "user_version", version)
                .unwrap();
            let before = fs::read(&path).unwrap();
            let result = inspect_storage(&path);
            if matches!(version, 11 | 12) {
                assert_eq!(result.unwrap_err().kind, K::SchemaMismatch);
            } else {
                let info = result.unwrap();
                assert_eq!(info.version, version);
                assert!(!info.can_upgrade);
            }
            assert_eq!(
                upgrade_storage(&path, &settings, "", &backup)
                    .unwrap_err()
                    .kind,
                K::SchemaMismatch
            );
            assert_eq!(fs::read(&path).unwrap(), before);
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn interrupted_after_private_commit_leaves_v11_live_and_retryable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("state.sqlite");
        let settings = root.join("setting.toml");
        drop(open_storage(&path, &settings, "").unwrap());
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "DROP TABLE agent_config;{AGENT_DATA}PRAGMA user_version=11;"
            ))
            .unwrap();
        let before = fs::read(&path).unwrap();
        let staged = copy(&path, root).unwrap().into_temp_path().keep().unwrap();
        migrate_copy(
            &staged,
            &plan(MIGRATIONS, 11).unwrap(),
            &settings,
            &config::parse("").unwrap(),
        )
        .unwrap();
        // Simulate process loss: committed staging file left behind, no rename.
        assert_eq!(inspect_storage(&staged).unwrap().version, 12);
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(inspect_storage(&path).unwrap().can_upgrade);
        let backup = root.join("retry.bak");
        upgrade_storage(&path, &settings, "", &backup).unwrap();
        assert_eq!(fs::read(backup).unwrap(), before);
        assert_eq!(inspect_storage(&path).unwrap().version, 12);
        assert!(!settings.exists());
    }

    #[test]
    fn upgrade_refuses_live_store_unsafe_destinations_and_invalid_timeline() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("state.sqlite");
        let settings = root.join("setting.toml");
        let backup = root.join("original");
        let storage = open_storage(&path, &settings, "").unwrap();
        assert_eq!(inspect_storage(&path).unwrap().version, 12);
        assert_eq!(
            upgrade_storage(&path, &settings, "", &backup)
                .unwrap_err()
                .kind,
            K::InvalidRequest
        );
        close_storage(&storage).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "DROP TABLE agent_config;{AGENT_DATA}PRAGMA user_version=11;"
            ))
            .unwrap();
        let before = fs::read(&path).unwrap();
        let journal = root.join("state.sqlite-journal");
        for dest in [&settings, &journal, &root.join("snapshots/backup")] {
            assert_eq!(
                upgrade_storage(&path, &settings, "", dest)
                    .unwrap_err()
                    .kind,
                K::InvalidRequest
            );
            assert!(!dest.exists());
        }
        fs::write(&journal, b"pending").unwrap();
        assert!(inspect_storage(&path).is_err());
        assert!(upgrade_storage(&path, &settings, "", &backup).is_err());
        assert_eq!(fs::read(&journal).unwrap(), b"pending");
        fs::remove_file(journal).unwrap();
        let work = root.join("snapshots/@.sqlite");
        fs::write(&work, b"invalid").unwrap();
        assert!(inspect_storage(&path).unwrap().can_upgrade);
        assert!(upgrade_storage(&path, &settings, "", &backup).is_err());
        assert_eq!(fs::read(&work).unwrap(), b"invalid");
        assert_eq!(fs::read(path).unwrap(), before);
        assert!(!backup.exists());
    }
}
