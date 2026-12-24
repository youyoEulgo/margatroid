mod pages;
pub use pages::{read_agent_log_page, read_mcl_page, read_record_watermarks};
mod blocks;
mod logs;
mod messages;
mod page_store;
pub use page_store::{PageRef, PageStore};

pub use blocks::{
    edit_block_message, move_block_messages, read_block_snapshots, read_block_versioned,
    restore_block, snapshot_block, take_block_message, with_pages,
};
pub use logs::{append_agent_log, read_agent_logs};
pub mod components;
pub mod error;
pub mod events;
pub mod types;

pub use components::AgentStorage;
pub use error::{StorageError, StorageErrorKind};
pub use events::{StorageReply, StorageRequest};
pub use types::*;

use rusqlite::{params, Connection, OptionalExtension};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock, Weak,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use StorageErrorKind as K;

pub const SCHEMA_VERSION: i64 = 10;
const AGENT_DATA: &str = "CREATE TABLE agent_data(
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL CHECK(json_valid(value)),
    visibility TEXT NOT NULL DEFAULT 'private' CHECK(visibility IN ('private','workspace'))
);";
const AGENT_SESSION: &str = "CREATE TABLE agent_session(id INTEGER PRIMARY KEY CHECK(id=1),identity TEXT NOT NULL CHECK(typeof(identity)='text' AND length(identity)>0),extension TEXT CHECK(extension IS NULL OR typeof(extension)='text'));";
const AGENT_LOGS: &str = "CREATE TABLE agent_logs(sequence INTEGER PRIMARY KEY CHECK(sequence>0),created_at_ms INTEGER NOT NULL CHECK(typeof(created_at_ms)='integer' AND created_at_ms>=0),level TEXT NOT NULL CHECK(typeof(level)='text' AND level IN ('debug','info','warn','error')),source TEXT NOT NULL CHECK(typeof(source)='text' AND source IN ('driver','tool','host')),stage TEXT NOT NULL CHECK(typeof(stage)='text'),message TEXT NOT NULL CHECK(typeof(message)='text'),details_json TEXT CHECK(details_json IS NULL OR (typeof(details_json)='text' AND json_valid(details_json) AND json_type(details_json)='object')),context_json TEXT CHECK(context_json IS NULL OR (typeof(context_json)='text' AND json_valid(context_json) AND json_type(context_json)='object')),origin TEXT CHECK(origin IS NULL OR typeof(origin)='text'),raw_error TEXT CHECK(raw_error IS NULL OR typeof(raw_error)='text'),traceback TEXT CHECK(traceback IS NULL OR typeof(traceback)='text'));";
const AGENT_USAGE: &str = "CREATE TABLE agent_usage(id INTEGER PRIMARY KEY CHECK(id=1),totals TEXT NOT NULL CHECK(json_valid(totals) AND json_type(totals)='object'));";
const MCL_RECORDS: &str = "CREATE TABLE mcl_records(sequence INTEGER PRIMARY KEY CHECK(sequence>0),source TEXT NOT NULL CHECK(length(source)>0),turn TEXT,content TEXT NOT NULL,payload TEXT NOT NULL,created_at_ms INTEGER NOT NULL CHECK(created_at_ms>=0));";

