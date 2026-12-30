//! Immutable message data and a separately snapshot-able index. No file discovery,
//! schema upgrade or lifecycle policy: the owner supplies both connections.
use super::*;
use margatroid_message::MessageSequence;
use rusqlite::{
    backup::{Backup, StepResult},
    OptionalExtension,
};
use serde_json::Value;
use std::cell::RefCell;
use std::io::Write;

pub(crate) const POOL: &str = "CREATE TABLE page_pool(id INTEGER PRIMARY KEY CHECK(id=1),identity BLOB NOT NULL CHECK(length(identity)=16));
CREATE TABLE pages(page_id INTEGER PRIMARY KEY CHECK(page_id>0),role TEXT NOT NULL CHECK(role IN ('system','user','assistant','tool_call')),content TEXT NOT NULL,data TEXT,tool_call TEXT,payload TEXT NOT NULL CHECK(json_valid(payload) AND json_type(payload)='object'), created_at_ms INTEGER CHECK(created_at_ms IS NULL OR (typeof(created_at_ms)='integer' AND created_at_ms>=0)));
CREATE TRIGGER immutable_update BEFORE UPDATE ON pages BEGIN SELECT RAISE(ABORT,'immutable page'); END;
CREATE TRIGGER immutable_delete BEFORE DELETE ON pages BEGIN SELECT RAISE(ABORT,'immutable page'); END;";
const INDEX: &str = "CREATE TABLE page_pool(id INTEGER PRIMARY KEY CHECK(id=1),identity BLOB NOT NULL CHECK(length(identity)=16));
CREATE TABLE blocks(inode INTEGER PRIMARY KEY CHECK(inode>0),name TEXT NOT NULL UNIQUE);";

fn block_sql(inode: i64) -> String {
    format!(
        "CREATE TABLE block_{inode}(position INTEGER PRIMARY KEY,page_id INTEGER NOT NULL CHECK(page_id>0));"
    )
}

/// Deliberately not serializable: callers cannot construct pointers from wire data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRef {
    pool: [u8; 16],
    id: i64,
}

pub struct PageStore {
    pool: Connection,
    index: Connection,
    identity: [u8; 16],
    retired: AtomicBool,
    block_tx: RefCell<BlockTransaction>,
}

enum BlockTransaction {
    Idle,
    Active,
    Failed(StorageError),
}

/// Commit inference accounting and its immutable pages on the same pool connection.
/// A rejected page never cancels billable usage. Never retry an ambiguous commit.
pub fn save_with_usage(
    storage: &AgentStorage,
    messages: &MessageSequence,
    usage: &margatroid_message::TokenUsage,
) -> Result<MessageSequence<PageRef>, StorageError> {
    with_pages(storage, |pages| {
        let validation = PageStore::validate_batch(messages);
        let mut updated = false;
        let saved = pages.write(&pages.pool, || {
            let total = update_usage(&pages.pool, usage)?;
            updated = true;
            // Invalid messages are not inserted, but their usage must commit.
            let result = match validation {
                Ok(()) => Ok(pages.insert_typed(messages)?),
                Err(error) => Err(error),
            };
            Ok((total, result))
        });
        match saved {
            Ok((total, result)) => {
                publish_usage(&storage.database.shared, total);
                result
            }
            Err(error) => {
                // The page insert or COMMIT failed after the counter update. Only
                // a confirmed rollback permits a fresh accounting-only transaction.
                if updated && !pages.is_retired() && pages.pool.is_autocommit() {
                    let total = pages.write(&pages.pool, || update_usage(&pages.pool, usage))?;
                    publish_usage(&storage.database.shared, total);
                }
                Err(error)
            }
        }
    })
}

const READ_LIMIT: usize = 64 * 1024 * 1024;

struct CountBytes<W> {
    writer: W,
    bytes: usize,
}

impl<W: Write> Write for CountBytes<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.writer.write(buf)?;
        self.bytes = self.bytes.saturating_add(n);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}

fn charge(remaining: &mut usize, bytes: usize) -> Result<(), StorageError> {
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or_else(|| err(K::InvalidRange, "page read exceeds 64 MiB"))?;
    Ok(())
}

fn read_page(
    read: &mut rusqlite::Statement<'_>,
    page: &PageRef,
    writer: impl Write,
) -> Result<(Value, usize), StorageError> {
    let row = read
        .query_row([page.id], messages::from_row)
        .map_err(read_err)?;
    let value = messages::join(row)?;
    let mut counter = CountBytes { writer, bytes: 0 };
    serde_json::to_writer(&mut counter, &value).map_err(read_err)?;
    Ok((value, counter.bytes))
}

fn pool_identity(db: &Connection) -> Result<[u8; 16], StorageError> {
    db.query_row("SELECT identity FROM page_pool WHERE id=1", [], |row| {
        row.get(0)
    })
    .map_err(schema_err)
}

