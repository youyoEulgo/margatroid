use address::{ResourceRoots, resolve_file};
use execution_core::{ExecutionError, ExecutionErrorKind, Expression, Reference};
use margatroid_message::MessageSequence;
use prompt_resource_core::{PromptReadLimits, read_message_resource};
use tokio_util::sync::CancellationToken;

/// Read from a previously authorized Agent instance without borrowing its World.
pub async fn evaluate_storage(
    expression: Expression,
    roots: ResourceRoots,
    limits: PromptReadLimits,
    cancel: CancellationToken,
    storage: storage_core::AgentStorage,
) -> Result<MessageSequence, ExecutionError> {
    tokio::task::spawn_blocking(move || {
        // Resource I/O must not hold the Agent storage gate. Freeze the Block
        // counts and every selected page ID together under a single gate below.
        let mut resources = std::collections::BTreeMap::new();
        let mut budget = Budget(64 * 1024 * 1024);
        check(&cancel)?;
        for source in expression.references() {
            if let Reference::Resource(address) = source {
                check(&cancel)?;
                let messages = resource(&roots, &limits, &address)?;
                budget.charge(&messages)?;
                resources.insert(address, messages);
            }
        }
        let failed = |e: storage_core::StorageError| {
            ExecutionError::new(ExecutionErrorKind::StorageFailed, e.to_string())
        };
        let result = storage_core::with_pages(&storage, |pages| {
            Ok(expression.eval_ranges(
                |key| {
                    check(&cancel)?;
                    match key {
                        Reference::Block(name) => pages.block_len(name).map_err(failed),
                        Reference::Resource(address) => Ok(resources[address].len()),
                    }
                },
                |key, len, range| {
                    check(&cancel)?;
                    match key {
                        Reference::Block(name) => {
                            let refs = pages.read_range(name, len, range).map_err(failed)?;
                            Ok(crate::data::deferred(&storage, refs))
                        }
                        Reference::Resource(address) => Ok(resources[address]
                            .slice(Some(range.start as i64), Some(range.end as i64))),
                    }
                },
            ))
        })
        .map_err(failed)??;
        check(&cancel)?;
        Ok(result)
    })
    .await
    .map_err(|e| ExecutionError::new(ExecutionErrorKind::CleanupFailed, e.to_string()))?
}

fn check(cancel: &CancellationToken) -> Result<(), ExecutionError> {
    if cancel.is_cancelled() {
        return Err(ExecutionError::new(
            ExecutionErrorKind::Cancelled,
            "evaluation cancelled",
        ));
    }
    Ok(())
}

fn resource(
    roots: &ResourceRoots,
    limits: &PromptReadLimits,
    address: &str,
) -> Result<MessageSequence, ExecutionError> {
    let path = resolve_file(&roots.message, address)
        .map_err(|e| ExecutionError::new(ExecutionErrorKind::SourceInvalid, e.to_string()))?;
    read_message_resource(&path, limits)
        .map_err(|e| ExecutionError::new(ExecutionErrorKind::InvalidMessage, e.to_string()))
}

/// Resolve one snapshot on a blocking worker. The caller supplies the target's
/// already-authorized Block reader, never a borrow of the World.
pub async fn evaluate(
    expression: Expression,
    roots: ResourceRoots,
    limits: PromptReadLimits,
    cancel: CancellationToken,
    mut read_block: impl FnMut(&str) -> Result<MessageSequence, ExecutionError> + Send + 'static,
) -> Result<MessageSequence, ExecutionError> {
    tokio::task::spawn_blocking(move || {
        let mut budget = Budget(64 * 1024 * 1024);
        check(&cancel)?;
        let result = expression.eval_with(|key| {
            check(&cancel)?;
            let value = match key {
                Reference::Block(name) => read_block(name)?,
                Reference::Resource(address) => resource(&roots, &limits, address)?,
            };
            if value.is_materialized() {
                budget.charge(&value)?;
            }
            Ok(value)
        })?;
        check(&cancel)?;
        Ok(result)
    })
    .await
    .map_err(|e| ExecutionError::new(ExecutionErrorKind::CleanupFailed, e.to_string()))?
}

