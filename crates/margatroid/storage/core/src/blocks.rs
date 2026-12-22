mod publication;

use super::*;
use rusqlite::{backup::Backup, OpenFlags};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(crate) const SCHEMA: &str = "CREATE TABLE block_snapshots(record_id INTEGER PRIMARY KEY,block_name TEXT NOT NULL CHECK(length(block_name)>0),instance TEXT NOT NULL CHECK(instance=''),kind TEXT NOT NULL CHECK(kind IN ('timeline','snapshot')),snapshot_id INTEGER NOT NULL CHECK(snapshot_id>=0),file_name TEXT NOT NULL UNIQUE,upstream_id INTEGER CHECK(upstream_id>0),restore_intent TEXT CHECK(restore_intent IS NULL OR (json_valid(restore_intent) AND json_type(restore_intent)='object')),UNIQUE(block_name,instance,snapshot_id),CHECK((kind='timeline' AND snapshot_id=0) OR (kind='snapshot' AND snapshot_id>0 AND restore_intent IS NULL)),CHECK(upstream_id IS NULL OR upstream_id<>snapshot_id));";
const BLOCK_VERSION: i64 = 3;
const MESSAGES: &str = "CREATE TABLE messages(position INTEGER PRIMARY KEY CHECK(position>=0),sequence INTEGER CHECK(sequence>0),role TEXT NOT NULL,content TEXT NOT NULL,data TEXT,tool_call TEXT,payload TEXT NOT NULL CHECK(json_valid(payload) AND json_type(payload)='object'));";
pub(crate) type MemoryBlocks = BTreeMap<(String, String), MemoryBlock>;
#[derive(Clone)]
struct MemorySnapshot {
    messages: Vec<Value>,
    upstream: Option<u64>,
}
#[derive(Default)]
pub(crate) struct MemoryBlock {
    messages: Vec<Value>,
    upstream: Option<u64>,
    snapshots: BTreeMap<u64, MemorySnapshot>,
}
impl MemoryBlock {
    fn snapshot(&mut self) -> Result<(), StorageError> {
        let id = self
            .snapshots
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .filter(|id| *id <= i64::MAX as u64)
            .ok_or_else(|| err(K::InvalidRequest, "snapshot identifiers exhausted"))?;
        self.snapshots.insert(
            id,
            MemorySnapshot {
                messages: self.messages.clone(),
                upstream: self.upstream,
            },
        );
        self.upstream = Some(id);
        Ok(())
    }
    fn restore(&mut self, id: u64) -> Result<(), StorageError> {
        let target = self
            .snapshots
            .get(&id)
            .cloned()
            .ok_or_else(|| err(K::InvalidRequest, "snapshot does not belong to TEMP Block"))?;
        self.snapshot()?;
        self.messages = target.messages;
        self.upstream = Some(id);
        Ok(())
    }
    fn query(&self) -> Value {
        json!({"timeline":{"file_name":null,"upstream_id":self.upstream},"snapshots":self.snapshots.iter().map(|(id,s)|json!({"snapshot_id":id,"file_name":null,"upstream_id":s.upstream})).collect::<Vec<_>>()})
    }
}
fn memory_block_mut<'a>(
    memory: &'a mut MemoryBlocks,
    name: &str,
    instance: Option<&str>,
) -> Result<Option<&'a mut MemoryBlock>, StorageError> {
    valid_name(name)?;
    namespace(instance)?;
    Ok(instance.and_then(|i| memory.get_mut(&(i.to_owned(), name.to_owned()))))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    name: String,
    instance: String,
    id: i64,
    file: String,
    upstream: Option<i64>,
    intent: Option<Intent>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    archive_id: i64,
    target_id: i64,
}
fn hex(value: &str) -> String {
    value
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn directory(name: &str, _instance: &str) -> String {
    name.to_owned()
}
fn filename(name: &str, instance: &str, id: i64) -> String {
    format!(
        "{}/{}",
        directory(name, instance),
        if id == 0 {
            "timeline.sqlite".to_owned()
        } else {
            format!("snapshot_{id}.sqlite")
        }
    )
}
fn block_path(root: &Path, mapping: &Mapping) -> Result<PathBuf, StorageError> {
    valid_name(&mapping.name).map_err(schema_err)?;
    if !mapping.instance.is_empty()
        || mapping.file != filename(&mapping.name, &mapping.instance, mapping.id)
    {
        return Err(schema_err("invalid Block file mapping"));
    }
    let path = root.join(&mapping.file);
    // Reject filesystem aliases: all managed components must be actual directories/files.
    let mut current = root.to_path_buf();
    for component in Path::new(&mapping.file).components() {
        current.push(component);
        if let Ok(meta) = fs::symlink_metadata(&current) {
            if meta.file_type().is_symlink() {
                return Err(schema_err("symlink in Block path"));
            }
        }
    }
    if fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(schema_err("symlink Block root"));
    }
    Ok(path)
}
fn mappings(db: &Connection) -> Result<Vec<Mapping>, StorageError> {
    let rows = db.prepare("SELECT block_name,instance,snapshot_id,file_name,upstream_id,restore_intent FROM block_snapshots ORDER BY block_name,instance,snapshot_id").map_err(read_err)?
        .query_map([], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?,r.get::<_,Option<i64>>(4)?,r.get::<_,Option<String>>(5)?))).map_err(read_err)?
        .collect::<rusqlite::Result<Vec<_>>>().map_err(read_err)?;
    rows.into_iter()
        .map(|(name, instance, id, file, upstream, intent)| {
            Ok(Mapping {
                name,
                instance,
                id,
                file,
                upstream,
                intent: intent
                    .map(|s| serde_json::from_str(&s))
                    .transpose()
                    .map_err(schema_err)?,
            })
        })
        .collect()
}
fn valid_name(name: &str) -> Result<(), StorageError> {
    let mut bytes = name.bytes();
    if !bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(err(K::InvalidRequest, "invalid Block identifier"));
    }
    Ok(())
}
fn namespace(instance: Option<&str>) -> Result<&str, StorageError> {
    match instance {
        Some("") => Err(err(K::InvalidRequest, "empty TEMP instance")),
        Some(value) => Ok(value),
        None => Ok(""),
    }
}
fn resolve(db: &Connection, name: &str, instance: Option<&str>) -> Result<Mapping, StorageError> {
    valid_name(name)?;
    let ns = namespace(instance)?;
    let all = mappings(db)?;
    let mapping = all
        .iter()
        .find(|m| m.name == name && m.id == 0 && m.instance == ns)
        .or_else(|| {
            all.iter()
                .find(|m| m.name == name && m.id == 0 && m.instance.is_empty())
        })
        .cloned()
        .ok_or_else(|| err(K::BlockMissing, name))?;
    if mapping.intent.is_some() {
        return Err(err(K::CleanupFailed, "Block has unfinished restore"));
    }
    Ok(mapping)
}
fn validate_file(path: &Path) -> Result<(), StorageError> {
    let db =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(schema_err)?;
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(schema_err)?;
    if version != BLOCK_VERSION || schema(&db)? != expected(MESSAGES)? {
        return Err(schema_err("Block database schema mismatch"));
    }
    let check: String = db
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(schema_err)?;
    if check != "ok" {
        return Err(schema_err(check));
    }
    let valid: bool = db
        .query_row(
            "SELECT count(*)=coalesce(max(position)+1,0) AND coalesce(min(position),0)=0 FROM messages",
            [],
            |r| r.get(0),
        )
        .map_err(schema_err)?;
    if !valid {
        return Err(schema_err("noncontiguous Block positions"));
    }
    Ok(())
}
fn sync_file(path: &Path) -> Result<(), StorageError> {
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(write_err)?;
    sync_directory(parent(path))
}
fn sync_directory(path: &Path) -> Result<(), StorageError> {
    File::open(path)
        .and_then(|f| f.sync_all())
        .map_err(|e| err(K::CommitUnknown, e))
}
fn insert(db: &Connection, m: &Mapping) -> Result<(), StorageError> {
    db.execute("INSERT INTO block_snapshots(block_name,instance,kind,snapshot_id,file_name,upstream_id) VALUES(?1,?2,?3,?4,?5,?6)", params![m.name,m.instance,if m.id==0 {"timeline"} else {"snapshot"},m.id,m.file,m.upstream]).map_err(write_err)?;
    Ok(())
}
fn transaction<T>(
    db: &Connection,
    retired: &AtomicBool,
    operation: impl FnOnce() -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    db.execute_batch("BEGIN IMMEDIATE").map_err(write_err)?;
    let result = finish_transaction(db, retired, operation());
    if result.as_ref().is_err_and(|e| e.kind == K::CommitUnknown) {
        retired.store(true, Ordering::Release);
    }
    result
}
fn copy_database(source: &Path, destination: &Path) -> Result<(), StorageError> {
    validate_file(source)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(write_err)?;
    let source =
        Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(read_err)?;
    let mut target = Connection::open(destination).map_err(write_err)?;
    {
        let backup = Backup::new(&source, &mut target).map_err(write_err)?;
        backup
            .run_to_completion(128, Duration::from_millis(1), None)
            .map_err(write_err)?;
    }
    target.close().map_err(|(_, e)| write_err(e))?;
    validate_file(destination)?;
    sync_file(destination)
}
fn next_id(db: &Connection, m: &Mapping) -> Result<i64, StorageError> {
    let max: i64 = db
        .query_row(
            "SELECT max(snapshot_id) FROM block_snapshots WHERE block_name=?1 AND instance=?2",
            params![m.name, m.instance],
            |r| r.get(0),
        )
        .map_err(read_err)?;
    max.checked_add(1)
        .ok_or_else(|| err(K::InvalidRequest, "Block snapshot identifiers exhausted"))
}
fn snapshot_mapping(m: &Mapping, id: i64) -> Mapping {
    Mapping {
        id,
        file: filename(&m.name, &m.instance, id),
        intent: None,
        ..m.clone()
    }
}
fn locked<T>(
    storage: &AgentStorage,
    operation: impl FnOnce(
        &Connection,
        &Path,
        &AtomicBool,
        &mut MemoryBlocks,
    ) -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    let state = &storage.database.shared;
    let guard = state
        .connection
        .lock()
        .map_err(|_| err(K::Closed, "database lock poisoned"))?;
    let db = open_connection(state, &guard)?;
    let mut memory = state
        .temporary
        .lock()
        .map_err(|_| err(K::Closed, "TEMP lock poisoned"))?;
    operation(db, &state.block_root, &state.retired, &mut memory)
}
pub fn snapshot_block(
    storage: &AgentStorage,
    name: &str,
    instance: Option<&str>,
) -> Result<(), StorageError> {
    locked(storage, |db, root, retired, memory| {
        if let Some(block) = memory_block_mut(memory, name, instance)? {
            return block.snapshot();
        }
        let current = resolve(db, name, instance)?;
        let snapshot = snapshot_mapping(&current, next_id(db, &current)?);
        let source = block_path(root, &current)?;
        let destination = block_path(root, &snapshot)?;
        publication::begin(root, &snapshot)?;
        if let Err(failed) = copy_database(&source, &destination) {
            publication::abandon(root, &snapshot)?;
            return Err(failed);
        }
        let result = transaction(db, retired, || {
            insert(db, &snapshot)?;
            db.execute("UPDATE block_snapshots SET upstream_id=?1 WHERE block_name=?2 AND instance=?3 AND snapshot_id=0",params![snapshot.id,current.name,current.instance]).map_err(write_err)?;
            Ok(())
        });
        if result.is_ok() {
            if let Err(failed) = publication::finish(root, &snapshot) {
                retired.store(true, Ordering::Release);
                return Err(failed);
            }
        } else if !retired.load(Ordering::Acquire) {
            publication::abandon(root, &snapshot)?;
        }
        result
    })
}
pub fn read_block_snapshots(
    storage: &AgentStorage,
    name: &str,
    instance: Option<&str>,
) -> Result<Value, StorageError> {
    locked(storage, |db, root, _, memory| {
        if let Some(block) = memory_block_mut(memory, name, instance)? {
            return Ok(block.query());
        }
        let current = resolve(db, name, instance)?;
        let value = |m: &Mapping| json!({"file_name":m.file,"upstream_id":m.upstream});
        let mut snapshots = Vec::new();
        for m in mappings(db)?
            .into_iter()
            .filter(|m| m.name == current.name && m.instance == current.instance && m.id > 0)
        {
            block_path(root, &m)?;
            let mut v = value(&m);
            v["snapshot_id"] = json!(m.id);
            snapshots.push(v);
        }
        Ok(json!({"timeline":value(&current),"snapshots":snapshots}))
    })
}
pub fn restore_block(
    storage: &AgentStorage,
    name: &str,
    instance: Option<&str>,
    snapshot_id: u64,
) -> Result<(), StorageError> {
    locked(storage, |db, root, retired, memory| {
        if let Some(block) = memory_block_mut(memory, name, instance)? {
            return block.restore(snapshot_id);
        }
        let mut current = resolve(db, name, instance)?;
        let id = i64::try_from(snapshot_id).map_err(|e| err(K::InvalidRequest, e))?;
        let target = mappings(db)?
            .into_iter()
            .find(|m| {
                m.name == current.name && m.instance == current.instance && m.id == id && id > 0
            })
            .ok_or_else(|| err(K::InvalidRequest, "snapshot does not belong to Block"))?;
        validate_file(&block_path(root, &target)?)?;
        let work = block_path(root, &current)?;
        validate_file(&work)?;
        let connection = Connection::open_with_flags(&work, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(write_err)?;
        let (busy, _, _): (i64, i64, i64) = connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .map_err(write_err)?;
        if busy != 0 {
            return Err(write_err("Block checkpoint is busy"));
        }
        connection.close().map_err(|(_, e)| write_err(e))?;
        sync_file(&work)?;
        let intent = Intent {
            archive_id: next_id(db, &current)?,
            target_id: id,
        };
        let archive_path = block_path(root, &snapshot_mapping(&current, intent.archive_id))?;
        if archive_path.exists() {
            return Err(write_err("unregistered restore archive already exists"));
        }
        transaction(db, retired, || {
            db.execute("UPDATE block_snapshots SET restore_intent=?1 WHERE block_name=?2 AND instance=?3 AND snapshot_id=0",params![serde_json::to_string(&intent).map_err(write_err)?,current.name,current.instance]).map_err(write_err)?;
            Ok(())
        })?;
        current.intent = Some(intent);
        let result = finish_restore(db, root, retired, &current);
        if result.is_err() {
            retired.store(true, Ordering::Release);
        }
        result
    })
}
fn finish_restore(
    db: &Connection,
    root: &Path,
    retired: &AtomicBool,
    current: &Mapping,
) -> Result<(), StorageError> {
    let intent = current
        .intent
        .as_ref()
        .ok_or_else(|| schema_err("missing restore intent"))?;
    let all = mappings(db)?;
    let target = all
        .iter()
        .find(|m| {
            m.name == current.name
                && m.instance == current.instance
                && m.id == intent.target_id
                && m.id > 0
        })
        .ok_or_else(|| schema_err("restore target missing"))?;
    if intent.archive_id <= 0
        || all.iter().any(|m| {
            m.name == current.name && m.instance == current.instance && m.id == intent.archive_id
        })
    {
        return Err(schema_err("invalid restore intent"));
    }
    let archive = snapshot_mapping(current, intent.archive_id);
    let archive_path = block_path(root, &archive)?;
    let work = block_path(root, current)?;
    let target_path = block_path(root, target)?;
    validate_file(&target_path)?;
    if !archive_path.exists() {
        validate_file(&work)?;
        fs::rename(&work, &archive_path).map_err(write_err)?;
        sync_directory(parent(&work))?;
    }
    validate_file(&archive_path)?;
    // This path belongs exclusively to the durable intent and can be regenerated.
    let temp = work.with_extension("restore");
    if fs::symlink_metadata(&temp).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(schema_err("symlink restore temporary"));
    }
    if temp.exists() {
        fs::remove_file(&temp).map_err(write_err)?;
    }
    copy_database(&target_path, &temp)?;
    fs::rename(&temp, &work).map_err(write_err)?;
    sync_file(&work)?;
    transaction(db, retired, || {
        insert(db, &archive)?;
        db.execute("UPDATE block_snapshots SET upstream_id=?1,restore_intent=NULL WHERE block_name=?2 AND instance=?3 AND snapshot_id=0",params![target.id,current.name,current.instance]).map_err(write_err)?;
        Ok(())
    })
}
pub(crate) fn initialize(
    db: &Connection,
    root: &Path,
    retired: &AtomicBool,
) -> Result<(), StorageError> {
    publication::recover(db, root)?;
    for m in mappings(db)?
        .into_iter()
        .filter(|m| m.id == 0 && m.intent.is_some())
    {
        finish_restore(db, root, retired, &m)?;
    }
    let all = mappings(db)?;
    for m in &all {
        valid_name(&m.name).map_err(schema_err)?;
        if m.upstream.is_some_and(|id| {
            !all.iter()
                .any(|p| p.name == m.name && p.instance == m.instance && p.id == id && id > 0)
        }) {
            return Err(schema_err("missing snapshot ancestor"));
        }
        let mut seen = BTreeSet::new();
        let mut cursor = m.upstream;
        while let Some(id) = cursor {
            if !seen.insert(id) {
                return Err(schema_err("cyclic snapshot ancestry"));
            }
            cursor = all
                .iter()
                .find(|p| p.name == m.name && p.instance == m.instance && p.id == id)
                .and_then(|p| p.upstream);
        }
        if !all
            .iter()
            .any(|p| p.name == m.name && p.instance == m.instance && p.id == 0)
        {
            return Err(schema_err("snapshot without timeline"));
        }
        validate_file(&block_path(root, m)?)?;
    }
    Ok(())
}
pub(crate) fn is_operation(op: &StorageOperation) -> bool {
    matches!(
        op,
        StorageOperation::CreateBlock { .. }
            | StorageOperation::ReadMessages { .. }
            | StorageOperation::ReadMessageSources { .. }
            | StorageOperation::ReplaceMessages { .. }
            | StorageOperation::DropTemporaryBlocks { .. }
    )
}
fn create(
    db: &Connection,
    root: &Path,
    retired: &AtomicBool,
    name: String,
    instance: Option<String>,
) -> Result<(), StorageError> {
    valid_name(&name)?;
    let ns = namespace(instance.as_deref())?;
    let all = mappings(db)?;
    if all
        .iter()
        .any(|m| m.name == name && m.id == 0 && (m.instance.is_empty() != ns.is_empty()))
    {
        return Err(err(K::LifecycleMismatch, &name));
    }
    if let Some(existing) = all
        .iter()
        .find(|m| m.name == name && m.instance == ns && m.id == 0)
    {
        if existing.intent.is_some() {
            return Err(err(K::CleanupFailed, "unfinished restore"));
        }
        return validate_file(&block_path(root, existing)?);
    }
    let m = Mapping {
        name,
        instance: ns.to_owned(),
        id: 0,
        file: String::new(),
        upstream: None,
        intent: None,
    };
    let m = Mapping {
        file: filename(&m.name, &m.instance, 0),
        ..m
    };
    let path = block_path(root, &m)?;
    publication::begin(root, &m)?;
    let outcome = (|| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(write_err)?;
        let connection = Connection::open(&path).map_err(write_err)?;
        connection
            .execute_batch(&format!(
                "BEGIN IMMEDIATE;{MESSAGES}PRAGMA user_version={BLOCK_VERSION};COMMIT;"
            ))
            .map_err(write_err)?;
        connection.close().map_err(|(_, e)| write_err(e))?;
        sync_file(&path)?;
        transaction(db, retired, || insert(db, &m))
    })();
    if outcome.is_ok() {
        if let Err(failed) = publication::finish(root, &m) {
            retired.store(true, Ordering::Release);
            return Err(failed);
        }
    } else if !retired.load(Ordering::Acquire) {
        publication::abandon(root, &m)?;
    }
    outcome
}
fn selected(
    db: &Connection,
    root: &Path,
    memory: &MemoryBlocks,
    selector: &MessageSelector,
) -> Result<Vec<Value>, StorageError> {
    if let Some(instance) = selector.instance.as_deref() {
        namespace(Some(instance))?;
        if let Some(block) = memory.get(&(instance.to_owned(), selector.block.clone())) {
            let values = &block.messages;
            let (a, b) = range(selector.selection, values.len(), false)?;
            return Ok(values[a..b].to_vec());
        }
    }
    let m = resolve(db, &selector.block, selector.instance.as_deref())?;
    let path = block_path(root, &m)?;
    let connection =
        Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(read_err)?;
    let values = message_values(&connection)?;
    let (a, b) = range(selector.selection, values.len(), false)?;
    Ok(values[a..b].to_vec())
}
fn message_values(connection: &Connection) -> Result<Vec<Value>, StorageError> {
    read_rows(connection, "main")
}