fn err(kind: K, message: impl std::fmt::Display) -> StorageError {
    StorageError::new(kind, message)
}
fn read_err(e: impl std::fmt::Display) -> StorageError {
    err(K::ReadFailed, e)
}
fn write_err(e: impl std::fmt::Display) -> StorageError {
    err(K::WriteFailed, e)
}
fn schema_err(e: impl std::fmt::Display) -> StorageError {
    err(K::SchemaMismatch, e)
}
fn normalize(sql: &str) -> String {
    let mut normalized = String::new();
    let mut quote = None;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        if let Some(end) = quote {
            normalized.push(c);
            if c == end {
                if chars.peek() == Some(&end) {
                    normalized.push(chars.next().unwrap());
                } else {
                    quote = None;
                }
            }
        } else if matches!(c, '\'' | '"' | '`' | '[') {
            quote = Some(if c == '[' { ']' } else { c });
            normalized.push(c);
        } else if !c.is_whitespace() && c != ';' {
            normalized.extend(c.to_lowercase());
        }
    }
    normalized
}
fn schema(db: &Connection) -> Result<BTreeMap<String, String>, StorageError> {
    db.prepare("SELECT name,coalesce(sql,'') FROM sqlite_master WHERE name NOT GLOB 'sqlite_*' ORDER BY name").map_err(schema_err)?
        .query_map([], |r| Ok((r.get(0)?, normalize(&r.get::<_, String>(1)?)))).map_err(schema_err)?
        .collect::<rusqlite::Result<_>>().map_err(schema_err)
}
fn expected(sql: &str) -> Result<BTreeMap<String, String>, StorageError> {
    let db = Connection::open_in_memory().map_err(schema_err)?;
    db.execute_batch(sql).map_err(schema_err)?;
    schema(&db)
}
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}
fn absolute(path: &Path) -> Result<PathBuf, StorageError> {
    fs::create_dir_all(parent(path)).map_err(write_err)?;
    if path.exists() {
        fs::canonicalize(path).map_err(read_err)
    } else {
        Ok(fs::canonicalize(parent(path)).map_err(read_err)?.join(
            path.file_name()
                .ok_or_else(|| err(K::InvalidRequest, "path has no filename"))?,
        ))
    }
}

pub fn open_storage(
    database_path: &Path,
    settings_path: &Path,
    default_settings: &str,
) -> Result<AgentStorage, StorageError> {
    static DATABASES: OnceLock<Mutex<HashMap<PathBuf, Weak<types::DatabaseState>>>> =
        OnceLock::new();
    static SETTINGS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();
    let db_path = absolute(database_path)?;
    let settings_path = absolute(settings_path)?;
    if db_path == settings_path {
        return Err(err(
            K::InvalidRequest,
            "database and settings paths must differ",
        ));
    }
    let mut registry = DATABASES
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| err(K::Closed, "database registry poisoned"))?;
    let existing = registry.get(&db_path).and_then(Weak::upgrade);
    let existing = match existing {
        Some(shared) => {
            let guard = shared
                .connection
                .lock()
                .map_err(|_| err(K::Closed, "database lock poisoned"))?;
            if guard.is_none() {
                None
            } else {
                let db = open_connection(&shared, &guard)?;
                if schema_version(db)? != SCHEMA_VERSION {
                    return Err(schema_err(format!("expected schema version {SCHEMA_VERSION}")));
                }
                session_state(db)?;
                load_usage(db)?;
                drop(guard);
                Some(shared)
            }
        }
        None => None,
    };
    let shared = if let Some(shared) = existing {
        shared
    } else {
        let connection = Connection::open(&db_path).map_err(write_err)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(write_err)?;
        connection
            .execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(write_err)?;
        let (new_db, usage) = initialize(&connection)?;
        let block_root = parent(&db_path).join("snapshots");
        let pages = blocks::initialize(&connection, &block_root, &db_path, new_db)?;
        let (record_changes, _) =
            tokio::sync::watch::channel(pages::record_watermarks(&connection)?);
        let shared = Arc::new(types::DatabaseState {
            usage: tokio::sync::watch::channel(usage).0,
            record_changes,
            block_root,
            pages: Mutex::new(Some(pages)),
            connection: Mutex::new(Some(connection)),
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
        });
        registry.insert(db_path, Arc::downgrade(&shared));
        shared
    };
    let database = StorageDatabase { shared };
    drop(registry);
    let mut locks = SETTINGS
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| err(K::Closed, "settings registry poisoned"))?;
    let settings_lock = locks
        .get(&settings_path)
        .and_then(Weak::upgrade)
        .unwrap_or_else(|| {
            let lock = Arc::new(Mutex::new(()));
            locks.insert(settings_path.clone(), Arc::downgrade(&lock));
            lock
        });
    drop(locks);
    {
        let connection = database
            .shared
            .connection
            .lock()
            .map_err(|_| err(K::Closed, "database lock poisoned"))?;
        open_connection(&database.shared, &connection)?;
        let _guard = settings_lock
            .lock()
            .map_err(|_| err(K::Closed, "settings lock poisoned"))?;
        if !settings_path.exists() {
            parse_config(default_settings)?;
            atomic_write(&settings_path, default_settings.as_bytes(), false)?;
        }
        read_config(&settings_path)?;
    }
    Ok(AgentStorage {
        database,
        settings_path,
        settings_lock,
    })
}

