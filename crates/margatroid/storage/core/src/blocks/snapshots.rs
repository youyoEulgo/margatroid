use super::*;
use publication as files;
use rusqlite::{OpenFlags, OptionalExtension};
use serde_json::json;

// The bootstrap intent is committed with the pool itself. An existing store
// without either a timeline or this intent must never be silently recreated.
pub(crate) const SCHEMA: &str = "
CREATE TABLE block_snapshots(snapshot_id INTEGER PRIMARY KEY CHECK(snapshot_id>=0),name TEXT NOT NULL UNIQUE,upstream_id INTEGER REFERENCES block_snapshots(snapshot_id) CHECK(upstream_id>0 AND (snapshot_id=0 OR upstream_id<snapshot_id)),CHECK((snapshot_id=0)=(name='@')));
CREATE TABLE snapshot_intent(singleton INTEGER PRIMARY KEY CHECK(singleton=1),snapshot_id INTEGER NOT NULL CHECK(snapshot_id>=0),name TEXT NOT NULL,target_id INTEGER REFERENCES block_snapshots(snapshot_id) CHECK(target_id>0 AND target_id<snapshot_id),CHECK((snapshot_id=0)=(name='@')));
INSERT INTO snapshot_intent VALUES(1,0,'@',NULL);";

struct Mapping {
    id: i64,
    name: String,
    upstream: Option<i64>,
}

impl Mapping {
    fn path(&self, root: &Path) -> PathBuf {
        root.join(format!("{}.sqlite", self.name))
    }
    fn value(&self) -> Value {
        json!({"snapshot_id":self.id,"name":self.name,"file_name":format!("{}.sqlite",self.name),"upstream_id":self.upstream})
    }
}

fn check_name(name: &str) -> Result<(), StorageError> {
    if name.is_empty()
        || name.len() > 200
        || name.starts_with('.')
        || name.ends_with('.')
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(err(K::InvalidRequest, "invalid snapshot name"));
    }
    Ok(())
}

fn catalog(db: &Connection) -> Result<Vec<Mapping>, StorageError> {
    let mut stmt = db
        .prepare("SELECT snapshot_id,name,upstream_id FROM block_snapshots ORDER BY snapshot_id")
        .map_err(schema_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Mapping {
                id: r.get(0)?,
                name: r.get(1)?,
                upstream: r.get(2)?,
            })
        })
        .map_err(schema_err)?;
    let all = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(schema_err)?;
    for (i, m) in all.iter().enumerate() {
        if m.id != i as i64
            || (i == 0) != (m.name == "@")
            || m.upstream
                .is_some_and(|p| p <= 0 || p >= all.len() as i64 || (i > 0 && p >= m.id))
        {
            return Err(schema_err("invalid snapshot ancestry"));
        }
        if i > 0 {
            check_name(&m.name).map_err(schema_err)?;
        }
    }
    Ok(all)
}

