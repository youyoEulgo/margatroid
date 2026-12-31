use execution_core::{HostAction, HostOutput, MessageFailure};
use margatroid_message::{AgentMessage, MessageSequence};
use serde_json::Value;
use storage_core::{
    AgentStorage, StorageError, StorageOperation, StorageValue, execute_storage,
    read_block_snapshots, restore_block, snapshot_block,
};

fn failed(error: StorageError) -> MessageFailure {
    MessageFailure::new(format!("{:?}", error.kind), error.message)
}

fn invalid(error: serde_json::Error) -> MessageFailure {
    MessageFailure::new("InvalidMessage", error.to_string())
}

fn rows(messages: MessageSequence) -> Result<Vec<Value>, MessageFailure> {
    messages
        .items()
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()
        .map_err(invalid)
}

struct Batch {
    storage: AgentStorage,
    pages: MessageSequence<storage_core::PageRef>,
}
impl margatroid_message::PageSource<std::sync::Arc<AgentMessage>> for Batch {
    fn load(&self, indices: &[usize]) -> Result<Vec<std::sync::Arc<AgentMessage>>, String> {
        let refs = indices
            .iter()
            .map(|&i| {
                self.pages
                    .items()
                    .get(i)
                    .copied()
                    .ok_or("invalid page offset")
            })
            .collect::<Result<Vec<_>, _>>()?;
        storage_core::with_pages(&self.storage, |pages| {
            pages.materialize(&MessageSequence::from_items(refs))
        })
        .map(|msg| msg.items().to_vec())
        .map_err(|e| e.to_string())
    }
}
pub(crate) fn deferred(
    storage: &AgentStorage,
    pages: MessageSequence<storage_core::PageRef>,
) -> MessageSequence {
    let len = pages.len();
    MessageSequence::deferred(
        std::sync::Arc::new(Batch {
            storage: storage.clone(),
            pages,
        }),
        len,
    )
}

// Resolve a mixture of already persisted rows and temporary resource/inline messages.
// The caller owns the Agent storage gate. Never re-enter it via materialize here.
pub(super) fn pointers(
    storage: &AgentStorage,
    pages: &storage_core::PageStore,
    messages: MessageSequence,
) -> Result<MessageSequence<storage_core::PageRef>, StorageError> {
    use margatroid_message::Entry;
    let invalid = || {
        StorageError::new(
            storage_core::StorageErrorKind::InvalidRequest,
            "foreign message source",
        )
    };
    let mut fresh = Vec::new();
    let mut indices = std::collections::HashMap::new();
    let mut order = Vec::with_capacity(messages.len());
    for entry in messages.entries() {
        match entry {
            Entry::Inline(item) => {
                let index = *indices
                    .entry(std::sync::Arc::as_ptr(&item))
                    .or_insert_with(|| {
                        fresh.push(item);
                        fresh.len() - 1
                    });
                order.push(Err(index));
            }
            Entry::Stored(source, i) => {
                let batch = (&*source as &dyn std::any::Any)
                    .downcast_ref::<Batch>()
                    .ok_or_else(invalid)?;
                if !storage.same_database(&batch.storage) {
                    return Err(invalid());
                }
                order.push(Ok(*batch.pages.items().get(i).ok_or_else(invalid)?));
            }
        }
    }
    let saved = if fresh.is_empty() {
        MessageSequence::from_items(Vec::new())
    } else {
        pages.save(&MessageSequence::from_items(fresh))?
    };
    Ok(MessageSequence::from_items(
        order
            .into_iter()
            .map(|v| v.unwrap_or_else(|i| saved.items()[i]))
            .collect(),
    ))
}