fn open_connection<'a>(
    state: &types::DatabaseState,
    connection: &'a Option<Connection>,
) -> Result<&'a Connection, StorageError> {
    if state.retired.load(Ordering::Acquire) {
        return Err(err(
            if state.closing.load(Ordering::Acquire) {
                K::Closed
            } else {
                K::CleanupFailed
            },
            "database connection retired",
        ));
    }
    connection
        .as_ref()
        .ok_or_else(|| err(K::Closed, "database connection closed"))
}

/// Retire every clone and physically close its shared SQLite connection.
/// Async callers must run this in a blocking worker and await its completion.
pub fn close_storage(storage: &AgentStorage) -> Result<(), StorageError> {
    let state = &storage.database.shared;
    let mut guard = state
        .connection
        .lock()
        .map_err(|_| err(K::CloseFailed, "database lock poisoned"))?;
    state.closing.store(true, Ordering::Release);
    state.retired.store(true, Ordering::Release);
    let mut pages = state
        .pages
        .lock()
        .map_err(|_| err(K::CloseFailed, "page store lock poisoned"))?;
    if let Some(store) = pages.take() {
        store.close()?;
    }
    if let Some(connection) = guard.take() {
        if let Err((connection, error)) = connection.close() {
            *guard = Some(connection);
            return Err(err(K::CloseFailed, error));
        }
    }
    Ok(())
}

fn schema_version(db: &Connection) -> Result<i64, StorageError> {
    db.query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(schema_err)
}

fn initialize(db: &Connection) -> Result<(bool, AgentTokenUsage), StorageError> {
    let ddl = format!(
        "{MCL_RECORDS}{AGENT_LOGS}{AGENT_SESSION}{AGENT_USAGE}{AGENT_DATA}{}{}",
        page_store::POOL,
        blocks::SCHEMA
    );
    db.execute_batch("BEGIN IMMEDIATE").map_err(write_err)?;
    let outcome = (|| {
        let actual = schema(db)?;
        let version = schema_version(db)?;
        let new_db = actual.is_empty() && version == 0;
        if new_db {
            db.execute_batch(&format!("{ddl}PRAGMA user_version={SCHEMA_VERSION};"))
                .map_err(write_err)?;
            db.execute("INSERT INTO page_pool VALUES(1,randomblob(16))", [])
                .map_err(write_err)?;
            db.execute(
                "INSERT INTO agent_usage VALUES(1,?1)",
                [serde_json::to_string(&AgentTokenUsage::default()).map_err(write_err)?],
            )
            .map_err(write_err)?;
            db.execute(
                "INSERT INTO agent_session(id,identity,extension) VALUES(1,lower(hex(randomblob(32))),NULL)",
                [],
            )
            .map_err(write_err)?;
        } else if version != SCHEMA_VERSION || actual != expected(&ddl)? {
            return Err(schema_err(format!(
                "database does not match AgentStorage schema version {SCHEMA_VERSION}"
            )));
        }
        session_state(db)?;
        Ok((new_db, load_usage(db)?))
    })();
    finish_transaction(db, &AtomicBool::new(false), outcome)
}

fn validate_agent_data_key(key: &str) -> Result<(), StorageError> {
    if key.len() > 128 || key.trim().is_empty() || key.chars().any(char::is_control) {
        return Err(err(K::InvalidRequest, "invalid Agent data key"));
    }
    Ok(())
}

fn agent_data_transaction<T>(
    storage: &AgentStorage,
    write: bool,
    operation: impl FnOnce(&Connection) -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    let state = &storage.database.shared;
    let guard = state
        .connection
        .lock()
        .map_err(|_| err(K::Closed, "database lock poisoned"))?;
    let db = open_connection(state, &guard)?;
    if write {
        db.execute_batch("BEGIN IMMEDIATE").map_err(write_err)?;
    } else {
        db.execute_batch("BEGIN DEFERRED").map_err(read_err)?;
    }
    finish_transaction(db, &state.retired, operation(db))
}

/// With public_only, private keys are indistinguishable from missing keys.
pub fn get_agent_data(
    storage: &AgentStorage,
    key: &str,
    public_only: bool,
) -> Result<Option<serde_json::Value>, StorageError> {
    validate_agent_data_key(key)?;
    agent_data_transaction(storage, false, |db| {
        let value: Option<String> = db
            .query_row(
                "SELECT value FROM agent_data WHERE key=?1 AND (NOT ?2 OR visibility='workspace')",
                params![key, public_only],
                |row| row.get(0),
            )
            .optional()
            .map_err(read_err)?;
        value.map(|text| serde_json::from_str(&text).map_err(read_err)).transpose()
    })
}

