use address::{ResourceRoots, resolve_file};
use margatroid_message::Message;
use mcl_core::{Expression, MclError, MclErrorKind, Reference};
use prompt_resource_core::{PromptReadLimits, read_message_resource};
use std::collections::BTreeMap;
use tokio_util::sync::CancellationToken;

/// Resolve one snapshot on a blocking worker. The caller supplies the target's
/// already-authorized Block reader, never a borrow of the World.
pub async fn evaluate(
    expression: Expression,
    roots: ResourceRoots,
    limits: PromptReadLimits,
    cancel: CancellationToken,
    mut read_block: impl FnMut(&str) -> Result<Message, MclError> + Send + 'static,
) -> Result<Message, MclError> {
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
        let mut inputs = BTreeMap::new();
        let mut remaining = 65_536usize;
        let mut bytes = 64 * 1024 * 1024usize;
        for key in expression.references() {
            check()?;
            let value = match &key {
                Reference::Block(name) => read_block(name)?,
                Reference::Resource(address) => {
                    let path = resolve_file(&roots.message, address)
                        .map_err(|e| MclError::new(MclErrorKind::SourceInvalid, e.to_string()))?;
                    read_message_resource(&path, &limits)
                        .map_err(|e| MclError::new(MclErrorKind::InvalidMessage, e.to_string()))?
                }
            };
            remaining = remaining.checked_sub(value.len()).ok_or_else(|| {
                MclError::new(MclErrorKind::InvalidRange, "too many input messages")
            })?;
            let mut budget = Budget(bytes);
            serde_json::to_writer(&mut budget, &value).map_err(|_| {
                MclError::new(MclErrorKind::InvalidRange, "input message budget exceeded")
            })?;
            bytes = budget.0;
            inputs.insert(key, value);
        }
        check()?;
        expression.eval(&inputs)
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
                    Ok(Message::new(vec![]))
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