fn read_rows(connection: &Connection, schema: &'static str) -> Result<Vec<Value>, StorageError> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT position,{} FROM {schema}.messages ORDER BY position",
            messages::COLUMNS
        ))
        .map_err(read_err)?;
    let mut rows = statement.query([]).map_err(read_err)?;
    let mut values = Vec::new();
    while let Some(row) = rows.next().map_err(read_err)? {
        if row.get::<_, usize>(0).map_err(schema_err)? != values.len() {
            return Err(schema_err("noncontiguous Block positions"));
        }
        values.push(messages::join(
            messages::from_row(row, 1).map_err(read_err)?,
            true,
        )?);
    }
    Ok(values)
}

fn append_rows(db: &Connection, offset: usize, values: &[Value]) -> Result<(), StorageError> {
    let mut statement = db.prepare(
        "INSERT INTO main.messages(position,sequence,role,content,data,tool_call,payload) VALUES(?1,?2,?3,?4,?5,?6,?7)"
    ).map_err(write_err)?;
    for (i, value) in values.iter().enumerate() {
        let row = messages::split(value)?;
        if statement
            .execute(params![
                offset + i,
                row.sequence,
                row.role,
                row.content,
                row.data,
                row.tool_call,
                row.payload
            ])
            .map_err(write_err)?
            != 1
        {
            return Err(write_err("Block insert did not write one message"));
        }
    }
    Ok(())
}