/// Return visible keys in ascending key order, without loading values.
pub fn list_agent_data(
    storage: &AgentStorage,
    public_only: bool,
) -> Result<Vec<String>, StorageError> {
    agent_data_transaction(storage, false, |db| {
        let mut statement = db
            .prepare("SELECT key FROM agent_data WHERE NOT ?1 OR visibility='workspace' ORDER BY key")
            .map_err(read_err)?;
        let keys = statement.query_map([public_only], |row| row.get(0)).map_err(read_err)?;
        keys.collect::<rusqlite::Result<_>>().map_err(read_err)
    })
}

/// Atomically upsert distinct keys. The flag is true for workspace, false for private.
pub fn set_agent_data(
    storage: &AgentStorage,
    entries: Vec<(String, serde_json::Value, bool)>,
) -> Result<(), StorageError> {
    if entries.len() > 64 {
        return Err(err(K::InvalidRequest, "Agent data batch exceeds 64 entries"));
    }
    let mut seen = HashSet::new();
    let mut rows = Vec::with_capacity(entries.len());
    for (key, value, workspace) in &entries {
        validate_agent_data_key(key)?;
        if !seen.insert(key) {
            return Err(err(K::InvalidRequest, "duplicate Agent data key"));
        }
        let text = serde_json::to_string(value).map_err(write_err)?;
        if text.len() > 64 * 1024 {
            return Err(err(K::InvalidRequest, "Agent data value exceeds 64 KiB"));
        }
        let visibility = if *workspace { "workspace" } else { "private" };
        rows.push((key, text, visibility));
    }
    agent_data_transaction(storage, true, |db| {
        let mut statement = db
            .prepare(
                "INSERT INTO agent_data(key,value,visibility) VALUES(?1,?2,?3)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value,visibility=excluded.visibility",
            )
            .map_err(write_err)?;
        for row in rows {
            if statement.execute(row).map_err(write_err)? != 1 {
                return Err(write_err("Agent data entry was not written"));
            }
        }
        Ok(())
    })
}

/// Deleting a missing key succeeds.
pub fn delete_agent_data(storage: &AgentStorage, key: &str) -> Result<(), StorageError> {
    validate_agent_data_key(key)?;
    agent_data_transaction(storage, true, |db| {
        db.execute("DELETE FROM agent_data WHERE key=?1", [key]).map_err(write_err)?;
        Ok(())
    })
}

fn load_usage(db: &Connection) -> Result<AgentTokenUsage, StorageError> {
    let totals: String = db
        .query_row(
            "SELECT totals FROM agent_usage WHERE id=1 AND (SELECT count(*) FROM agent_usage)=1",
            [],
            |r| r.get(0),
        )
        .map_err(schema_err)?;
    let usage: AgentTokenUsage = serde_json::from_str(&totals).map_err(schema_err)?;
    if usage.revision != usage.inference_count
        || usage.cache_reported_input_tokens > usage.input_tokens
    {
        return Err(schema_err("invalid cumulative usage"));
    }
    Ok(usage)
}

/// Record one successful inference. Only committed totals are published.
pub fn record_usage(
    storage: &AgentStorage,
    usage: &margatroid_message::TokenUsage,
) -> Result<(), StorageError> {
    let state = &storage.database.shared;
    let guard = state
        .connection
        .lock()
        .map_err(|_| err(K::Closed, "database lock poisoned"))?;
    let db = open_connection(state, &guard)?;
    db.execute_batch("BEGIN IMMEDIATE").map_err(write_err)?;
    let outcome = (|| {
        let mut total = load_usage(db)?;
        total.revision = total
            .revision
            .checked_add(1)
            .ok_or_else(|| write_err("usage revision exhausted"))?;
        total.inference_count = total.revision;
        total.input_tokens = total.input_tokens.saturating_add(usage.input_tokens);
        total.output_tokens = total.output_tokens.saturating_add(usage.output_tokens);
        if let Some(hits) = usage.cache_hit_tokens {
            total.cache_hit_tokens = total.cache_hit_tokens.saturating_add(hits);
            total.cache_reported_input_tokens = total
                .cache_reported_input_tokens
                .saturating_add(usage.input_tokens);
        }
        let changed = db
            .execute(
                "UPDATE agent_usage SET totals=?1 WHERE id=1",
                [serde_json::to_string(&total).map_err(write_err)?],
            )
            .map_err(write_err)?;
        if changed != 1 {
            return Err(write_err("usage totals were not updated"));
        }
        Ok(total)
    })();
    let committed = finish_transaction(db, &state.retired, outcome)?;
    publish_usage(state, committed);
    Ok(())
}