fn intent(db: &Connection) -> Result<Option<(i64, String, Option<i64>)>, StorageError> {
    db.query_row(
        "SELECT snapshot_id,name,target_id FROM snapshot_intent WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(schema_err)
}

fn transaction(
    db: &Connection,
    retired: &AtomicBool,
    op: impl FnOnce() -> Result<(), StorageError>,
) -> Result<(), StorageError> {
    db.execute_batch("BEGIN IMMEDIATE").map_err(write_err)?;
    let result = finish_transaction(db, retired, op());
    if result.as_ref().is_err_and(|e| e.kind == K::CommitUnknown) {
        retired.store(true, Ordering::Release);
    }
    result
}

// The intent stays committed until both the rename and the copy are durable.
// No page/index handle is live here. Re-entry resumes the same ID and name.
fn finish(
    db: &Connection,
    root: &Path,
    all: &[Mapping],
    retired: &AtomicBool,
) -> Result<(), StorageError> {
    let (id, name, target) = intent(db)?.ok_or_else(|| schema_err("missing snapshot intent"))?;
    if id != all.len() as i64
        || (id == 0) != (name == "@")
        || all.iter().any(|m| m.name == name)
        || target.is_some_and(|t| t <= 0 || t >= id)
    {
        return Err(schema_err("invalid snapshot intent"));
    }
    if id > 0 {
        check_name(&name).map_err(schema_err)?;
    }
    let archive = Mapping {
        id,
        name,
        upstream: all.first().and_then(|m| m.upstream),
    };
    let path = archive.path(root);
    if let Some(t) = target {
        let source = all[t as usize].path(root);
        let work = all[0].path(root);
        files::validate(db, &source)?;
        if !files::exists(&path)? {
            files::validate(db, &work)?;
            files::rename(&work, &path)?;
        }
        files::validate(db, &path)?;
        files::publish(db, Some(&source), &work)?;
    } else if id > 0 {
        let work = all[0].path(root);
        files::validate(db, &work)?;
        files::publish(db, Some(&work), &path)?;
    } else {
        files::publish(db, None, &path)?;
    }
    transaction(db, retired, || {
        db.execute(
            "INSERT INTO block_snapshots VALUES(?1,?2,?3)",
            params![id, archive.name, archive.upstream],
        )
        .map_err(write_err)?;
        if id > 0
            && db
                .execute(
                    "UPDATE block_snapshots SET upstream_id=?1 WHERE snapshot_id=0",
                    [target.unwrap_or(id)],
                )
                .map_err(write_err)?
                != 1
        {
            return Err(write_err("timeline mapping missing"));
        }
        if db
            .execute(
                "DELETE FROM snapshot_intent WHERE singleton=1 AND snapshot_id=?1",
                [id],
            )
            .map_err(write_err)?
            != 1
        {
            return Err(write_err("snapshot intent changed"));
        }
        Ok(())
    })
}

pub(crate) fn validate_package_snapshots(db: &Connection, root: &Path) -> Result<(), StorageError> {
    files::root_dir(root, false)?;
    let all = catalog(db)?;
    if all.is_empty() || intent(db)?.is_some() {
        return Err(schema_err("incomplete package timeline"));
    }
    // The first snapshot starts the chain. Every subsequent publication
    // archives a timeline that already has an upstream, including restores.
    if all[0].upstream.is_some() != (all.len() > 1)
        || all.iter().skip(2).any(|m| m.upstream.is_none())
    {
        return Err(schema_err("missing snapshot ancestry"));
    }
    let mut expected: HashSet<_> = all.iter().map(|m| m.path(root)).collect();
    for entry in fs::read_dir(root).map_err(read_err)? {
        let path = entry.map_err(read_err)?.path();
        if !expected.remove(&path) {
            return Err(schema_err("unexpected snapshot entry"));
        }
        let index = files::package_connection(&path, 0)?;
        PageStore::validate_index(db, &index)?;
    }
    if !expected.is_empty() {
        return Err(schema_err("missing snapshot file"));
    }
    Ok(())
}

fn open_pages(root: &Path, db_path: &Path) -> Result<PageStore, StorageError> {
    let pool = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(read_err)?;
    let index = files::connection(&root.join("@.sqlite"), true)?;
    PageStore::open(pool, index)
}

pub(crate) fn initialize(
    db: &Connection,
    root: &Path,
    db_path: &Path,
    new_db: bool,
) -> Result<PageStore, StorageError> {
    let all = catalog(db)?;
    let pending = intent(db)?;
    let bootstrap = all.is_empty() && pending.as_ref().is_some_and(|i| i.0 == 0);
    if (new_db || all.is_empty()) && !bootstrap {
        return Err(schema_err("missing timeline mapping"));
    }
    files::root_dir(root, bootstrap)?;
    if new_db {
        files::vacant(&root.join("@.sqlite"))?;
        files::vacant(&files::staging(db, root)?)?;
    }
    for m in all.iter().skip(1) {
        files::validate(db, &m.path(root))?;
    }
    if pending.is_some() {
        finish(db, root, &all, &AtomicBool::new(false))?;
    }
    open_pages(root, db_path)
}

fn publish(
    storage: &AgentStorage,
    requested: Option<&str>,
    target: Option<i64>,
) -> Result<(), StorageError> {
    locked(storage, |db, root, slot, retired| {
        let all = catalog(db)?;
        if all.is_empty() || intent(db)?.is_some() {
            return Err(schema_err("timeline unavailable"));
        }
        let id = i64::try_from(all.len()).map_err(write_err)?;
        let db_path = Path::new(
            db.path()
                .ok_or_else(|| schema_err("missing management database path"))?,
        );
        if let Some(t) = target {
            if t <= 0 || t >= id {
                return Err(err(K::InvalidRequest, "unknown snapshot"));
            }
            files::validate(db, &all[t as usize].path(root))?;
        }
        let taken = |name: &str| all.iter().any(|m| m.name == name);
        let name = if let Some(name) = requested {
            check_name(name)?;
            if taken(name) {
                return Err(err(K::InvalidRequest, "duplicate snapshot name"));
            }
            name.to_owned()
        } else {
            let mut name = format!("snapshot_{id}");
            let mut suffix = 0u64;
            while taken(&name) {
                suffix += 1;
                name = format!("snapshot_{id}_{suffix}");
            }
            name
        };
        files::vacant(&root.join(format!("{name}.sqlite")))?;
        files::vacant(&files::staging(db, root)?)?;
        files::validate(db, &all[0].path(root))?;
        transaction(db, retired, || {
            db.execute(
                "INSERT INTO snapshot_intent VALUES(1,?1,?2,?3)",
                params![id, name, target],
            )
            .map_err(write_err)?;
            Ok(())
        })?;
        // From here on any failure leaves the slot empty and retires admission.
        slot.take().expect("open under admission lock").close()?;
        finish(db, root, &all, retired)?;
        *slot = Some(open_pages(root, db_path)?);
        Ok(())
    })
}

pub fn snapshot_block(storage: &AgentStorage, name: Option<&str>) -> Result<(), StorageError> {
    publish(storage, name, None)
}

pub fn restore_block(storage: &AgentStorage, id: u64) -> Result<(), StorageError> {
    publish(
        storage,
        None,
        Some(i64::try_from(id).map_err(|e| err(K::InvalidRequest, e))?),
    )
}

pub fn read_block_snapshots(storage: &AgentStorage) -> Result<Value, StorageError> {
    locked(storage, |db, root, _, _| {
        let all = catalog(db)?;
        let (timeline, snapshots) = all
            .split_first()
            .ok_or_else(|| schema_err("missing timeline"))?;
        for m in &all {
            if !files::exists(&m.path(root))? {
                return Err(schema_err("missing snapshot file"));
            }
        }
        Ok(
            json!({"timeline":timeline.value(),"snapshots":snapshots.iter().map(Mapping::value).collect::<Vec<_>>()}),
        )
    })
}