pub(crate) fn save_invocation(
    storage: &AgentStorage,
    result: MessageSequence,
) -> Result<MessageSequence, MessageFailure> {
    let usage = if let [one] = result.items()
        && let AgentMessage::Assistant {
            usage,
            content,
            tool_calls,
            reasoning,
            stop_reason,
            ..
        } = one.as_ref()
    {
        // Stale turns and ordinary cancellation can yield no usable output.
        // Preserve the acknowledgement in memory only, never in the page pool.
        if tool_calls.is_empty()
            && content.as_deref().is_none_or(|s| s.trim().is_empty())
            && (stop_reason.is_none()
                || (reasoning.is_none()
                    && usage.is_none()
                    && content.is_none()
                    && stop_reason.as_deref() == Some("completed")))
        {
            if let Some(usage) = usage {
                storage_core::record_usage(storage, usage).map_err(failed)?;
            }
            return Ok(result);
        }
        usage.as_ref()
    } else {
        None
    };
    let pages = match usage {
        Some(usage) => storage_core::save_with_usage(storage, &result, usage),
        None => storage_core::with_pages(storage, |p| p.save(&result)),
    }
    .map_err(|failure| {
        if failure.kind != storage_core::StorageErrorKind::InvalidRecord {
            return failed(failure);
        }
        let mut error = MessageFailure::new("InvalidMessage", failure.message);
        if let [one] = result.items()
            && let AgentMessage::Assistant { request_id, .. } = one.as_ref()
        {
            error.request_id = request_id.clone();
        }
        error
    })?;
    Ok(deferred(storage, pages))
}