fn session_state(db: &Connection) -> Result<AgentSessionState, StorageError> {
    let mut statement = db
        .prepare("SELECT id,identity,extension FROM agent_session")
        .map_err(schema_err)?;
    let mut rows = statement.query([]).map_err(schema_err)?;
    let row = rows
        .next()
        .map_err(schema_err)?
        .ok_or_else(|| schema_err("missing Agent session state"))?;
    let id: i64 = row.get(0).map_err(schema_err)?;
    let state = AgentSessionState {
        identity: row.get(1).map_err(schema_err)?,
        extension: row.get(2).map_err(schema_err)?,
    };
    if id != 1 || state.identity.is_empty() || rows.next().map_err(schema_err)?.is_some() {
        return Err(schema_err("invalid Agent session state"));
    }
    Ok(state)
}

/// Read persistent session state. Async callers must use a blocking worker and
/// await its real completion; the Agent owns the current in-memory state.
pub fn read_session_state(storage: &AgentStorage) -> Result<AgentSessionState, StorageError> {
    let state = &storage.database.shared;
    let guard = state
        .connection
        .lock()
        .map_err(|_| err(K::Closed, "database lock poisoned"))?;
    let db = open_connection(state, &guard)?;
    db.execute_batch("BEGIN DEFERRED").map_err(read_err)?;
    finish_transaction(db, &state.retired, session_state(db))
}

/// Persist an opaque inference-plugin extension, preserving the cache identity.
/// Async callers must use a blocking worker and await its real completion.
pub fn write_session_extension(
    storage: &AgentStorage,
    extension: Option<&str>,
) -> Result<(), StorageError> {
    let state = &storage.database.shared;
    let guard = state
        .connection
        .lock()
        .map_err(|_| err(K::Closed, "database lock poisoned"))?;
    let db = open_connection(state, &guard)?;
    db.execute_batch("BEGIN IMMEDIATE").map_err(write_err)?;
    let outcome = (|| {
        let current = session_state(db)?;
        if current.extension.as_deref() != extension {
            let changed = db
                .execute(
                    "UPDATE agent_session SET extension=?1 WHERE id=1",
                    [extension],
                )
                .map_err(write_err)?;
            if changed != 1 {
                return Err(write_err("Agent session extension was not updated"));
            }
        }
        Ok(())
    })();
    finish_transaction(db, &state.retired, outcome)
}

fn finish_transaction<T>(
    db: &Connection,
    retired: &AtomicBool,
    outcome: Result<T, StorageError>,
) -> Result<T, StorageError> {
    let outcome = outcome.and_then(|value| {
        db.execute_batch("COMMIT").map_err(|e| match &e {
            rusqlite::Error::SqliteFailure(code, _)
                if matches!(
                    code.code,
                    rusqlite::ErrorCode::SystemIoFailure
                        | rusqlite::ErrorCode::DiskFull
                        | rusqlite::ErrorCode::CannotOpen
                ) =>
            {
                err(K::CommitUnknown, e)
            }
            _ => write_err(e),
        })?;
        Ok(value)
    });
    if outcome.is_err() && !db.is_autocommit() {
        if let Err(e) = db.execute_batch("ROLLBACK") {
            retired.store(true, Ordering::Release);
            return Err(err(
                K::CleanupFailed,
                format!("{}; rollback failed: {e}", outcome.err().unwrap()),
            ));
        }
    }
    if !db.is_autocommit() {
        retired.store(true, Ordering::Release);
        return Err(err(K::CleanupFailed, "transaction remains open"));
    }
    outcome
}

