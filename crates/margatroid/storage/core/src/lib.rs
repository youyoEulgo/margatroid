mod pages;
pub use pages::{read_agent_log_page, read_record_watermarks};
mod blocks;
mod config;
mod version;
pub use version::{inspect_storage, upgrade_storage, StorageVersion};
mod logs;
mod messages;
mod page_store;
pub use page_store::{save_with_usage, PageRef, PageStore};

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

use rusqlite::{params, Connection};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock, Weak,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use StorageErrorKind as K;

pub const SCHEMA_VERSION: i64 = 12;
const AGENT_CONFIG: &str = "CREATE TABLE agent_config(id INTEGER PRIMARY KEY CHECK(id=1),patch TEXT NOT NULL CHECK(json_valid(patch) AND json_type(patch)='object'));INSERT INTO agent_config VALUES(1,'{}');";
// Recognize only the exact predecessor schema during migration.
const AGENT_DATA: &str = "CREATE TABLE agent_data(
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL CHECK(json_valid(value)),
    visibility TEXT NOT NULL DEFAULT 'private' CHECK(visibility IN ('private','workspace'))
);";
const AGENT_SESSION: &str = "CREATE TABLE agent_session(id INTEGER PRIMARY KEY CHECK(id=1),identity TEXT NOT NULL CHECK(typeof(identity)='text' AND length(identity)>0),extension TEXT CHECK(extension IS NULL OR typeof(extension)='text'));";
const AGENT_LOGS: &str = "CREATE TABLE agent_logs(sequence INTEGER PRIMARY KEY CHECK(sequence>0),created_at_ms INTEGER NOT NULL CHECK(typeof(created_at_ms)='integer' AND created_at_ms>=0),level TEXT NOT NULL CHECK(typeof(level)='text' AND level IN ('debug','info','warn','error')),source TEXT NOT NULL CHECK(typeof(source)='text' AND source IN ('driver','tool','host')),stage TEXT NOT NULL CHECK(typeof(stage)='text'),message TEXT NOT NULL CHECK(typeof(message)='text'),details_json TEXT CHECK(details_json IS NULL OR (typeof(details_json)='text' AND json_valid(details_json) AND json_type(details_json)='object')),context_json TEXT CHECK(context_json IS NULL OR (typeof(context_json)='text' AND json_valid(context_json) AND json_type(context_json)='object')),origin TEXT CHECK(origin IS NULL OR typeof(origin)='text'),raw_error TEXT CHECK(raw_error IS NULL OR typeof(raw_error)='text'),traceback TEXT CHECK(traceback IS NULL OR typeof(traceback)='text'));";
const AGENT_USAGE: &str = "CREATE TABLE agent_usage(id INTEGER PRIMARY KEY CHECK(id=1),totals TEXT NOT NULL CHECK(json_valid(totals) AND json_type(totals)='object'));";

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
    if path.try_exists().map_err(read_err)? {
        fs::canonicalize(path).map_err(read_err)
    } else {
        fs::create_dir_all(parent(path)).map_err(write_err)?;
        Ok(fs::canonicalize(parent(path)).map_err(read_err)?.join(
            path.file_name()
                .ok_or_else(|| err(K::InvalidRequest, "path has no filename"))?,
        ))
    }
}

type PathRegistry<T> = OnceLock<Mutex<HashMap<PathBuf, Weak<T>>>>;
static DATABASES: PathRegistry<types::OpenSlot> = OnceLock::new();

// Only lookup and allocation happen under the registry lock. In particular,
// neither waiting for a path nor any filesystem/SQLite work holds this lock.
fn path_slot<T: Default>(registry: &PathRegistry<T>, path: &Path) -> Result<Arc<T>, StorageError> {
    let mut entries = registry
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| err(K::Closed, "path registry poisoned"))?;
    if let Some(slot) = entries.get(path).and_then(Weak::upgrade) {
        return Ok(slot);
    }
    entries.retain(|_, weak| weak.strong_count() != 0);
    let slot = Arc::new(T::default());
    entries.insert(path.to_owned(), Arc::downgrade(&slot));
    Ok(slot)
}