fn writable(path: &Path) -> Result<Connection, StorageError> {
    validate_file(path)?;
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(write_err)
}

fn block_revision(values: &[Value]) -> Result<String, StorageError> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, values).map_err(read_err)?;
    Ok(format!("{:x}", hash.finalize()))
}

/// Read the ordered messages and the SHA-256 of their compact JSON array.
pub fn read_block_versioned(
    storage: &AgentStorage,
    name: &str,
    instance: Option<&str>,
) -> Result<(Vec<Value>, String), StorageError> {
    locked(storage, |db, root, _, memory| {
        let selector = MessageSelector {
            block: name.into(),
            instance: instance.map(Into::into),
            selection: MessageSelection::All,
        };
        let values = selected(db, root, memory, &selector)?;
        let revision = block_revision(&values)?;
        Ok((values, revision))
    })
}

fn replacement_row(value: &Value) -> Result<messages::MessageRow, StorageError> {
    let row = messages::split(value)?;
    if value.get("sequence").is_some()
        || (row.role == "inject"
            && value["messages"]
                .as_array()
                .is_some_and(|items| items.iter().any(|m| m.get("sequence").is_some())))
    {
        return Err(err(K::InvalidRecord, "replacement cannot supply sequence"));
    }
    Ok(row)
}

/// Replace or delete one zero-based position only if the entire Block still matches.
pub fn edit_block_message(
    storage: &AgentStorage,
    name: &str,
    instance: Option<&str>,
    revision: &str,
    index: u64,
    replacement: Option<Value>,
) -> Result<(), StorageError> {
    locked(storage, |db, root, retired, memory| {
        let check = |values: &[Value]| {
            if block_revision(values)? != revision {
                return Err(err(K::BlockConflict, "Block content changed"));
            }
            if index >= values.len() as u64 {
                return Err(err(K::InvalidRange, "message index outside Block"));
            }
            Ok(index as usize)
        };
        if let Some(block) = memory_block_mut(memory, name, instance)? {
            let position = check(&block.messages)?;
            if let Some(value) = replacement {
                replacement_row(&value)?;
                block.messages[position] = value;
            } else {
                block.messages.remove(position);
            }
            return Ok(());
        }

        let path = block_path(root, &resolve(db, name, instance)?)?;
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(write_err)?;
        transaction(&connection, retired, || {
            let values = message_values(&connection)?;
            let position = check(&values)?;
            let changed = if let Some(value) = &replacement {
                let row = replacement_row(value)?;
                connection.execute(
                    "UPDATE messages SET sequence=NULL,role=?1,content=?2,data=?3,tool_call=?4,payload=?5 WHERE position=?6",
                    params![row.role, row.content, row.data, row.tool_call, row.payload, position],
                )
            } else {
                connection.execute("DELETE FROM messages WHERE position=?1", [position])
            }
            .map_err(write_err)?;
            if changed != 1 {
                return Err(write_err("expected one edited Block message"));
            }
            if replacement.is_none() {
                // Move into the vacant primary key in ascending order, independent of SQLite's scan order.
                let mut shift = connection
                    .prepare("UPDATE messages SET position=position-1 WHERE position=?1")
                    .map_err(write_err)?;
                for next in position + 1..values.len() {
                    if shift.execute([next]).map_err(write_err)? != 1 {
                        return Err(write_err("missing Block message during shift"));
                    }
                }
            }
            Ok(())
        })
    })
}