pub fn execute_storage(
    storage: &AgentStorage,
    operation: StorageOperation,
) -> Result<StorageValue, StorageError> {
    if blocks::is_operation(&operation) {
        return with_pages(storage, |pages| blocks::execute(pages, operation));
    }
    let guard = storage
        .database
        .shared
        .connection
        .lock()
        .map_err(|_| err(K::Closed, "database lock poisoned"))?;
    let connection = open_connection(&storage.database.shared, &guard)?;
    if matches!(
        operation,
        StorageOperation::ReadConfig
            | StorageOperation::ReadConfigText
            | StorageOperation::UpdateConfig { .. }
            | StorageOperation::SetConfig { .. }
            | StorageOperation::DeleteConfig { .. }
    ) {
        let _guard = storage
            .settings_lock
            .lock()
            .map_err(|_| err(K::Closed, "settings lock poisoned"))?;
        return config_operation(&storage.settings_path, operation);
    }
    let read_only = matches!(operation, StorageOperation::ReadMclRecords);
    connection
        .execute_batch(if read_only {
            "BEGIN DEFERRED"
        } else {
            "BEGIN IMMEDIATE"
        })
        .map_err(write_err)?;
    let records = matches!(operation, StorageOperation::AppendHistory { .. });
    let outcome = database_operation(connection, operation).and_then(|value| {
        Ok((
            value,
            if records {
                Some(pages::record_watermarks(connection)?)
            } else {
                None
            },
        ))
    });
    let (value, committed) =
        finish_transaction(connection, &storage.database.shared.retired, outcome)?;
    if let Some(committed) = committed {
        publish_record_changes(&storage.database.shared, committed);
    }
    Ok(value)
}
fn range(
    selection: MessageSelection,
    len: usize,
    write: bool,
) -> Result<(usize, usize), StorageError> {
    let invalid = || err(K::InvalidRange, "message selection outside array");
    let len = i64::try_from(len).map_err(|_| invalid())?;
    let endpoint = |n: i64| {
        if n < 0 {
            len.checked_add(1).and_then(|l| l.checked_add(n))
        } else {
            Some(n)
        }
    };
    let (start, end) = match selection {
        MessageSelection::All => (0, len),
        MessageSelection::Index(0) if len == 0 && !write => (0, 0),
        MessageSelection::Index(n) => {
            let end = endpoint(n).ok_or_else(invalid)?;
            if write {
                (end, end)
            } else if n < 0 {
                (end.checked_sub(1).ok_or_else(invalid)?, end)
            } else {
                (end, end.checked_add(1).ok_or_else(invalid)?)
            }
        }
        MessageSelection::Range(a, b) => {
            if (a < 0) != (b < 0) {
                return Err(invalid());
            }
            (
                endpoint(a).ok_or_else(invalid)?,
                endpoint(b).ok_or_else(invalid)?,
            )
        }
    };
    if start < 0 || start > end || end > len {
        return Err(invalid());
    }
    Ok((start as usize, end as usize))
}
fn database_operation(
    db: &Connection,
    operation: StorageOperation,
) -> Result<StorageValue, StorageError> {
    match operation {
        StorageOperation::AppendHistory { records } => {
            for record in records {
                if record.kind != "mcl" {
                    return Err(err(K::InvalidRecord, "expected MCL audit record"));
                }
                validate_payload(&record.payload)?;
                if record
                    .source
                    .as_deref()
                    .is_none_or(|source| source.is_empty() || source.chars().any(char::is_control))
                {
                    return Err(err(
                        K::InvalidRecord,
                        "MCL source must be nonempty and contain no control characters",
                    ));
                }
                if record.created_at_ms.is_some_and(|t| t > i64::MAX as u64) {
                    return Err(err(K::InvalidRecord, "timestamp outside SQLite range"));
                }
                let timestamp = record.created_at_ms.unwrap_or(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_err(write_err)?
                        .as_millis()
                        .try_into()
                        .map_err(write_err)?,
                );
                let timestamp = i64::try_from(timestamp).map_err(|e| err(K::InvalidRecord, e))?;
                let changed = db.execute(
                    "INSERT INTO mcl_records(sequence,turn,source,content,payload,created_at_ms)
                     VALUES((SELECT coalesce(max(sequence),0)+1 FROM mcl_records),?1,?2,?3,?4,?5)",
                    params![record.turn, record.source, record.content,
                        serde_json::to_string(&record.payload).map_err(write_err)?, timestamp],
                ).map_err(write_err)?;
                if changed != 1 {
                    return Err(write_err("MCL audit record was not inserted"));
                }
            }
            Ok(StorageValue::Unit)
        }
        StorageOperation::ReadMclRecords => {
            let mut query = db.prepare(
                "SELECT sequence,source,turn,content,payload,created_at_ms FROM mcl_records ORDER BY sequence",
            ).map_err(read_err)?;
            let mut rows = query.query([]).map_err(read_err)?;
            let mut records = Vec::new();
            while let Some(row) = rows.next().map_err(read_err)? {
                records.push(mcl_record(row)?);
            }
            Ok(StorageValue::HistoryEntries(records))
        }
        _ => Err(err(K::InvalidRequest, "not a database operation")),
    }
}