pub fn open_storage(
    database_path: &Path,
    settings_path: &Path,
    default_settings: &str,
) -> Result<AgentStorage, StorageError> {
    let db_path = absolute(database_path)?;
    let slot = path_slot(&DATABASES, &db_path)?;
    let mut current = slot
        .lock()
        .map_err(|_| err(K::Closed, "database open lock poisoned"))?;
    let existing = match current.upgrade() {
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
                    return Err(schema_err(format!(
                        "expected schema version {SCHEMA_VERSION}"
                    )));
                }
                session_state(db)?;
                load_usage(db)?;
                drop(guard);
                Some(shared)
            }
        }
        None => None,
    };
    // Check closed files without opening SQLite read/write: even journal
    // recovery or creating the settings parent must wait until admission.
    let new_db = existing.is_none() && !db_path.try_exists().map_err(read_err)?;
    if existing.is_none() && !new_db {
        version::check_current(&blocks::immutable(&db_path)?)?;
    }
    let settings_path = absolute(settings_path)?;
    if db_path == settings_path {
        return Err(err(
            K::InvalidRequest,
            "database and settings paths must differ",
        ));
    }
    let defaults = Arc::new(config::parse(default_settings)?);
    let shared = if let Some(shared) = existing {
        shared
    } else {
        if new_db {
            // Claim the absent name exclusively. Never initialize a file that
            // appeared after preflight, even if it is still zero bytes long.
            blocks::sidecars(&db_path, false)?;
            fs::File::create_new(&db_path).map_err(write_err)?;
        }
        let connection = Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(write_err)?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(write_err)?;
        connection
            .execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(write_err)?;
        let usage = initialize(&connection, new_db)?;
        let block_root = parent(&db_path).join("snapshots");
        let pages = blocks::initialize(&connection, &block_root, &db_path, new_db)?;
        let (record_changes, _) =
            tokio::sync::watch::channel(pages::record_watermarks(&connection)?);
        let shared = Arc::new(types::DatabaseState {
            _slot: slot.clone(),
            usage: tokio::sync::watch::channel(usage).0,
            record_changes,
            block_root,
            pages: Mutex::new(Some(pages)),
            connection: Mutex::new(Some(connection)),
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
        });
        *current = Arc::downgrade(&shared);
        shared
    };
    let database = StorageDatabase { shared };
    drop(current);
    let storage = AgentStorage {
        database,
        settings_path,
        defaults,
    };
    execute_storage(&storage, StorageOperation::ReadConfig)?;
    Ok(storage)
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

fn management_ddl(config_schema: &str) -> String {
    format!(
        "{AGENT_LOGS}{AGENT_SESSION}{AGENT_USAGE}{config_schema}{}{}",
        page_store::POOL,
        blocks::SCHEMA
    )
}

/// Check a stopped or privately unpacked Agent without initialization or recovery.
/// The caller must keep the directory stable throughout validation.
pub fn validate_package_storage(dir: &Path) -> Result<(), String> {
    check_package(dir).map_err(|e| e.to_string())
}

fn check_package(dir: &Path) -> Result<(), StorageError> {
    let db = blocks::package_connection(&dir.join("state.sqlite"), SCHEMA_VERSION)?;
    check_contents(&db, &dir.join("snapshots"))
}

fn check_contents(db: &Connection, snapshots: &Path) -> Result<(), StorageError> {
    if version::describe(db)?.version == SCHEMA_VERSION {
        config::read_patch(db)?;
    }
    session_state(db)?;
    load_usage(db)?;
    // The pool also retains pages no longer referenced by any Block.
    let mut pages = db
        .prepare("SELECT role,content,data,tool_call,payload,created_at_ms FROM pages")
        .map_err(schema_err)?;
    for row in pages
        .query_map([], messages::from_row)
        .map_err(schema_err)?
    {
        messages::join(row.map_err(schema_err)?)?;
    }
    blocks::validate_package_snapshots(db, snapshots)
}