fn edit_messages<T>(
    db: &Connection,
    root: &Path,
    retired: &AtomicBool,
    memory: &mut MemoryBlocks,
    name: &str,
    instance: Option<&str>,
    edit: impl FnOnce(&mut Vec<Value>, bool) -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    if let Some(block) = memory_block_mut(memory, name, instance)? {
        // Edits must finish all fallible checks before mutating a TEMP vector.
        return edit(&mut block.messages, true);
    }
    let path = block_path(root, &resolve(db, name, instance)?)?;
    let connection =
        Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(write_err)?;
    transaction(&connection, retired, || {
        let mut values = message_values(&connection)?;
        let before = values.len();
        let result = edit(&mut values, false)?;
        if connection
            .execute("DELETE FROM messages", [])
            .map_err(write_err)?
            != before
        {
            return Err(write_err("incomplete Block deletion"));
        }
        append_rows(&connection, 0, &values)?;
        Ok(result)
    })
}

fn decode<T: DeserializeOwned>(value: &Value) -> Result<T, StorageError> {
    T::deserialize(value).map_err(|e| err(K::InvalidRecord, e))
}

/// Decode before consuming: an incompatible head stays in the queue.
pub fn take_block_message<T: DeserializeOwned>(
    storage: &AgentStorage,
    name: &str,
    instance: Option<&str>,
) -> Result<Option<T>, StorageError> {
    locked(storage, |db, root, retired, memory| {
        edit_messages(db, root, retired, memory, name, instance, |values, _| {
            let Some(first) = values.first() else {
                return Ok(None);
            };
            let item = decode(first)?;
            values.remove(0);
            Ok(Some(item))
        })
    })
}