pub(crate) fn execute(
    storage: &AgentStorage,
    action: HostAction,
    changed: &mut bool,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<HostOutput, MessageFailure> {
    use HostAction::*;
    *changed = matches!(action, BlockEdit { .. } | Snapshot { .. } | Restore { .. });
    fn write<T>(
        storage: &AgentStorage,
        changed: &mut bool,
        f: impl FnOnce(&storage_core::PageStore) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        storage_core::with_pages(storage, |p| {
            let before = p.index_changes()?;
            let output = f(p)?;
            *changed = p.index_changes().ok() != Some(before);
            Ok(output)
        })
    }
    match action {
        Materialize(messages) => {
            for entry in messages.entries() {
                if let margatroid_message::Entry::Stored(source, _) = entry {
                    let batch = (&*source as &dyn std::any::Any).downcast_ref::<Batch>();
                    if !batch.is_some_and(|b| storage.same_database(&b.storage)) {
                        return Err(MessageFailure::new(
                            "InvalidRequest",
                            "foreign message source",
                        ));
                    }
                }
            }
            return messages
                .export_json()
                .map(HostOutput::Value)
                .map_err(|e| MessageFailure::new("ReadFailed", e));
        }
        BlockTransaction(operations) => write(storage, changed, |p| {
            crate::block::transaction(storage, p, operations, cancel)
        })
        .map_err(failed)?,
        Create { blocks } => {
            write(storage, changed, |p| p.create_blocks(&blocks)).map_err(failed)?
        }
        BlockRead { block } => {
            let (messages, revision) =
                storage_core::read_block_versioned(storage, &block).map_err(failed)?;
            let mut result = serde_json::Map::new();
            result.insert("messages".into(), Value::Array(messages));
            result.insert("revision".into(), Value::String(revision));
            return Ok(HostOutput::Value(Value::Object(result)));
        }
        BlockEdit {
            block,
            index,
            revision,
            messages,
        } => {
            if !messages.is_materialized() || messages.len() > 1 {
                return Err(MessageFailure::new(
                    "InvalidMessage",
                    "expected zero or one new message",
                ));
            }
            storage_core::edit_block_message(
                storage,
                &block,
                &revision,
                index,
                rows(messages)?.pop(),
            )
            .map_err(failed)?;
        }
        Set { block, messages } => write(storage, changed, |p| {
            p.set(&block, &pointers(storage, p, messages)?)
        })
        .map_err(failed)?,
        Append { block, messages } => write(storage, changed, |p| {
            p.append(&block, &pointers(storage, p, messages)?)
        })
        .map_err(failed)?,
        Insert {
            block,
            index,
            messages,
        } => write(storage, changed, |p| {
            p.insert(&block, index, &pointers(storage, p, messages)?)
        })
        .map_err(failed)?,
        Remove { block, start, end } => {
            write(storage, changed, |p| p.remove(&block, start, end)).map_err(failed)?
        }
        Clear { block } => write(storage, changed, |p| {
            p.set(&block, &MessageSequence::from_items(vec![]))
        })
        .map_err(failed)?,
        Move { from, to } => write(storage, changed, |p| p.move_all(&from, &to)).map_err(failed)?,
        Take { block } => {
            let refs = write(storage, changed, |p| {
                let head = p.first(&block)?;
                if !head.empty() {
                    p.edit(&block, 0, None)?;
                }
                Ok(head)
            })
            .map_err(failed)?;
            return Ok(HostOutput::Message(deferred(storage, refs)));
        }
        Snapshot { name } => snapshot_block(storage, name.as_deref()).map_err(failed)?,
        Snapshots => {
            return read_block_snapshots(storage)
                .map(HostOutput::Value)
                .map_err(failed);
        }
        Restore { id } => restore_block(storage, id).map_err(failed)?,
        ConfigRead => {
            let StorageValue::ConfigText { content, revision } =
                execute_storage(storage, StorageOperation::ReadConfigText).map_err(failed)?
            else {
                return Err(MessageFailure::new("StorageFailed", "expected config text"));
            };
            return Ok(HostOutput::Value(serde_json::json!({
                "content": content,
                "revision": revision,
            })));
        }
        ConfigUpdate { content, revision } => {
            execute_storage(
                storage,
                StorageOperation::UpdateConfig { content, revision },
            )
            .map_err(failed)?;
        }
        ConfigGet => {
            let StorageValue::Config(table) =
                execute_storage(storage, StorageOperation::ReadConfig).map_err(failed)?
            else {
                return Err(MessageFailure::new(
                    "StorageFailed",
                    "expected config table",
                ));
            };
            return serde_json::to_value(table)
                .map(HostOutput::Value)
                .map_err(|e| MessageFailure::new("ConfigInvalid", e.to_string()));
        }
        ConfigSet { path, value } => {
            let value = toml::Value::try_from(value)
                .map_err(|e| MessageFailure::new("ConfigTypeMismatch", e.to_string()))?;
            execute_storage(storage, StorageOperation::SetConfig { path, value })
                .map_err(failed)?;
        }
        ConfigDelete { path } => {
            execute_storage(storage, StorageOperation::DeleteConfig { path }).map_err(failed)?;
        }
        ConfigReset { path } => {
            execute_storage(storage, StorageOperation::ResetConfig { path }).map_err(failed)?;
        }
        _ => {
            return Err(MessageFailure::new(
                "UnsupportedAction",
                "not a data action",
            ));
        }
    }
    Ok(HostOutput::Value(Value::Bool(true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use HostAction::*;
    use serde_json::json;

    fn execute(storage: &AgentStorage, action: HostAction) -> Result<HostOutput, MessageFailure> {
        super::execute(storage, action, &mut false, &Default::default())
    }
    #[test]
    fn empty_writes_do_not_announce_new_memory() {
        let dir = tempfile::tempdir().unwrap();
        let db = open(&dir);
        for (op, expect) in [
            (
                Create {
                    blocks: vec!["b".into(), "c".into(), "b".into()],
                },
                true,
            ),
            (
                Create {
                    blocks: vec!["b".into(), "c".into(), "b".into()],
                },
                false,
            ),
            (Clear { block: "b".into() }, false),
            (Take { block: "b".into() }, false),
            (
                Append {
                    block: "b".into(),
                    messages: message("ok"),
                },
                true,
            ),
            (
                Remove {
                    block: "b".into(),
                    start: 0,
                    end: 0,
                },
                false,
            ),
        ] {
            let mut changed = false;
            super::execute(&db, op, &mut changed, &Default::default()).unwrap();
            assert_eq!(changed, expect);
        }
    }
    fn open(dir: &tempfile::TempDir) -> AgentStorage {
        storage_core::open_storage(
            &dir.path().join("state.sqlite"),
            &dir.path().join("setting.toml"),
            "",
        )
        .unwrap()
    }

    fn message(text: &str) -> MessageSequence {
        serde_json::from_value(json!([{"type":"user","content":text}])).unwrap()
    }

    fn output(result: HostOutput) -> MessageSequence {
        let HostOutput::Message(messages) = result else {
            panic!("expected MessageSequence")
        };
        messages
    }

    #[test]
    fn transaction_freezes_inline_rows_and_resolves_current_block_ranges() {
        use execution_core::{BlockInput::*, BlockOperation as Op, Expression as Expr};
        let dir = tempfile::tempdir().unwrap();
        let storage = open(&dir);
        let mut changed = false;
        let read = |name| storage_core::with_pages(&storage, |p| p.read(name)).unwrap();
        let tx = BlockTransaction(vec![
            Op::Create {
                blocks: vec!["a".into(), "b".into()],
            },
            Op::Set {
                block: "a".into(),
                messages: Messages(message("one").concat(&message("two"))),
            },
            Op::Append {
                block: "b".into(),
                messages: Expression(Expr::parse("a[1] + a[0:1]").unwrap()),
            },
        ]);
        super::execute(&storage, tx, &mut changed, &Default::default()).unwrap();
        assert!(changed);
        let before = read("a");
        assert_eq!(read("b").items(), &[before.items()[1], before.items()[0]]);
        let clear = Op::Clear { block: "a".into() };
        for invalid in ["b[2]", "@message:local/test:dev"] {
            let tx = BlockTransaction(vec![
                clear.clone(),
                Op::Append {
                    block: "b".into(),
                    messages: Expression(Expr::parse(invalid).unwrap()),
                },
            ]);
            let err = super::execute(&storage, tx, &mut changed, &Default::default()).unwrap_err();
            assert!(err.message.contains("operation 2"));
            assert!(!changed);
            assert_eq!(read("a"), before);
        }
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            super::execute(
                &storage,
                BlockTransaction(vec![clear]),
                &mut changed,
                &cancel
            )
            .unwrap_err()
            .kind,
            "Cancelled"
        );
        assert_eq!(read("a"), before);
        assert!(!changed);
    }

    #[test]
    fn pointer_moves_reuse_the_same_page_and_snapshots_restore_all_blocks() {
        let dir = tempfile::tempdir().unwrap();
        let storage = open(&dir);
        let call = |action| execute(&storage, action).unwrap();
        let read = |name: &str| storage_core::with_pages(&storage, |p| p.read(name)).unwrap();
        call(Create {
            blocks: vec!["a".into(), "b".into()],
        });
        let msg = message("a");
        call(Set {
            block: "a".into(),
            messages: msg.concat(&msg),
        });
        let refs = read("a");
        assert_eq!(refs.items()[0], refs.items()[1]);
        call(Snapshot {
            name: Some("one".into()),
        });
        let head = output(call(Take { block: "a".into() }));
        let stamped = head.materialize().unwrap();
        assert!(stamped.items()[0].created_at_ms().is_some());
        assert_eq!(json!(stamped)[0]["content"], "a");
        call(Append {
            block: "b".into(),
            messages: head.clone(),
        });
        call(Move {
            from: "a".into(),
            to: "b".into(),
        });
        assert_eq!(read("b"), refs);
        call(Restore { id: 1 });
        assert_eq!(read("a"), refs);
        assert!(read("b").empty());
        assert_eq!(head.materialize().unwrap(), stamped);
        let other = tempfile::tempdir().unwrap();
        let dst = open(&other);
        execute(
            &dst,
            Create {
                blocks: vec!["a".into()],
            },
        )
        .unwrap();
        assert!(
            execute(
                &dst,
                Append {
                    block: "a".into(),
                    messages: head.clone()
                }
            )
            .is_err()
        );
        assert_eq!(
            execute(&dst, Materialize(head.clone())).unwrap_err().kind,
            "InvalidRequest"
        );
        storage_core::close_storage(&storage).unwrap();
        assert!(head.materialize().is_err());
        assert_eq!(
            execute(&storage, Materialize(head)).unwrap_err().kind,
            "ReadFailed"
        );
    }

    #[test]
    fn config_text_roundtrip_and_stale_update() {
        let dir = tempfile::tempdir().unwrap();
        let storage = open(&dir);
        let call = |action| execute(&storage, action);
        let HostOutput::Value(initial) = call(ConfigRead).unwrap() else {
            panic!()
        };
        assert_eq!(
            initial,
            json!({
                "content": "",
                "revision": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
            })
        );
        let update = || ConfigUpdate {
            content: "# 私密\r\nx=1".into(),
            revision: initial["revision"].as_str().unwrap().into(),
        };
        assert!(matches!(
            call(update()).unwrap(),
            HostOutput::Value(Value::Bool(true))
        ));
        assert_eq!(call(update()).unwrap_err().kind, "ConfigConflict");
        let HostOutput::Value(saved) = call(ConfigRead).unwrap() else {
            panic!()
        };
        assert_eq!(
            saved,
            json!({
                "content": "x = 1\n",
                "revision": "9e26bf369911c45c243c684147b23fc9e1dcfcf257d299a1c632016a6fcd33f4"
            })
        );
    }

    #[test]
    fn config_reset_restores_resource_default() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage_core::open_storage(
            &dir.path().join("state.sqlite"),
            &dir.path().join("setting.toml"),
            "[a]\nb = 1\n",
        )
        .unwrap();
        let call = |action| execute(&storage, action);
        let path = || "a.b".to_owned();
        call(ConfigSet {
            path: path(),
            value: json!(2),
        })
        .unwrap();
        assert!(matches!(call(ConfigGet).unwrap(), HostOutput::Value(v) if v["a"]["b"] == 2));
        call(ConfigDelete { path: path() }).unwrap();
        assert!(
            matches!(call(ConfigGet).unwrap(), HostOutput::Value(v) if v["a"].get("b").is_none())
        );
        assert!(matches!(
            call(ConfigReset { path: path() }).unwrap(),
            HostOutput::Value(Value::Bool(true))
        ));
        assert!(matches!(call(ConfigGet).unwrap(), HostOutput::Value(v) if v["a"]["b"] == 1));
    }

    #[test]
    fn config_roundtrip_and_unhandled_actions() {
        let dir = tempfile::tempdir().unwrap();
        let storage = open(&dir);
        let call = |action| execute(&storage, action);
        let path = || "a.b".to_owned();
        call(ConfigSet {
            path: path(),
            value: json!([1, 2]),
        })
        .unwrap();
        assert!(
            call(ConfigSet {
                path: path(),
                value: Value::Null
            })
            .is_err()
        );
        assert!(
            call(ConfigSet {
                path: path(),
                value: json!({"key":null})
            })
            .is_err()
        );
        assert!(
            matches!(call(ConfigGet).unwrap(), HostOutput::Value(v) if v["a"]["b"] == json!([1, 2]))
        );
        for _ in 0..2 {
            assert!(matches!(
                call(ConfigDelete { path: path() }).unwrap(),
                HostOutput::Value(Value::Bool(true))
            ));
        }
        assert!(
            matches!(call(ConfigGet).unwrap(), HostOutput::Value(v) if v["a"].get("b").is_none())
        );
        assert_eq!(call(Ready).unwrap_err().kind, "UnsupportedAction");
    }
}