fn initialize(db: &Connection, new_db: bool) -> Result<AgentTokenUsage, StorageError> {
    db.execute_batch("BEGIN IMMEDIATE").map_err(write_err)?;
    let outcome = (|| {
        if new_db {
            if schema_version(db)? != 0 || !schema(db)?.is_empty() {
                return Err(schema_err(
                    "new database was modified before initialization",
                ));
            }
            let ddl = management_ddl(AGENT_CONFIG);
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
        } else {
            version::check_current(db)?;
        }
        session_state(db)?;
        load_usage(db)
    })();
    finish_transaction(db, &AtomicBool::new(false), outcome)
}

fn config_transaction<T>(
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
    let committed = finish_transaction(db, &state.retired, update_usage(db, usage))?;
    publish_usage(state, committed);
    Ok(())
}

fn update_usage(
    db: &Connection,
    usage: &margatroid_message::TokenUsage,
) -> Result<AgentTokenUsage, StorageError> {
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
    let write = !matches!(
        operation,
        StorageOperation::ReadConfig | StorageOperation::ReadConfigText
    );
    config_transaction(storage, write, |db| {
        config::execute(db, &storage.defaults, operation)
    })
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

#[cfg(test)]
mod package_tests {
    use super::*;

    fn package() -> tempfile::TempDir {
        let dir = tempfile::Builder::new()
            .prefix(if cfg!(windows) {
                "agent %3f #"
            } else {
                "agent %3f? #"
            })
            .tempdir_in(std::env::temp_dir().canonicalize().unwrap())
            .unwrap();
        let root = dir.path();
        let s = open_storage(&root.join("state.sqlite"), &root.join("setting.toml"), "").unwrap();
        with_pages(&s, |pages| {
            pages.create_block("a")?;
            let messages = serde_json::from_str(r#"[{"type":"user","content":"hello"}]"#).unwrap();
            let refs = pages.save(&messages)?;
            pages.append("a", &refs)
        })
        .unwrap();
        snapshot_block(&s, Some("初版")).unwrap();
        restore_block(&s, 1).unwrap();
        close_storage(&s).unwrap();
        assert!(!root.join("setting.toml").exists());
        dir
    }

    #[test]
    fn closed_package_only_reads_catalogued_storage() {
        let dir = package();
        let root = dir.path();
        let state = root.join("state.sqlite");
        let snapshots = root.join("snapshots");
        let timeline = snapshots.join("@.sqlite");
        let before = fs::read(&state).unwrap();
        fs::write(root.join("state.sqlite-journal"), b"unrelated").unwrap();
        validate_package_storage(root).unwrap();
        assert_eq!(before, fs::read(&state).unwrap());
        assert_eq!(fs::read_dir(root).unwrap().count(), 3);
        let extra = snapshots.join("extra.sqlite");
        fs::copy(&timeline, &extra).unwrap();
        assert!(validate_package_storage(root).is_err());
        fs::remove_file(extra).unwrap();
        fs::remove_file(&timeline).unwrap();
        assert!(validate_package_storage(root).is_err());
        assert!(!timeline.exists());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("初版.sqlite", timeline).unwrap();
            assert!(validate_package_storage(root).is_err());
        }
    }

    #[test]
    fn rejects_incomplete_or_corrupt_storage_without_recovery() {
        for (file, sql) in [
            ("state.sqlite", "PRAGMA user_version=10"),
            ("state.sqlite", "DROP TABLE agent_logs"),
            (
                "state.sqlite",
                "INSERT INTO snapshot_intent VALUES(1,3,'next',NULL)",
            ),
            (
                "state.sqlite",
                "UPDATE block_snapshots SET upstream_id=NULL WHERE snapshot_id=0",
            ),
            (
                "snapshots/@.sqlite",
                "UPDATE page_pool SET identity=randomblob(16)",
            ),
            ("snapshots/初版.sqlite", "UPDATE block_1 SET page_id=42"),
        ] {
            let dir = package();
            let path = dir.path().join(file);
            Connection::open(&path).unwrap().execute_batch(sql).unwrap();
            let before = fs::read(&path).unwrap();
            assert!(validate_package_storage(dir.path()).is_err(), "{sql}");
            assert_eq!(before, fs::read(&path).unwrap());
        }
        let dir = package();
        fs::write(dir.path().join("snapshots/@.sqlite"), b"not sqlite").unwrap();
        assert!(validate_package_storage(dir.path()).is_err());
    }
}
