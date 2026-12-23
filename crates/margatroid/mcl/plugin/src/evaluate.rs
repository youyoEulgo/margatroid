use address::{ResourceRoots, resolve_file};
use margatroid_message::MessageSequence;
use mcl_core::{Expression, MclError, MclErrorKind, Reference};
use prompt_resource_core::{PromptReadLimits, read_message_resource};
use tokio_util::sync::CancellationToken;

/// Read from a previously authorized Agent instance without borrowing its World.
pub async fn evaluate_storage(
    expression: Expression,
    roots: ResourceRoots,
    limits: PromptReadLimits,
    cancel: CancellationToken,
    storage: storage_core::AgentStorage,
) -> Result<MessageSequence, MclError> {
    let names = expression.references();
    let token = cancel.clone();
    let mut blocks = tokio::task::spawn_blocking(move || {
        storage_core::with_pages(&storage, |pages| {
            let mut result = std::collections::BTreeMap::new();
            for key in names {
                if token.is_cancelled() {
                    break;
                }
                if let Reference::Block(name) = key {
                    let refs = pages.read(&name)?;
                    result.insert(name, crate::data::deferred(&storage, refs));
                }
            }
            Ok(result)
        })
    })
    .await
    .map_err(|e| MclError::new(MclErrorKind::CleanupFailed, e.to_string()))?
    .map_err(|e| MclError::new(MclErrorKind::StorageFailed, e.to_string()))?;
    evaluate(expression, roots, limits, cancel, move |name| {
        blocks
            .remove(name)
            .ok_or_else(|| MclError::new(MclErrorKind::StorageFailed, "missing Block"))
    })
    .await
}

/// Resolve one snapshot on a blocking worker. The caller supplies the target's
/// already-authorized Block reader, never a borrow of the World.
pub async fn evaluate(
    expression: Expression,
    roots: ResourceRoots,
    limits: PromptReadLimits,
    cancel: CancellationToken,
    mut read_block: impl FnMut(&str) -> Result<MessageSequence, MclError> + Send + 'static,
) -> Result<MessageSequence, MclError> {
    tokio::task::spawn_blocking(move || {
        let check = || {
            if cancel.is_cancelled() {
                return Err(MclError::new(
                    MclErrorKind::Cancelled,
                    "evaluation cancelled",
                ));
            }
            Ok(())
        };
        let mut bytes = 64 * 1024 * 1024usize;
        check()?;
        let result = expression.eval_with(|key| {
            check()?;
            let value = match key {
                Reference::Block(name) => read_block(name)?,
                Reference::Resource(address) => {
                    let path = resolve_file(&roots.message, address)
                        .map_err(|e| MclError::new(MclErrorKind::SourceInvalid, e.to_string()))?;
                    read_message_resource(&path, &limits)
                        .map_err(|e| MclError::new(MclErrorKind::InvalidMessage, e.to_string()))?
                }
            };
            if !value.is_materialized() {
                return Ok(value);
            }
            let mut budget = Budget(bytes);
            serde_json::to_writer(&mut budget, &value).map_err(|_| {
                MclError::new(MclErrorKind::InvalidRange, "input message budget exceeded")
            })?;
            bytes = budget.0;
            Ok(value)
        })?;
        check()?;
        Ok(result)
    })
    .await
    .map_err(|e| MclError::new(MclErrorKind::CleanupFailed, e.to_string()))?
}

struct Budget(usize);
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
                Expression::parse("recent + recent[-1]").unwrap(),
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
        assert_eq!(read().await.unwrap_err().kind, MclErrorKind::StorageFailed);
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
            MclErrorKind::Cancelled
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(
            read(CancellationToken::new()).await.unwrap_err().kind,
            MclErrorKind::InvalidMessage
        );
    }
}