struct Budget(usize);
impl Budget {
    fn charge(&mut self, value: &MessageSequence) -> Result<(), ExecutionError> {
        serde_json::to_writer(self, value).map_err(|_| {
            ExecutionError::new(
                ExecutionErrorKind::InvalidRange,
                "input message budget exceeded",
            )
        })
    }
}
impl std::io::Write for Budget {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(buf.len())
            .ok_or_else(|| std::io::Error::other("message input too large"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn storage_ranges_keep_resources_and_validate_skipped_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let roots = ResourceRoots::new(root);
        let folder = roots.message.join("example/sys/dev");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("message.toml"),
            "[[messages]]\ntype='system'\ncontent='sys'\n",
        )
        .unwrap();
        let db =
            storage_core::open_storage(&root.join("state.sqlite"), &root.join("setting.toml"), "")
                .unwrap();
        storage_core::with_pages(&db,|p| {
            p.create_block("recent")?;
            let items=serde_json::from_value(serde_json::json!([{"type":"user","content":"first"},{"type":"user","content":"last"}])).unwrap();
            p.append("recent", &p.save(&items)?)
        }).unwrap();
        let eval = |text| {
            evaluate_storage(
                Expression::parse(text).unwrap(),
                roots.clone(),
                Default::default(),
                CancellationToken::new(),
                db.clone(),
            )
        };
        let out = eval("(recent + @message:example/sys:dev + recent)[len-4:len-1]")
            .await
            .unwrap();
        let rows = serde_json::to_value(out.materialize().unwrap()).unwrap();
        assert_eq!(
            [
                &rows[0]["content"],
                &rows[1]["content"],
                &rows[2]["content"]
            ],
            ["last", "sys", "first"]
        );
        assert_eq!(
            eval("(missing + recent)[len-1:len]")
                .await
                .unwrap_err()
                .kind,
            ExecutionErrorKind::StorageFailed
        );
    }

    #[tokio::test]
    async fn eval_freezes_page_identity_and_reports_closed_pool() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let db =
            storage_core::open_storage(&root.join("state.sqlite"), &root.join("setting.toml"), "")
                .unwrap();
        let set = |text: &str| {
            storage_core::with_pages(&db, |p| {
                p.create_block("recent")?;
                let msg =
                    serde_json::from_value(serde_json::json!([{"type":"user","content":text}]))
                        .unwrap();
                p.set("recent", &p.save(&msg)?)
            })
            .unwrap()
        };
        set("first");
        let read = || {
            evaluate_storage(
                Expression::parse("recent + recent[len-1]").unwrap(),
                ResourceRoots::new(root),
                Default::default(),
                CancellationToken::new(),
                db.clone(),
            )
        };
        let old = read().await.unwrap();
        assert!(!old.is_materialized());
        set("new");
        assert_eq!(
            serde_json::to_value(old.materialize().unwrap()).unwrap()[0]["content"],
            "first"
        );
        assert_eq!(
            serde_json::to_value(read().await.unwrap().materialize().unwrap()).unwrap()[0]["content"],
            "new"
        );
        storage_core::close_storage(&db).unwrap();
        assert!(old.materialize().is_err());
        assert_eq!(
            read().await.unwrap_err().kind,
            ExecutionErrorKind::StorageFailed
        );
    }
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[tokio::test]
    async fn files_are_live_but_values_are_fixed() {
        let temp = tempfile::tempdir().unwrap();
        let roots = ResourceRoots::new(temp.path());
        let folder = roots.message.join("example/soul/dev");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("message.toml"),
            "[[messages]]\ntype='system'\ncontent={file='soul.md'}",
        )
        .unwrap();
        let file = folder.join("soul.md");
        std::fs::write(&file, "before").unwrap();
        let expr =
            Expression::parse("@message:example/soul:dev + ctx + ctx + @message:example/soul:dev")
                .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let read = |cancel| {
            let calls = calls.clone();
            evaluate(
                expr.clone(),
                roots.clone(),
                Default::default(),
                cancel,
                move |name| {
                    assert_eq!(name, "ctx");
                    calls.fetch_add(1, Ordering::Relaxed);
                    Ok(MessageSequence::new(vec![]))
                },
            )
        };
        let first = read(CancellationToken::new()).await.unwrap();
        assert!(Arc::ptr_eq(&first.items()[0], &first.items()[1]));
        std::fs::write(&file, "after").unwrap();
        let second = read(CancellationToken::new()).await.unwrap();
        assert_eq!(serde_json::to_value(first).unwrap()[0]["content"], "before");
        assert_eq!(serde_json::to_value(second).unwrap()[0]["content"], "after");
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            read(cancel).await.unwrap_err().kind,
            ExecutionErrorKind::Cancelled
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            read(CancellationToken::new()).await.unwrap_err().kind,
            ExecutionErrorKind::InvalidMessage
        );
    }
}