/// Append the source in order and empty it under the same admission lock.
/// Both sequences must decode as T; snapshots and history are untouched.
pub fn move_block_messages<T: DeserializeOwned>(
    storage: &AgentStorage,
    from: &str,
    to: &str,
    instance: &str,
) -> Result<(), StorageError> {
    locked(storage, |db, root, retired, memory| {
        if from == to {
            return Err(err(K::InvalidRequest, "cannot move a Block to itself"));
        }
        let source = (instance.to_owned(), from.to_owned());
        let destination = (instance.to_owned(), to.to_owned());
        let disk_path = |name| block_path(root, &resolve(db, name, Some(instance))?);
        let check = |values: &[Value]| -> Result<(), StorageError> {
            for value in values {
                decode::<T>(value)?;
            }
            Ok(())
        };
        let src_len = memory_block_mut(memory, from, Some(instance))?.map(|b| b.messages.len());
        if let Some(target) = memory_block_mut(memory, to, Some(instance))? {
            check(&target.messages)?;
            // No allocation or validation may fail after consuming the source.
            let mut moved = if let Some(len) = src_len {
                target.messages.try_reserve(len).map_err(write_err)?;
                let src = memory
                    .get_mut(&source)
                    .expect("source held under TEMP lock");
                check(&src.messages)?;
                std::mem::take(&mut src.messages)
            } else {
                let src = writable(&disk_path(from)?)?;
                transaction(&src, retired, || {
                    let values = message_values(&src)?;
                    check(&values)?;
                    target
                        .messages
                        .try_reserve(values.len())
                        .map_err(write_err)?;
                    src.execute("DELETE FROM messages", []).map_err(write_err)?;
                    Ok(values)
                })?
            };
            memory
                .get_mut(&destination)
                .expect("destination held under TEMP lock")
                .messages
                .append(&mut moved);
            return Ok(());
        }

        let dst = writable(&disk_path(to)?)?;
        if src_len.is_none() {
            let path = disk_path(from)?;
            validate_file(&path)?;
            let file = path
                .to_str()
                .ok_or_else(|| err(K::InvalidRequest, "non-UTF8 Block path"))?;
            dst.execute("ATTACH DATABASE ?1 AS origin", [file])
                .map_err(write_err)?;
        }
        transaction(&dst, retired, || {
            let current = message_values(&dst)?;
            check(&current)?;
            let rows;
            let values = if let Some(src) = memory.get(&source) {
                &src.messages
            } else {
                rows = read_rows(&dst, "origin")?;
                &rows
            };
            check(values)?;
            append_rows(&dst, current.len(), values)?;
            if src_len.is_none() {
                dst.execute("DELETE FROM origin.messages", [])
                    .map_err(write_err)?;
            }
            Ok(())
        })?;
        if let Some(src) = memory.get_mut(&source) {
            src.messages.clear();
        }
        Ok(())
    })
}

