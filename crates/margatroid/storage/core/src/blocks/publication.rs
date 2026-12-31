//! Publish complete, closed rollback-journal databases. A durable intent owns
//! the staging path; unregistered destinations are never truncated or removed.
use super::*;
use rusqlite::OpenFlags;
use std::fs::{self, File, OpenOptions};

pub(super) fn root_dir(root: &Path, create: bool) -> Result<(), StorageError> {
    match fs::symlink_metadata(root) {
        Ok(m) if m.is_dir() => Ok(()),
        Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(root).map_err(write_err)?;
            #[cfg(not(windows))]
            sync_directory(parent(root))?;
            Ok(())
        }
        _ => Err(schema_err("missing or unsafe snapshots directory")),
    }
}

pub(super) fn exists(path: &Path) -> Result<bool, StorageError> {
    root_dir(parent(path), false)?;
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => {
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::nlink(&m) != 1 {
                return Err(schema_err("hard-linked snapshot file"));
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err(schema_err("unsafe snapshot file")),
    }
}

pub(crate) fn sidecars(path: &Path, allow_journal: bool) -> Result<(), StorageError> {
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        if exists(Path::new(&file))? && !(allow_journal && suffix == "-journal") {
            return Err(schema_err("unexpected pointer database sidecar"));
        }
    }
    Ok(())
}

pub(super) fn vacant(path: &Path) -> Result<(), StorageError> {
    if exists(path)? {
        return Err(write_err("snapshot destination already exists"));
    }
    sidecars(path, false)
}

pub(super) fn connection(path: &Path, writable: bool) -> Result<Connection, StorageError> {
    if !exists(path)? {
        return Err(schema_err("missing pointer database"));
    }
    sidecars(path, writable)?;
    let access = if writable {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(path, access | OpenFlags::SQLITE_OPEN_NOFOLLOW)
        .map_err(schema_err)?;
    let mode: String = db
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .map_err(schema_err)?;
    if mode != "delete" {
        return Err(schema_err("pointer database must use DELETE journaling"));
    }
    let check: String = db
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(schema_err)?;
    if check != "ok" {
        return Err(schema_err(check));
    }
    Ok(db)
}

/// Never consult or create sidecars, even for a foreign SQLite file. The
/// package is a closed, standalone database, not a live SQLite connection.
pub(crate) fn immutable(path: &Path) -> Result<Connection, StorageError> {
    use std::fmt::Write;
    use std::io::Read;

    if !exists(path)? {
        return Err(schema_err("missing package database"));
    }
    let mut file = File::open(path).map_err(read_err)?;
    let mut header = [0; 20];
    file.read_exact(&mut header).map_err(schema_err)?;
    // immutable=1 bypasses SQLite journal discovery, so check the on-disk
    // read/write versions explicitly (rollback journal, not WAL).
    if &header[..16] != b"SQLite format 3\0" || header[18..] != [1, 1] {
        return Err(schema_err("invalid package database header"));
    }
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'/' | b':' => uri.push(byte as char),
            _ => write!(uri, "%{byte:02X}").unwrap(),
        }
    }
    uri.push_str("?immutable=1");
    let db = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(schema_err)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")
        .map_err(schema_err)?;
    Ok(db)
}

pub(crate) fn package_connection(path: &Path, version: i64) -> Result<Connection, StorageError> {
    let db = immutable(path)?;
    let found = schema_version(&db)?;
    if found != version && !(version == SCHEMA_VERSION && version::can_upgrade(found)) {
        return Err(schema_err(format!(
            "expected package database version {version}"
        )));
    }

    let size: u64 = db
        .query_row(
            "SELECT page_size * page_count FROM pragma_page_size, pragma_page_count",
            [],
            |r| r.get(0),
        )
        .map_err(schema_err)?;
    if fs::metadata(path).map_err(read_err)?.len() != size {
        return Err(schema_err("invalid package database length"));
    }
    let check: String = db
        .query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))
        .map_err(schema_err)?;
    if check != "ok" {
        return Err(schema_err(check));
    }
    if db
        .prepare("PRAGMA foreign_key_check")
        .map_err(schema_err)?
        .exists([])
        .map_err(schema_err)?
    {
        return Err(schema_err("invalid package foreign key"));
    }
    Ok(db)
}

pub(super) fn validate(pool: &Connection, path: &Path) -> Result<(), StorageError> {
    let index = connection(path, false)?;
    PageStore::validate_index(pool, &index)?;
    index.close().map_err(|(_, e)| err(K::CloseFailed, e))
}

#[cfg(not(windows))]
fn sync_directory(path: &Path) -> Result<(), StorageError> {
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(|e| err(K::CommitUnknown, e))
}

fn sync_published(dest: &Path) -> Result<(), StorageError> {
    #[cfg(windows)]
    {
        OpenOptions::new()
            .write(true)
            .open(dest)
            .and_then(|f| f.sync_all())
            .map_err(|e| err(K::CommitUnknown, e))
    }
    #[cfg(not(windows))]
    sync_directory(parent(dest))
}

pub(super) fn rename(source: &Path, dest: &Path) -> Result<(), StorageError> {
    vacant(dest)?;
    fs::rename(source, dest).map_err(write_err)?;
    sync_published(dest)
}

pub(super) fn staging(pool: &Connection, root: &Path) -> Result<PathBuf, StorageError> {
    // The bootstrap intent is created before we can inspect the directory.
    // A fixed scratch name could accidentally claim another store's file.
    let identity: String = pool
        .query_row(
            "SELECT hex(identity) FROM page_pool WHERE id=1",
            [],
            |row| row.get(0),
        )
        .map_err(schema_err)?;
    Ok(root.join(format!(".{identity}.pending")))
}

pub(super) fn publish(
    pool: &Connection,
    source: Option<&Path>,
    dest: &Path,
) -> Result<(), StorageError> {
    let temp = staging(pool, parent(dest))?;
    // Only a committed intent can reach this point. If the final rename
    // succeeded before the crash, verify it rather than publishing twice.
    if exists(dest)? {
        vacant(&temp)?;
        validate(pool, dest)?;
        if let Some(source) = source {
            if !same_contents(source, dest)? {
                return Err(schema_err("unexpected snapshot destination"));
            }
        }
        return sync_published(dest);
    }
    vacant(dest)?;
    sidecars(&temp, source.is_none())?;
    if source.is_none() {
        let journal = temp.with_extension("pending-journal");
        if exists(&journal)? {
            fs::remove_file(journal).map_err(write_err)?;
        }
    }
    if exists(&temp)? {
        fs::remove_file(&temp).map_err(write_err)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(write_err)?;
    if let Some(source) = source {
        std::io::copy(&mut File::open(source).map_err(read_err)?, &mut file).map_err(write_err)?;
    } else {
        let index = connection(&temp, true)?;
        PageStore::init_index(pool, &index)?;
        index.close().map_err(|(_, e)| err(K::CloseFailed, e))?;
    }
    file.sync_all().map_err(write_err)?;
    drop(file);
    validate(pool, &temp)?;
    rename(&temp, dest)
}

fn same_contents(a: &Path, b: &Path) -> Result<bool, StorageError> {
    use std::io::Read;
    let mut a = File::open(a).map_err(read_err)?;
    let mut b = File::open(b).map_err(read_err)?;
    if a.metadata().map_err(read_err)?.len() != b.metadata().map_err(read_err)?.len() {
        return Ok(false);
    }
    let (mut x, mut y) = ([0; 16384], [0; 16384]);
    loop {
        let n = a.read(&mut x).map_err(read_err)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..n]).map_err(read_err)?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}