fn validate_payload(payload: &serde_json::Value) -> Result<(), StorageError> {
    if payload
        .get("text")
        .is_some_and(serde_json::Value::is_string)
    {
        Ok(())
    } else {
        Err(err(K::InvalidRecord, "invalid MCL audit payload"))
    }
}

fn mcl_record(row: &rusqlite::Row<'_>) -> Result<StoredHistoryRecord, StorageError> {
    let text: String = row.get(4).map_err(schema_err)?;
    let payload = serde_json::from_str(&text).map_err(schema_err)?;
    validate_payload(&payload).map_err(schema_err)?;
    Ok(StoredHistoryRecord {
        sequence: row.get(0).map_err(schema_err)?,
        record: HistoryRecord {
            source: Some(row.get(1).map_err(schema_err)?),
            turn: row.get(2).map_err(schema_err)?,
            kind: "mcl".into(),
            content: row.get(3).map_err(schema_err)?,
            payload,
            created_at_ms: Some(row.get(5).map_err(schema_err)?),
        },
    })
}

fn invalid_config() -> StorageError {
    err(K::ConfigInvalid, "invalid TOML configuration")
}
fn config_revision(text: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
fn parse_config(text: &str) -> Result<toml::Table, StorageError> {
    toml::from_str(text).map_err(|error| {
        // The parser's Display includes the source line, which may contain credentials.
        let Some(prefix) = error.span().and_then(|span| text.get(..span.start)) else {
            return invalid_config();
        };
        let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
        let column = prefix
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count()
            + 1;
        err(
            K::ConfigInvalid,
            format!("invalid TOML at line {line}, column {column}"),
        )
    })
}
fn read_config(path: &Path) -> Result<toml::Table, StorageError> {
    parse_config(&fs::read_to_string(path).map_err(read_err)?)
}
fn config_operation(
    path: &Path,
    operation: StorageOperation,
) -> Result<StorageValue, StorageError> {
    let text = fs::read_to_string(path).map_err(read_err)?;
    let (key, value) = match operation {
        StorageOperation::ReadConfig => return parse_config(&text).map(StorageValue::Config),
        StorageOperation::ReadConfigText => {
            return Ok(StorageValue::ConfigText {
                revision: config_revision(&text),
                content: text,
            });
        }
        StorageOperation::UpdateConfig { content, revision } => {
            if content.len() > 1024 * 1024 {
                return Err(err(K::ConfigInvalid, "configuration exceeds 1 MiB"));
            }
            if revision != config_revision(&text) {
                return Err(err(K::ConfigConflict, "configuration revision mismatch"));
            }
            parse_config(&content)?;
            atomic_write(path, content.as_bytes(), true)?;
            return Ok(StorageValue::Unit);
        }
        StorageOperation::SetConfig { path, value } => (path, Some(value)),
        StorageOperation::DeleteConfig { path } => (path, None),
        _ => return Err(err(K::InvalidRequest, "not a settings operation")),
    };
    let Some(serialized) = edit_config(&text, &key, value)? else {
        return Ok(StorageValue::Unit);
    };
    parse_config(&serialized)?;
    atomic_write(path, serialized.as_bytes(), true)?;
    Ok(StorageValue::Unit)
}

fn edit_config(
    text: &str,
    key: &str,
    value: Option<toml::Value>,
) -> Result<Option<String>, StorageError> {
    use serde::Serialize;
    use toml_edit::{Item, TableLike};

    let doc = toml_edit::ImDocument::parse(text).map_err(|_| invalid_config())?;
    let parts: Vec<_> = key.split('.').collect();
    if parts
        .iter()
        .any(|s| s.is_empty() || s.trim() != *s || s.contains(['[', ']']))
    {
        return Err(err(K::ConfigPathInvalid, key));
    }
    let value = value
        .map(|v| v.serialize(toml_edit::ser::ValueSerializer::new()))
        .transpose()
        .map_err(|_| invalid_config())?;
    // Replace just the value span, retaining even mixed line endings and dotted key order.
    let (&last, parents) = parts.split_last().expect("split always yields a key");
    let parent = parents
        .iter()
        .try_fold(doc.as_item(), |item, key| item.get(*key));
    if let Some(parent) = parent {
        if let Some(span) = parent
            .get(last)
            .and_then(Item::as_value)
            .and_then(|v| v.span())
        {
            let mut result = text.to_owned();
            if let Some(value) = &value {
                result.replace_range(span, &value.to_string());
                return Ok(Some(result));
            }
            // Delete a standalone assignment, not the preceding comment block.
            if parent.is_table() {
                let start = text[..span.start].rfind('\n').map_or(0, |i| i + 1);
                let start = start.max(if text.starts_with('\u{feff}') { 3 } else { 0 });
                let end = text[span.end..]
                    .find('\n')
                    .map_or(text.len(), |i| span.end + i + 1);
                result.replace_range(start..end, "");
                return Ok(Some(result));
            }
        }
    }
    let mut doc = doc.into_mut();
    let mut current: &mut dyn TableLike = doc.as_table_mut();
    for part in parents {
        if !current.contains_key(*part) {
            if value.is_none() {
                return Ok(None);
            }
            current.insert(part, toml_edit::table());
        }
        current = current
            .get_mut(*part)
            .and_then(Item::as_table_like_mut)
            .ok_or_else(|| err(K::ConfigTypeMismatch, *part))?;
    }
    if let Some(value) = value {
        current.insert(last, Item::Value(value));
    } else if current.remove(last).is_none() {
        return Ok(None);
    }
    let mut result = doc.to_string();
    if text.starts_with('\u{feff}') {
        result.insert(0, '\u{feff}');
    }
    if !text.ends_with('\n') && result.ends_with('\n') {
        result.pop();
    }
    if text.contains("\r\n") {
        result = result.replace('\n', "\r\n");
    }
    Ok(Some(result))
}
fn atomic_write(path: &Path, bytes: &[u8], replace: bool) -> Result<(), StorageError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut attempts = 0;
    let (temp, mut file) = loop {
        let temp = parent(path).join(format!(
            ".storage-{}-{}-{}.tmp",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(write_err)?
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && attempts < 10 => {
                attempts += 1;
            }
            Err(e) => return Err(write_err(e)),
        }
    };
    let outcome = (|| {
        file.write_all(bytes).map_err(write_err)?;
        file.sync_all().map_err(write_err)?;
        drop(file);
        if replace {
            fs::rename(&temp, path).map_err(write_err)?;
        } else {
            match fs::hard_link(&temp, path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(write_err(e)),
            }
            fs::remove_file(&temp).map_err(|e| err(K::CleanupFailed, e))?;
        }
        File::open(parent(path))
            .and_then(|f| f.sync_all())
            .map_err(|e| err(K::CommitUnknown, e))?;
        Ok(())
    })();
    if temp.exists() {
        fs::remove_file(&temp)
            .map_err(|e| err(K::CleanupFailed, format!("temporary cleanup failed: {e}")))?;
    }
    outcome
}

pub fn subscribe_usage(storage: &AgentStorage) -> tokio::sync::watch::Receiver<AgentTokenUsage> {
    storage.database.shared.usage.subscribe()
}

pub fn token_usage(storage: &AgentStorage) -> AgentTokenUsage {
    *storage.database.shared.usage.borrow()
}

fn publish_usage(database: &types::DatabaseState, committed: AgentTokenUsage) {
    if *database.usage.borrow() != committed {
        database.usage.send_replace(committed);
    }
}

pub fn subscribe_record_changes(storage: &AgentStorage) -> RecordChanges {
    storage.database.shared.record_changes.subscribe()
}
fn publish_record_changes(database: &types::DatabaseState, committed: RecordWatermarks) {
    database.record_changes.send_if_modified(|current| {
        if *current == committed {
            false
        } else {
            *current = committed;
            true
        }
    });
}

#[cfg(test)]
mod close_tests;