impl PageStore {
    /// Initialize only brand-new databases. Never interpret an Agent database as an empty pool.
    pub fn create(pool: Connection, index: Connection) -> Result<Self, StorageError> {
        for db in [&pool, &index] {
            if !db.is_autocommit() || !schema(db)?.is_empty() {
                return Err(schema_err("expected an empty database"));
            }
        }
        pool.execute_batch(&format!(
            "BEGIN IMMEDIATE;{POOL}INSERT INTO page_pool VALUES(1,randomblob(16));COMMIT;"
        ))
        .map_err(write_err)?;
        Self::init_index(&pool, &index)?;
        Self::open(pool, index)
    }

    pub(crate) fn init_index(pool: &Connection, index: &Connection) -> Result<(), StorageError> {
        let id = pool_identity(pool)?;
        index
            .execute_batch(&format!("BEGIN IMMEDIATE;{INDEX}"))
            .map_err(write_err)?;
        index
            .execute("INSERT INTO page_pool VALUES(1,?1)", [id])
            .map_err(write_err)?;
        index.execute_batch("COMMIT").map_err(write_err)?;
        Ok(())
    }

    pub fn open(pool: Connection, index: Connection) -> Result<Self, StorageError> {
        let actual = schema(&pool)?;
        if !pool.is_autocommit()
            || !index.is_autocommit()
            || expected(POOL)?
                .iter()
                .any(|(key, sql)| actual.get(key) != Some(sql))
        {
            return Err(schema_err("invalid page database"));
        }
        let identity = pool_identity(&pool)?;
        Self::validate_index(&pool, &index)?;
        Ok(Self {
            pool,
            index,
            identity,
            retired: AtomicBool::new(false),
            block_tx: RefCell::new(BlockTransaction::Idle),
        })
    }

