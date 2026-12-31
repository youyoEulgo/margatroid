mod publication;
mod snapshots;

use super::*;
use margatroid_message::MessageSequence;
pub(crate) use publication::{immutable, package_connection, sidecars};
use serde::de::DeserializeOwned;
use serde_json::Value;
pub(crate) use snapshots::{initialize, validate_package_snapshots, SCHEMA};
pub use snapshots::{read_block_snapshots, restore_block, snapshot_block};

pub(super) fn valid_name(name: &str) -> Result<(), StorageError> {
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

// Admission and close always acquire the management connection before the pages.
fn locked<T>(
    storage: &AgentStorage,
    op: impl FnOnce(&Connection, &Path, &mut Option<PageStore>, &AtomicBool) -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    let state = &storage.database.shared;
    let guard = state
        .connection
        .lock()
        .map_err(|_| err(K::Closed, "database lock poisoned"))?;
    let db = open_connection(state, &guard)?;
    let mut pages = state
        .pages
        .lock()
        .map_err(|_| err(K::Closed, "page lock poisoned"))?;
    if pages.as_ref().is_none_or(PageStore::is_retired) {
        return Err(err(K::Closed, "page store closed"));
    }
    let result = op(db, &state.block_root, &mut pages, &state.retired);
    if pages.as_ref().is_none_or(PageStore::is_retired) {
        state.retired.store(true, Ordering::Release);
    }
    result
}

/// Synchronous only. Do not re-enter storage from the closure.
pub fn with_pages<T>(
    storage: &AgentStorage,
    op: impl FnOnce(&PageStore) -> Result<T, StorageError>,
) -> Result<T, StorageError> {
    locked(storage, |_, _, slot, _| {
        op(slot.as_ref().expect("open under admission lock"))
    })
}

fn block_revision(values: &[Value]) -> Result<String, StorageError> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, values).map_err(read_err)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub fn read_block_versioned(
    storage: &AgentStorage,
    name: &str,
) -> Result<(Vec<Value>, String), StorageError> {
    with_pages(storage, |pages| {
        let values = pages.values(&pages.read(name)?)?;
        let revision = block_revision(&values)?;
        Ok((values, revision))
    })
}

pub fn edit_block_message(
    storage: &AgentStorage,
    name: &str,
    revision: &str,
    index: u64,
    replacement: Option<Value>,
) -> Result<(), StorageError> {
    with_pages(storage, |pages| {
        let refs = pages.read(name)?;
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        pages.write_array(&refs, &mut hash)?;
        if format!("{:x}", hash.finalize()) != revision {
            return Err(err(K::BlockConflict, "Block content changed"));
        }
        if index >= refs.len() as u64 {
            return Err(err(K::InvalidRange, "message index outside Block"));
        }
        let page = match replacement {
            Some(v) => Some(pages.save_values(vec![v])?.items()[0]),
            None => None,
        };
        pages.edit(name, index as usize, page)
    })
}

fn decode<T: DeserializeOwned>(value: &Value) -> Result<T, StorageError> {
    T::deserialize(value).map_err(|e| err(K::InvalidRecord, e))
}

pub fn take_block_message<T: DeserializeOwned>(
    storage: &AgentStorage,
    name: &str,
) -> Result<Option<T>, StorageError> {
    with_pages(storage, |pages| {
        let first = pages.first(name)?;
        if first.empty() {
            return Ok(None);
        }
        let value = decode(&pages.values(&first)?[0])?;
        pages.edit(name, 0, None)?;
        Ok(Some(value))
    })
}

pub fn move_block_messages<T: DeserializeOwned>(
    storage: &AgentStorage,
    from: &str,
    to: &str,
) -> Result<(), StorageError> {
    with_pages(storage, |pages| {
        for name in [from, to] {
            for value in pages.values(&pages.read(name)?)? {
                decode::<T>(&value)?;
            }
        }
        pages.move_all(from, to)
    })
}

pub(crate) fn is_operation(op: &StorageOperation) -> bool {
    matches!(
        op,
        StorageOperation::CreateBlock { .. }
            | StorageOperation::ReadMessages { .. }
            | StorageOperation::ReadMessageSources { .. }
            | StorageOperation::ReplaceMessages { .. }
    )
}

fn selected(
    pages: &PageStore,
    selector: MessageSelector,
) -> Result<MessageSequence<PageRef>, StorageError> {
    if selector.selection == MessageSelection::All {
        return pages.read(&selector.block);
    }
    let len = pages.block_len(&selector.block)?;
    let (start, end) = range(selector.selection, len, false)?;
    pages.read_range(&selector.block, len, start..end)
}

fn source_values(
    pages: &PageStore,
    sources: impl IntoIterator<Item = MessageSource>,
) -> Result<StorageValue, StorageError> {
    let mut values = Vec::new();
    for source in sources {
        let next = match source {
            MessageSource::Stored(s) => pages.values(&selected(pages, s)?)?,
            MessageSource::Literal(v) => v,
        };
        if values.is_empty() {
            values = next;
        } else {
            values.extend(next);
        }
    }
    Ok(StorageValue::Messages(values))
}

pub(crate) fn execute(
    pages: &PageStore,
    op: StorageOperation,
) -> Result<StorageValue, StorageError> {
    match op {
        StorageOperation::CreateBlock { name } => {
            pages.create_block(&name)?;
        }
        StorageOperation::ReadMessages { selectors } => {
            return source_values(pages, selectors.into_iter().map(MessageSource::Stored))
        }
        StorageOperation::ReadMessageSources { sources } => return source_values(pages, sources),
        StorageOperation::ReplaceMessages { sources, target } => {
            range(target.selection, pages.block_len(&target.block)?, true)?;
            // Resolve stored inputs before publishing any literal. Self-references
            // reuse the original IDs, even when a source occurs multiple times.
            let mut literals = Vec::new();
            let mut refs = Vec::new();
            for source in sources {
                match source {
                    MessageSource::Stored(s) => {
                        refs.extend(selected(pages, s)?.items().iter().copied().map(Some))
                    }
                    MessageSource::Literal(v) => {
                        refs.resize(refs.len() + v.len(), None);
                        literals.extend(v);
                    }
                }
            }
            if !literals.is_empty() {
                let saved = pages.save_values(literals)?;
                let mut iter = saved.items().iter().copied();
                for slot in refs.iter_mut().filter(|r| r.is_none()) {
                    *slot = iter.next();
                }
            }
            let replacement = MessageSequence::from_items(
                refs.into_iter()
                    .map(|r| r.expect("one page per literal"))
                    .collect(),
            );
            pages.splice(&target.block, target.selection, &replacement)?;
        }
        _ => return Err(err(K::InvalidRequest, "not a Block operation")),
    }
    Ok(StorageValue::Unit)
}