fn source_values(
    db: &Connection,
    root: &Path,
    memory: &MemoryBlocks,
    sources: Vec<MessageSource>,
) -> Result<Vec<Value>, StorageError> {
    let mut values = Vec::new();
    for source in sources {
        values.extend(match source {
            MessageSource::Stored(s) => selected(db, root, memory, &s)?,
            MessageSource::Literal(v) => v,
        });
    }
    Ok(values)
}
pub(crate) fn execute(
    db: &Connection,
    root: &Path,
    retired: &AtomicBool,
    memory: &mut MemoryBlocks,
    op: StorageOperation,
) -> Result<StorageValue, StorageError> {
    match op {
        StorageOperation::CreateBlock { name, instance } => {
            valid_name(&name)?;
            if let Some(instance) = instance {
                namespace(Some(&instance))?;
                if mappings(db)?.iter().any(|m| m.name == name) {
                    return Err(err(K::LifecycleMismatch, name));
                }
                memory.entry((instance, name)).or_default();
            } else {
                if memory.keys().any(|(_, n)| n == &name) {
                    return Err(err(K::LifecycleMismatch, name));
                }
                create(db, root, retired, name, None)?;
            }
        }
        StorageOperation::ReadMessages { selectors } => {
            return Ok(StorageValue::Messages(source_values(
                db,
                root,
                memory,
                selectors.into_iter().map(MessageSource::Stored).collect(),
            )?))
        }
        StorageOperation::ReadMessageSources { sources } => {
            return Ok(StorageValue::Messages(source_values(
                db, root, memory, sources,
            )?))
        }
        StorageOperation::ReplaceMessages { sources, target } => {
            let replacement = source_values(db, root, memory, sources)?;
            edit_messages(
                db,
                root,
                retired,
                memory,
                &target.block,
                target.instance.as_deref(),
                |values, temporary| {
                    let (a, b) = range(target.selection, values.len(), true)?;
                    if temporary {
                        for value in &replacement {
                            messages::split(value)?;
                        }
                    }
                    values.splice(a..b, replacement);
                    Ok(())
                },
            )?;
        }
        StorageOperation::DropTemporaryBlocks { instance } => {
            namespace(Some(&instance))?;
            memory.retain(|(owner, _), _| owner != &instance);
        }
        _ => return Err(err(K::InvalidRequest, "not a Block operation")),
    }
    Ok(StorageValue::Unit)
}