    pub(crate) fn validate_index(
        pool: &Connection,
        index: &Connection,
    ) -> Result<(), StorageError> {
        if pool_identity(index)? != pool_identity(pool)? {
            return Err(schema_err("snapshot belongs to another page pool"));
        }
        let mut ddl = INDEX.to_owned();
        let mut inodes = Vec::new();
        let mut blocks = index
            .prepare("SELECT inode,name FROM blocks")
            .map_err(schema_err)?;
        let entries = blocks
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(schema_err)?;
        for entry in entries {
            let (inode, name) = entry.map_err(schema_err)?;
            blocks::valid_name(&name).map_err(schema_err)?;
            if inode <= 0 {
                return Err(schema_err("invalid inode"));
            }
            inodes.push(inode);
            ddl.push_str(&block_sql(inode));
        }
        drop(blocks);
        if schema(index)? != expected(&ddl)? {
            return Err(schema_err("invalid pointer database"));
        }
        // IDs are contiguous: the pool only inserts automatically numbered rows.
        let (count, last): (i64, i64) = pool
            .query_row(
                "SELECT (SELECT count(*) FROM pages),coalesce((SELECT max(page_id) FROM pages),0)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(schema_err)?;
        if count != last {
            return Err(schema_err("missing data page"));
        }
        for inode in inodes {
            let invalid: bool = index.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM block_{inode} WHERE page_id NOT BETWEEN 1 AND ?1 OR typeof(page_id)!='integer')"),
                [last], |r|r.get(0)).map_err(schema_err)?;
            if invalid {
                return Err(schema_err("dangling page reference"));
            }
        }
        Ok(())
    }

    pub(crate) fn close(self) -> Result<(), StorageError> {
        let index = self.index.close();
        let pool = self.pool.close();
        index.and(pool).map_err(|(_, e)| err(K::CloseFailed, e))
    }

    pub(crate) fn is_retired(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    fn check(&self) -> Result<(), StorageError> {
        if self.retired.load(Ordering::Acquire) {
            return Err(err(K::Closed, "store retired"));
        }
        Ok(())
    }

    fn check_refs(&self, refs: &MessageSequence<PageRef>) -> Result<(), StorageError> {
        self.check()?;
        if !refs.is_materialized() || refs.items().iter().any(|page| page.pool != self.identity) {
            return Err(err(K::InvalidRequest, "foreign page reference"));
        }
        Ok(())
    }

    fn write<T>(
        &self,
        db: &Connection,
        op: impl FnOnce() -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        self.check()?;
        db.execute_batch("BEGIN IMMEDIATE").map_err(write_err)?;
        let result = finish_transaction(db, &self.retired, op());
        if matches!(&result, Err(e) if e.kind == K::CommitUnknown) {
            self.retired.store(true, Ordering::Release);
        }
        result
    }

    fn validate_batch(messages: &MessageSequence) -> Result<(), StorageError> {
        if !messages.is_materialized() {
            return Err(err(K::InvalidRequest, "cannot save deferred messages"));
        }
        // Reject the entire typed batch before opening the write transaction.
        for item in messages.items() {
            item.validate_for_page()
                .map_err(|e| err(K::InvalidRecord, e))?;
        }
        Ok(())
    }

    /// Publish IDs only after the entire page batch has committed.
    pub fn save(
        &self,
        messages: &MessageSequence,
    ) -> Result<MessageSequence<PageRef>, StorageError> {
        Self::validate_batch(messages)?;
        self.write(&self.pool, || self.insert_typed(messages))
    }

    fn insert_typed(
        &self,
        messages: &MessageSequence,
    ) -> Result<MessageSequence<PageRef>, StorageError> {
        self.insert_batch(
            messages
                .items()
                .iter()
                .map(|item| messages::split_typed(item)),
        )
    }

    pub(crate) fn save_values(
        &self,
        values: Vec<serde_json::Value>,
    ) -> Result<MessageSequence<PageRef>, StorageError> {
        self.write(&self.pool, || {
            self.insert_batch(values.into_iter().map(messages::split))
        })
    }

    fn insert_batch(
        &self,
        messages: impl ExactSizeIterator<Item = Result<messages::MessageRow, StorageError>>,
    ) -> Result<MessageSequence<PageRef>, StorageError> {
        // Time belongs to the immutable page, not the incoming message.
        // A replacement uses this same path; moving a reference never does.
        let now = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(write_err)?
                .as_millis(),
        )
        .map_err(write_err)?;
        let mut insert = self
            .pool
            .prepare(
                "INSERT INTO pages(role,content,data,tool_call,payload,created_at_ms) VALUES(?1,?2,?3,?4,?5,?6)",
            )
            .map_err(write_err)?;
        let mut refs = Vec::with_capacity(messages.len());
        for item in messages {
            let row = item?;
            let id = insert
                .insert(params![
                    row.role,
                    row.content,
                    row.data,
                    row.tool_call,
                    row.payload,
                    now
                ])
                .map_err(write_err)?;
            refs.push(PageRef {
                pool: self.identity,
                id,
            });
        }
        Ok(MessageSequence::from_items(refs))
    }

    /// Resolve each distinct ID once per call; the store retains no materialized data.
    pub fn materialize(
        &self,
        refs: &MessageSequence<PageRef>,
    ) -> Result<MessageSequence, StorageError> {
        self.resolve(refs, |value| {
            messages::decode(value).map(Arc::new).map_err(schema_err)
        })
        .map(MessageSequence::from_items)
    }

    pub(crate) fn values(
        &self,
        refs: &MessageSequence<PageRef>,
    ) -> Result<Vec<serde_json::Value>, StorageError> {
        self.resolve(refs, Ok)
    }

    // The caller supplies one bounded load or one synchronous storage read.
    // Release the cached statement before finishing our transaction. An outer
    // transaction, if present, belongs to its caller and must not be ended here.
    fn with_reader<T>(
        &self,
        refs: &MessageSequence<PageRef>,
        operation: impl FnOnce(&mut rusqlite::Statement<'_>) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        self.check_refs(refs)?;
        let owned = self.pool.is_autocommit() && refs.len() > 1;
        if owned {
            self.pool
                .execute_batch("BEGIN DEFERRED")
                .map_err(read_err)?;
        }
        let result = self.pool.prepare_cached("SELECT role,content,data,tool_call,payload,created_at_ms FROM pages WHERE page_id=?1")
            .map_err(read_err).and_then(|mut statement| operation(&mut statement));
        if owned {
            finish_transaction(&self.pool, &self.retired, result)
        } else {
            result
        }
    }

    // Keep only indices in the cache. Owned JSON needs a copy only for repeats.
    fn resolve<T: Clone>(
        &self,
        refs: &MessageSequence<PageRef>,
        decode: impl Fn(Value) -> Result<T, StorageError>,
    ) -> Result<Vec<T>, StorageError> {
        self.with_reader(refs, |read| {
            let mut cache = HashMap::<i64, (usize, usize)>::new();
            let mut remaining = READ_LIMIT;
            let mut items = Vec::<T>::with_capacity(refs.len().min(1024));
            for page in refs.items() {
                if let Some(&(index, bytes)) = cache.get(&page.id) {
                    charge(&mut remaining, bytes)?;
                    items.push(items[index].clone());
                } else {
                    let (value, bytes) = read_page(read, page, std::io::sink())?;
                    let item = decode(value)?;
                    charge(&mut remaining, bytes)?;
                    cache.insert(page.id, (items.len(), bytes));
                    items.push(item);
                }
            }
            Ok(items)
        })
    }

    // Exactly serde_json's compact array framing. Separators are hashed but
    // do not count against the per-message read budget.
    pub(crate) fn write_array(
        &self,
        refs: &MessageSequence<PageRef>,
        mut writer: impl Write,
    ) -> Result<(), StorageError> {
        self.with_reader(refs, |read| {
            let mut remaining = READ_LIMIT;
            writer.write_all(b"[").map_err(read_err)?;
            for (i, page) in refs.items().iter().enumerate() {
                if i != 0 {
                    writer.write_all(b",").map_err(read_err)?;
                }
                let (_, bytes) = read_page(read, page, &mut writer)?;
                charge(&mut remaining, bytes)?;
            }
            writer.write_all(b"]").map_err(read_err)
        })
    }

    fn inode(&self, name: &str) -> Result<i64, StorageError> {
        self.check()?;
        blocks::valid_name(name)?;
        self.index
            .query_row("SELECT inode FROM blocks WHERE name=?1", [name], |r| {
                r.get(0)
            })
            .optional()
            .map_err(read_err)?
            .ok_or_else(|| err(K::BlockMissing, name))
    }

    /// Compare only across a successful operation on this connection, under the storage gate.
    pub fn index_changes(&self) -> Result<u64, StorageError> {
        self.index
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .map_err(read_err)
    }

    /// Run block operations in one index write transaction. Reads see earlier writes.
    /// A closure error, failed block mutation or nested transaction aborts the batch,
    /// even if the caller catches a mutation error. Page saves commit independently.
    pub fn block_transaction<T>(
        &self,
        op: impl FnOnce(&Self) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        if !matches!(*self.block_tx.borrow(), BlockTransaction::Idle) {
            let error = err(K::InvalidRequest, "nested block transaction");
            self.block_tx
                .replace(BlockTransaction::Failed(error.clone()));
            return Err(error);
        }
        self.write(&self.index, || {
            self.block_tx.replace(BlockTransaction::Active);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| op(self)));
            let state = self.block_tx.replace(BlockTransaction::Idle);
            match outcome {
                Ok(result) => result.and_then(|value| match state {
                    BlockTransaction::Failed(error) => Err(error),
                    _ => Ok(value),
                }),
                Err(panic) => {
                    let _ = finish_transaction::<()>(
                        &self.index,
                        &self.retired,
                        Err(write_err("block transaction panicked")),
                    );
                    std::panic::resume_unwind(panic)
                }
            }
        })
    }

    fn write_blocks(
        &self,
        validation: Result<(), StorageError>,
        op: impl FnOnce() -> Result<(), StorageError>,
    ) -> Result<(), StorageError> {
        match &*self.block_tx.borrow() {
            BlockTransaction::Idle => {
                validation?;
                return self.write(&self.index, op);
            }
            BlockTransaction::Failed(error) => return Err(error.clone()),
            BlockTransaction::Active => {}
        }
        // SQLite may roll back implicitly on a statement error. Never let a later
        // operation start writing in autocommit mode after that failure.
        let result = validation.and_then(|()| self.check()).and_then(|()| op());
        if let Err(error) = &result {
            self.block_tx
                .replace(BlockTransaction::Failed(error.clone()));
        }
        result
    }

    pub fn create_block(&self, name: &str) -> Result<(), StorageError> {
        self.create_blocks(&[name])
    }

    /// Validate the whole batch before writing. Existing Blocks retain their inode and contents.
    pub fn create_blocks(&self, names: &[impl AsRef<str>]) -> Result<(), StorageError> {
        if names.is_empty() {
            return self.check();
        }
        let validation = names
            .iter()
            .try_for_each(|name| blocks::valid_name(name.as_ref()));
        self.write_blocks(validation, || {
            for name in names {
                if self
                    .index
                    .execute(
                        "INSERT INTO blocks(name) VALUES(?1) ON CONFLICT(name) DO NOTHING",
                        [name.as_ref()],
                    )
                    .map_err(write_err)?
                    == 1
                {
                    self.index
                        .execute_batch(&block_sql(self.index.last_insert_rowid()))
                        .map_err(write_err)?;
                }
            }
            Ok(())
        })
    }

    pub fn block_len(&self, name: &str) -> Result<usize, StorageError> {
        let inode = self.inode(name)?;
        self.index
            .query_row(&format!("SELECT count(*) FROM block_{inode}"), [], |r| {
                r.get(0)
            })
            .map_err(read_err)
    }

    pub fn read(&self, name: &str) -> Result<MessageSequence<PageRef>, StorageError> {
        self.query_refs(name, false, 0, -1)
    }

    /// `len` is the count from the same locked view. Positions can have gaps.
    pub fn read_range(
        &self,
        name: &str,
        len: usize,
        range: std::ops::Range<usize>,
    ) -> Result<MessageSequence<PageRef>, StorageError> {
        if range.start > range.end || range.end > len {
            return Err(err(K::InvalidRange, "invalid Block range"));
        }
        let tail = len - range.end;
        let count = i64::try_from(range.len()).map_err(read_err)?;
        let refs = self.query_refs(name, tail < range.start, tail.min(range.start), count)?;
        if refs.len() != range.len() {
            return Err(read_err("incomplete Block range"));
        }
        Ok(refs)
    }

    fn query_refs(
        &self,
        name: &str,
        backwards: bool,
        skip: usize,
        count: i64,
    ) -> Result<MessageSequence<PageRef>, StorageError> {
        let inode = self.inode(name)?;
        let order = if backwards { "DESC" } else { "ASC" };
        let mut stmt = self
            .index
            .prepare(&format!(
                "SELECT page_id FROM block_{inode} ORDER BY position {order} LIMIT ?1 OFFSET ?2"
            ))
            .map_err(read_err)?;
        let mut refs = stmt
            .query_map(params![count, skip], |r| {
                Ok(PageRef {
                    pool: self.identity,
                    id: r.get(0)?,
                })
            })
            .map_err(read_err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(read_err)?;
        if backwards {
            refs.reverse();
        }
        Ok(MessageSequence::from_items(refs))
    }

    pub fn first(&self, name: &str) -> Result<MessageSequence<PageRef>, StorageError> {
        self.query_refs(name, false, 0, 1)
    }

    pub fn append(&self, name: &str, refs: &MessageSequence<PageRef>) -> Result<(), StorageError> {
        self.put(name, refs, false)
    }

    pub fn insert(
        &self,
        name: &str,
        index: i64,
        refs: &MessageSequence<PageRef>,
    ) -> Result<(), StorageError> {
        self.splice(name, MessageSelection::Index(index), refs)
    }

    pub fn remove(&self, name: &str, start: i64, end: i64) -> Result<(), StorageError> {
        self.splice(
            name,
            MessageSelection::Range(start, end),
            &MessageSequence::from_items(vec![]),
        )
    }

    pub(crate) fn splice(
        &self,
        name: &str,
        selection: MessageSelection,
        refs: &MessageSequence<PageRef>,
    ) -> Result<(), StorageError> {
        self.write_blocks(self.check_refs(refs), || {
            let old = self.read(name)?;
            let (a, b) = range(selection, old.len(), true)?;
            if &old.items()[a..b] == refs.items() {
                return Ok(());
            }
            let mut items = old.items().to_vec();
            items.splice(a..b, refs.items().iter().copied());
            self.put_rows(name, &items, true)
        })
    }

    pub fn move_all(&self, from: &str, to: &str) -> Result<(), StorageError> {
        self.write_blocks(Ok(()), || {
            let src = self.inode(from)?;
            let dst = self.inode(to)?;
            if src == dst {
                return Err(err(K::InvalidRequest, "cannot move a Block to itself"));
            }
            self.index
                .execute_batch(&format!(
                "INSERT INTO block_{dst}(page_id) SELECT page_id FROM block_{src} ORDER BY position;
                 DELETE FROM block_{src};"
            ))
                .map_err(write_err)
        })
    }

    pub fn set(&self, name: &str, refs: &MessageSequence<PageRef>) -> Result<(), StorageError> {
        self.put(name, refs, true)
    }

    fn put(
        &self,
        name: &str,
        refs: &MessageSequence<PageRef>,
        replace: bool,
    ) -> Result<(), StorageError> {
        self.write_blocks(self.check_refs(refs), || {
            if replace && !refs.empty() && self.read(name)?.items() == refs.items() {
                return Ok(());
            }
            self.put_rows(name, refs.items(), replace)
        })
    }

    fn put_rows(&self, name: &str, refs: &[PageRef], replace: bool) -> Result<(), StorageError> {
        let inode = self.inode(name)?;
        if replace {
            self.index
                .execute(&format!("DELETE FROM block_{inode}"), [])
                .map_err(write_err)?;
        }
        let mut stmt = self
            .index
            .prepare(&format!("INSERT INTO block_{inode}(page_id) VALUES(?1)"))
            .map_err(write_err)?;
        for page in refs {
            stmt.execute([page.id]).map_err(write_err)?;
        }
        Ok(())
    }

    /// SQL positions may contain gaps. Logical indices always count visible entries from zero.
    pub fn edit(
        &self,
        name: &str,
        index: usize,
        replacement: Option<PageRef>,
    ) -> Result<(), StorageError> {
        let validation = if replacement.is_some_and(|p| p.pool != self.identity) {
            Err(err(K::InvalidRequest, "foreign page reference"))
        } else {
            Ok(())
        };
        self.write_blocks(validation, || {
            let inode = self.inode(name)?;
            let position: i64 = self
                .index
                .query_row(
                    &format!(
                        "SELECT position FROM block_{inode} ORDER BY position LIMIT 1 OFFSET ?1"
                    ),
                    [index],
                    |r| r.get(0),
                )
                .optional()
                .map_err(read_err)?
                .ok_or_else(|| err(K::InvalidRange, "message index outside Block"))?;
            let changed = match replacement {
                Some(page) => self.index.execute(
                    &format!("UPDATE block_{inode} SET page_id=?1 WHERE position=?2"),
                    params![page.id, position],
                ),
                None => self.index.execute(
                    &format!("DELETE FROM block_{inode} WHERE position=?1"),
                    [position],
                ),
            }
            .map_err(write_err)?;
            if changed != 1 {
                return Err(write_err("expected one pointer change"));
            }
            Ok(())
        })
    }

    /// The destination must be fresh. The caller owns file publication and naming.
    pub fn copy_index(&self, destination: &mut Connection) -> Result<(), StorageError> {
        self.check()?;
        if !destination.is_autocommit() || !schema(destination)?.is_empty() {
            return Err(err(K::InvalidRequest, "snapshot destination not empty"));
        }
        let backup = Backup::new(&self.index, destination).map_err(write_err)?;
        loop {
            match backup.step(128).map_err(write_err)? {
                StepResult::Done => return Ok(()),
                StepResult::More => continue,
                _ => return Err(write_err("snapshot copy blocked")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn memory() -> Connection {
        Connection::open_in_memory().unwrap()
    }
    fn store() -> PageStore {
        PageStore::create(memory(), memory()).unwrap()
    }
    fn messages(value: Value) -> MessageSequence {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn block_transaction_reads_its_writes_and_commits_together() {
        let p = store();
        let ids = p
            .save(&messages(json!([
                {"type":"user","content":"a"}, {"type":"user","content":"b"}
            ])))
            .unwrap();
        let result = p
            .block_transaction(|tx| {
                tx.create_blocks(&["src", "dst"])?;
                tx.set("src", &ids)?;
                tx.append("src", &ids)?;
                tx.remove("src", 1, 3)?;
                assert_eq!(tx.read("src")?, ids);
                tx.insert("src", 1, &ids)?;
                tx.edit("src", 0, None)?;
                tx.edit("src", 2, Some(ids.items()[0]))?;
                tx.move_all("src", "dst")?;
                assert_eq!(tx.block_len("src")?, 0);
                assert!(!tx.index.is_autocommit());
                tx.read("dst")
            })
            .unwrap();
        assert!(p.index.is_autocommit());
        assert_eq!(result, ids.concat(&ids.index(0).unwrap()));
        assert_eq!(p.read("dst").unwrap(), result);
    }

    #[test]
    fn block_transaction_rolls_back_catalog_tables_and_rows_but_not_pages() {
        let p = store();
        p.create_block("old").unwrap();
        let before = schema(&p.index).unwrap();
        let mut saved = None;
        let result = p.block_transaction(|tx| {
            tx.create_block("new")?;
            let ids = tx.save(&messages(json!([{"type":"user","content":"keep"}])))?;
            tx.append("old", &ids)?;
            tx.set("new", &ids)?;
            saved = Some(ids);
            Err::<(), _>(err(K::Cancelled, "abort"))
        });
        assert_eq!(result.unwrap_err().kind, K::Cancelled);
        assert!(p.index.is_autocommit());
        assert_eq!(schema(&p.index).unwrap(), before);
        assert_eq!(p.read("new").unwrap_err().kind, K::BlockMissing);
        assert_eq!(p.block_len("old").unwrap(), 0);
        let ids = saved.unwrap();
        assert!(p.pool.is_autocommit());
        assert_eq!(p.materialize(&ids).unwrap().len(), 1);
        p.block_transaction(|tx| tx.append("old", &ids)).unwrap();
    }

    #[test]
    fn failed_mutation_or_nested_transaction_prevents_commit() {
        let p = store();
        let result = p.block_transaction(|tx| {
            tx.create_block("a")?;
            assert!(tx.edit("a", 0, None).is_err());
            Ok(())
        });
        assert_eq!(result.unwrap_err().kind, K::InvalidRange);
        assert_eq!(p.read("a").unwrap_err().kind, K::BlockMissing);
        let result = p.block_transaction(|tx| {
            tx.create_block("b")?;
            tx.block_transaction::<()>(|_| panic!("nested callback ran"))
        });
        assert_eq!(result.unwrap_err().kind, K::InvalidRequest);
        assert_eq!(p.read("b").unwrap_err().kind, K::BlockMissing);
        p.create_blocks(&["a", "b"]).unwrap();
    }

    #[test]
    fn batch_create_validates_before_writing_and_rolls_back_tables_and_catalog() {
        let p = store();
        p.create_block("old").unwrap();
        let ids = p
            .save(&messages(json!([{"type":"user","content":"keep"}])))
            .unwrap();
        p.append("old", &ids).unwrap();
        let before = p.index_changes().unwrap();
        assert_eq!(
            p.create_blocks(&["new", "invalid.name"]).unwrap_err().kind,
            K::InvalidRequest
        );
        assert_eq!(p.index_changes().unwrap(), before);
        p.index.execute_batch("CREATE TRIGGER fail BEFORE INSERT ON blocks WHEN NEW.name='fail' BEGIN SELECT RAISE(ABORT,'blocked'); END;").unwrap();
        assert!(p.create_blocks(&["old", "new", "fail"]).is_err());
        assert_eq!(p.read("new").unwrap_err().kind, K::BlockMissing);
        assert!(p.index.is_autocommit());
        p.index.execute_batch("DROP TRIGGER fail").unwrap();
        p.create_blocks(&["old", "new", "new", "last"]).unwrap();
        assert_eq!(p.read("old").unwrap(), ids);
        assert_eq!(p.block_len("new").unwrap(), 0);
        assert_eq!(p.block_len("last").unwrap(), 0);
        PageStore::validate_index(&p.pool, &p.index).unwrap();
    }

    #[test]
    fn shared_reader_finishes_on_failure_and_does_not_end_outer_transactions() {
        let p = store();
        let ids = p
            .save(&messages(
                json!([{"type":"user","content":"a"},{"type":"user","content":"b"}]),
            ))
            .unwrap();
        let mut broken = ids.items().to_vec();
        broken[1].id += 1;
        let broken = MessageSequence::from_items(broken);
        assert!(p.materialize(&broken).is_err());
        assert!(p.pool.is_autocommit());
        assert!(p.write_array(&broken, Vec::new()).is_err());
        assert!(p.pool.is_autocommit());
        p.with_reader(&ids, |_| {
            assert!(!p.pool.is_autocommit());
            Ok(())
        })
        .unwrap();
        assert!(p.pool.is_autocommit());
        p.pool.execute_batch("BEGIN DEFERRED").unwrap();
        assert_eq!(p.materialize(&ids).unwrap().len(), 2);
        assert!(p.values(&broken).is_err());
        assert!(!p.pool.is_autocommit());
        p.pool.execute_batch("ROLLBACK").unwrap();
        assert_eq!(p.values(&ids).unwrap()[1]["content"], "b");
    }

    #[test]
    fn bounded_reads_use_logical_offsets_even_after_deletions() {
        let store = store();
        store.create_block("a").unwrap();
        let input = messages(json!([{"type":"user","content":"a"},{"type":"user","content":"b"}]));
        let ids = store.save(&input).unwrap();
        for _ in 0..5 {
            store.append("a", &ids).unwrap();
        }
        store.edit("a", 6, None).unwrap();
        store.edit("a", 2, None).unwrap();
        let all = store.read("a").unwrap();
        let len = store.block_len("a").unwrap();
        assert_eq!(len, 8);
        for start in 0..=len {
            for end in start..=len {
                assert_eq!(
                    store.read_range("a", len, start..end).unwrap().items(),
                    &all.items()[start..end]
                );
            }
        }
        assert!(store.read_range("a", len, 0..len + 1).is_err());
        assert!(store.block_len("missing").is_err());
    }

    #[test]
    fn snapshot_only_copies_pointers_and_old_values_survive_edits_and_unlink() {
        let dir = tempfile::tempdir().unwrap();
        let open = |name: &str| Connection::open(dir.path().join(name)).unwrap();
        let pool = PageStore::create(open("state.sqlite"), open("@.sqlite")).unwrap();
        let original = messages(json!([
            {"type":"system","content":"s"},
            {"type":"user","content":"u","tag":{"step":2},"data":[{"media_type":"image/png","data":"A".repeat(1024*1024)}]},
            {"type":"assistant","content":"a","reasoning":"r","tool_calls":[{"id":"1","tool_name":"test","arguments":"{}"}]},
            {"type":"tool_call","content":"ok","tool_call_id":"1","tool_name":"test","failed":false}
        ]));
        let pages = pool.save(&original).unwrap();
        let stamped = pool.materialize(&pages).unwrap();
        assert!(stamped
            .items()
            .iter()
            .all(|m| m.created_at_ms().is_some_and(|ms| ms > 0)));
        let mut decoded = serde_json::to_value(&stamped).unwrap();
        for message in decoded.as_array_mut().unwrap() {
            message.as_object_mut().unwrap().remove("created_at_ms");
        }
        assert_eq!(decoded, serde_json::to_value(original).unwrap());
        pool.create_block("recent").unwrap();
        pool.create_block("history").unwrap();
        pool.append("recent", &pages).unwrap();
        pool.copy_index(&mut open("before.sqlite")).unwrap();
        assert!(dir.path().join("before.sqlite").metadata().unwrap().len() < 1024 * 1024);
        let changed = pool
            .save(&messages(json!([{"type":"user","content":"changed"}])))
            .unwrap();
        pool.edit("recent", 1, Some(changed.items()[0])).unwrap();
        pool.edit("recent", 0, None).unwrap();
        pool.edit("recent", 1, None).unwrap();
        pool.append("recent", &changed).unwrap();
        assert_eq!(
            pool.read("recent").unwrap(),
            changed.concat(&pages.index(-1).unwrap()).concat(&changed)
        );
        pool.set("recent", &MessageSequence::from_items(vec![]))
            .unwrap();
        assert_eq!(pool.materialize(&pages).unwrap(), stamped);
        assert_eq!(pool.materialize(&changed).unwrap().len(), 1);
        assert!(pool
            .pool
            .execute("UPDATE pages SET content='x'", [])
            .is_err());
        assert!(pool.pool.execute("DELETE FROM pages", []).is_err());
        drop(pool);
        let restored = PageStore::open(open("state.sqlite"), open("before.sqlite")).unwrap();
        assert_eq!(restored.read("recent").unwrap(), pages);
        assert_eq!(restored.materialize(&pages).unwrap(), stamped);
        assert_eq!(
            restored
                .pool
                .query_row("SELECT count(*) FROM pages", [], |r| r.get::<_, usize>(0))
                .unwrap(),
            5
        );
        assert!(!schema(&restored.index).unwrap().contains_key("pages"));
    }

    #[test]
    fn references_are_pool_scoped_and_content_equality_is_not_identity() {
        let a = store();
        let b = store();
        let input = messages(json!([{"type":"user","content":"same"}]));
        let first = a.save(&input).unwrap();
        let second = a.save(&input).unwrap();
        let foreign = b.save(&input).unwrap();
        assert_ne!(first, second);
        assert_ne!(first, foreign);
        a.create_block("recent").unwrap();
        a.append("recent", &first).unwrap();
        assert!(a.set("recent", &second.concat(&foreign)).is_err());
        assert!(a.edit("recent", 0, Some(foreign.items()[0])).is_err());
        assert!(a.edit("recent", 1, None).is_err());
        assert!(a.materialize(&foreign).is_err());
        assert_eq!(a.read("recent").unwrap(), first);
        assert!(PageStore::open(a.pool, b.index).is_err());
    }

    #[test]
    fn insert_remove_and_move_reuse_pointers_across_position_gaps() {
        let store = store();
        let pages = store
            .save(&messages(json!([
                {"type":"user","content":"a"},
                {"type":"user","content":"b"},
                {"type":"user","content":"c"}
            ])))
            .unwrap();
        for name in ["a", "b"] {
            store.create_block(name).unwrap();
        }
        store.insert("a", -1, &pages).unwrap();
        store.edit("a", 1, None).unwrap();
        store.insert("a", -2, &pages.index(1).unwrap()).unwrap();
        assert_eq!(store.read("a").unwrap(), pages);
        assert!(store.insert("a", i64::MAX, &pages).is_err());
        assert!(store.remove("a", -2, 2).is_err());
        assert!(store.remove("a", -1, -2).is_err());
        assert_eq!(store.read("a").unwrap(), pages);
        store.remove("a", -3, -1).unwrap();
        store.insert("b", 0, &pages).unwrap();
        store.move_all("a", "b").unwrap();
        assert_eq!(
            store.read("b").unwrap(),
            pages.concat(&pages.index(0).unwrap())
        );
        assert!(store.read("a").unwrap().empty());
        assert_eq!(
            store
                .pool
                .query_row("SELECT COUNT(*) FROM pages", [], |r| r.get::<_, u64>(0))
                .unwrap(),
            3
        );
    }

    #[test]
    fn compact_budget_counts_escaped_bytes_and_each_reference() {
        let p = store();
        let mut value = json!({"type":"user", "created_at_ms":SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64, "content":"中\n\"", "extension":{"pad":""}});
        let size = READ_LIMIT / 1024;
        value["extension"]["pad"] = Value::String("x".repeat(size - value.to_string().len()));
        let one = p.save_values(vec![value]).unwrap();
        let exact = MessageSequence::from_items(vec![one.items()[0]; 1024]);
        let loaded = p.materialize(&exact).unwrap();
        assert!(Arc::ptr_eq(&loaded.items()[0], &loaded.items()[1023]));
        let error = p.materialize(&exact.concat(&one)).unwrap_err();
        assert_eq!(error.kind, K::InvalidRange);
        assert_eq!(error.message, "page read exceeds 64 MiB");
    }

    #[test]
    fn streamed_array_matches_owned_values_including_repeated_pages() {
        let p = store();
        let refs = p
            .save_values(vec![
                json!({"type":"assistant", "content":null, "tool_calls":[{"id":"x","tool_name":"read","arguments":"{}"}], "tag":{}, "extension":{
                    "nested":[null, 1.25, {"type":"\n\"中", "sequence":4}]
                }}),
                json!({"type":"user", "content":"\\\t"}),
            ])
            .unwrap();
        for seq in [MessageSequence::from_items(vec![]), refs.concat(&refs)] {
            let mut bytes = Vec::new();
            p.write_array(&seq, &mut bytes).unwrap();
            let values = p.values(&seq).unwrap();
            assert_eq!(bytes, serde_json::to_vec(&values).unwrap());
            if !values.is_empty() {
                assert!(values[0]["content"].is_null());
                assert!(values[1].get("data").is_none());
            }
        }
    }

    #[test]
    fn errors_roll_back_batches_and_no_page_body_is_needed_to_move_pointers() {
        let p = store();
        let good = json!({"type":"user","content":"fine"});
        let bad = json!({"type":"user","sequence":1,"content":"bad"});
        assert!(p.save_values(vec![good.clone(), bad]).is_err());
        let one = p.save(&messages(json!([good]))).unwrap();
        assert_eq!(one.items()[0].id, 1);
        for name in ["recent", "archive"] {
            p.create_block(name).unwrap();
        }
        p.append("recent", &one).unwrap();
        let two = one.concat(&one);
        let values = p.materialize(&two).unwrap();
        assert!(Arc::ptr_eq(&values.items()[0], &values.items()[1]));
        // Fault injection: a read of the payload table must now fail.
        p.pool.execute_batch("DROP TABLE pages").unwrap();
        let refs = p.read("recent").unwrap();
        p.set("archive", &refs.concat(&refs)).unwrap();
        assert_eq!(p.read("archive").unwrap(), two);
        assert!(p.materialize(&refs).is_err());
    }
}
