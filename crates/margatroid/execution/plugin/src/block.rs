//! A Block transaction is one serial gateway request and one working-index commit.
use execution_core::{BlockInput, BlockOperation, ExecutionError, ExecutionErrorKind, Reference};
use margatroid_message::MessageSequence;
use storage_core::{AgentStorage, PageRef, PageStore, StorageError, StorageErrorKind as K};
use tokio_util::sync::CancellationToken;

// Expressions see earlier statements. Resolve page IDs directly, without materializing
// message bodies or re-entering the Agent storage gate from inside the transaction.
fn resolve(
    storage: &AgentStorage,
    pages: &PageStore,
    input: BlockInput,
    remaining: &mut usize,
) -> Result<MessageSequence<PageRef>, StorageError> {
    let charge = |remaining: &mut usize, count| {
        *remaining = remaining.checked_sub(count).ok_or_else(|| {
            StorageError::new(K::InvalidRange, "Block transaction input budget exceeded")
        })?;
        Ok::<_, StorageError>(())
    };
    match input {
        BlockInput::Messages(messages) => {
            charge(remaining, messages.len())?;
            super::data::pointers(storage, pages, messages)
        }
        BlockInput::Expression(expr) => {
            fn name(key: &Reference) -> Result<&str, ExecutionError> {
                match key {
                    Reference::Block(name) => Ok(name),
                    Reference::Resource(_) => Err(ExecutionError::new(
                        ExecutionErrorKind::SourceInvalid,
                        "Block transactions accept only Block references",
                    )),
                }
            }
            let failed = |e: StorageError| {
                ExecutionError::new(ExecutionErrorKind::StorageFailed, e.to_string())
            };
            let refs = expr
                .eval_ranges(
                    |key| pages.block_len(name(key)?).map_err(failed),
                    |key, len, range| pages.read_range(name(key)?, len, range).map_err(failed),
                )
                .map_err(|e| {
                    StorageError::new(
                        match e.kind {
                            ExecutionErrorKind::StorageFailed => K::ReadFailed,
                            ExecutionErrorKind::InvalidRange => K::InvalidRange,
                            _ => K::InvalidRequest,
                        },
                        e,
                    )
                })?;
            charge(remaining, refs.len())?;
            Ok(refs)
        }
    }
}

pub(super) fn transaction(
    storage: &AgentStorage,
    pages: &PageStore,
    operations: Vec<BlockOperation>,
    cancel: &CancellationToken,
) -> Result<(), StorageError> {
    use BlockOperation::*;
    if !(1..=256).contains(&operations.len()) {
        return Err(StorageError::new(
            K::InvalidRequest,
            "expected 1..256 Block operations",
        ));
    }
    let check = || {
        if cancel.is_cancelled() {
            Err(StorageError::new(
                K::Cancelled,
                "Block transaction cancelled",
            ))
        } else {
            Ok(())
        }
    };
    pages.block_transaction(|p| {
        let mut remaining = 65_536;
        let mut refs = |input| resolve(storage, p, input, &mut remaining);
        for (i, op) in operations.into_iter().enumerate() {
            check()?;
            let apply = || match op {
                Create { blocks } => p.create_blocks(&blocks),
                Set { block, messages } => p.set(&block, &refs(messages)?),
                Append { block, messages } => p.append(&block, &refs(messages)?),
                Insert {
                    block,
                    index,
                    messages,
                } => p.insert(&block, index, &refs(messages)?),
                Remove { block, start, end } => p.remove(&block, start, end),
                Clear { block } => p.set(&block, &MessageSequence::from_items(vec![])),
                Move { from, to } => p.move_all(&from, &to),
            };
            apply().map_err(|e| {
                StorageError::new(e.kind, format!("Block operation {}: {}", i + 1, e.message))
            })?;
        }
        check()
    })
}
