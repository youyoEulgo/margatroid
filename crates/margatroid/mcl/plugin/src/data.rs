use margatroid_message::{AgentMessage, Message};
use mcl_core::{HostAction, HostOutput, MessageFailure};
use serde_json::Value;
use storage_core::{
    AgentStorage, MessageSelection, MessageSelector, MessageSource, StorageError, StorageOperation,
    StorageValue, append_message_history, execute_storage, move_block_messages,
    read_block_snapshots, restore_block, snapshot_block, take_block_message,
};

fn failed(error: StorageError) -> MessageFailure {
    MessageFailure::new(format!("{:?}", error.kind), error.message)
}

fn invalid(error: serde_json::Error) -> MessageFailure {
    MessageFailure::new("InvalidMessage", error.to_string())
}

fn rows(messages: Message) -> Result<Vec<Value>, MessageFailure> {
    messages
        .items()
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()
        .map_err(invalid)
}

fn validate_record(value: &Value) -> Result<(), MessageFailure> {
    // Storage checks tag/extension objects and the required tag or error message.
    let valid = match value.get("type").and_then(Value::as_str) {
        Some("tag") => value.get("sequence").is_none(),
        Some("error") => value.as_object().is_some_and(|fields| {
            fields.iter().all(|(key, field)| match key.as_str() {
                "type" | "message" | "request_id" | "code" | "kind" => field.is_string(),
                "retryable" => field.is_boolean(),
                "details" | "tag" | "extension" => true,
                _ => false,
            })
        }),
        _ => false,
    };
    if !valid {
        return Err(MessageFailure::new(
            "InvalidRecord",
            "expected a tag or error record",
        ));
    }
    Ok(())
}

pub(crate) fn execute(
    storage: &AgentStorage,
    instance: &str,
    turn: Option<String>,
    action: HostAction,
) -> Result<HostOutput, MessageFailure> {
    use HostAction::*;
    use MessageSelection::{All, Index, Range};
    let replace = |block, selection, values| -> Result<(), MessageFailure> {
        execute_storage(
            storage,
            StorageOperation::ReplaceMessages {
                target: MessageSelector {
                    block,
                    instance: Some(instance.to_owned()),
                    selection,
                },
                sources: vec![MessageSource::Literal(values)],
            },
        )
        .map_err(failed)?;
        Ok(())
    };
    match action {
        Create { block, temporary } => {
            execute_storage(
                storage,
                StorageOperation::CreateBlock {
                    name: block,
                    instance: temporary.then(|| instance.to_owned()),
                },
            )
            .map_err(failed)?;
        }
        BlockRead { block } => {
            let (messages, revision) =
                storage_core::read_block_versioned(storage, &block, Some(instance))
                    .map_err(failed)?;
            let messages: Message =
                serde_json::from_value(Value::Array(messages)).map_err(invalid)?;
            return Ok(HostOutput::Value(
                serde_json::json!({"messages": messages, "revision": revision}),
            ));
        }
        BlockEdit {
            block,
            index,
            revision,
            messages,
        } => {
            if messages.len() > 1 {
                return Err(MessageFailure::new(
                    "InvalidMessage",
                    "expected zero or one message",
                ));
            }
            storage_core::edit_block_message(
                storage,
                &block,
                Some(instance),
                &revision,
                index,
                rows(messages)?.pop(),
            )
            .map_err(failed)?;
        }
        Set { block, messages } => replace(block, All, rows(messages)?)?,
        Append { block, messages } => replace(block, Index(-1), rows(messages)?)?,
        Insert {
            block,
            index,
            messages,
        } => replace(block, Index(index), rows(messages)?)?,
        Remove { block, start, end } => replace(block, Range(start, end), vec![])?,
        Clear { block } => replace(block, All, vec![])?,
        Move { from, to } => {
            move_block_messages::<AgentMessage>(storage, &from, &to, instance).map_err(failed)?;
        }
        Take { block } => {
            let item = take_block_message(storage, &block, Some(instance)).map_err(failed)?;
            return Ok(HostOutput::Message(Message::new(
                item.into_iter().collect(),
            )));
        }
        Snapshot { block } => snapshot_block(storage, &block, Some(instance)).map_err(failed)?,
        Snapshots { block } => {
            return read_block_snapshots(storage, &block, Some(instance))
                .map(HostOutput::Value)
                .map_err(failed);
        }
        Restore { block, id } => {
            restore_block(storage, &block, Some(instance), id).map_err(failed)?
        }
        HistoryAppend(messages) => {
            let saved = append_message_history(storage, &rows(messages)?, turn.as_deref())
                .map_err(failed)?;
            return serde_json::from_value(Value::Array(saved))
                .map(HostOutput::Message)
                .map_err(invalid);
        }
        Record(record) => {
            validate_record(&record)?;
            append_message_history(storage, &[record], turn.as_deref()).map_err(failed)?;
        }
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

    fn open(dir: &tempfile::TempDir) -> AgentStorage {
        storage_core::open_storage(
            &dir.path().join("state.sqlite"),
            &dir.path().join("setting.toml"),
            "",
        )
        .unwrap()
    }

    fn message(text: &str) -> Message {
        serde_json::from_value(json!([{"type":"user","content":text}])).unwrap()
    }

    fn output(result: HostOutput) -> Message {
        let HostOutput::Message(messages) = result else {
            panic!("expected Message")
        };
        messages
    }

    #[test]
    fn edits_move_snapshot_and_take_preserve_order_and_scope() {
        let dir = tempfile::tempdir().unwrap();
        let storage = open(&dir);
        let call = |action| execute(&storage, "vm", None, action);
        let block = || "queue".to_owned();
        for action in [
            Create {
                block: block(),
                temporary: true,
            },
            Create {
                block: "out".into(),
                temporary: false,
            },
            Set {
                block: block(),
                messages: message("a"),
            },
            Append {
                block: block(),
                messages: message("c"),
            },
            Insert {
                block: block(),
                index: 1,
                messages: message("b"),
            },
            Remove {
                block: block(),
                start: 2,
                end: 3,
            },
            Snapshot { block: block() },
            Clear { block: block() },
            Restore {
                block: block(),
                id: 1,
            },
        ] {
            assert!(matches!(
                call(action).unwrap(),
                HostOutput::Value(Value::Bool(true))
            ));
        }
        assert!(
            matches!(call(Snapshots { block: block() }).unwrap(), HostOutput::Value(v) if v["timeline"]["upstream_id"] == 1)
        );
        assert!(
            call(Remove {
                block: block(),
                start: 0,
                end: 3
            })
            .is_err()
        );
        assert!(execute(&storage, "other", None, Take { block: block() }).is_err());
        call(Move {
            from: block(),
            to: "out".into(),
        })
        .unwrap();
        assert!(output(call(Take { block: block() }).unwrap()).empty());
        let take = || {
            output(
                call(Take {
                    block: "out".into(),
                })
                .unwrap(),
            )
        };
        assert_eq!(take(), message("a"));
        assert_eq!(take(), message("b"));
        assert!(take().empty());
        assert!(!dir.path().join("state.sqlite.blocks/queue").exists());
    }

    #[test]
    fn history_uses_committed_sequences_and_only_accepts_records_outside_message() {
        let dir = tempfile::tempdir().unwrap();
        let storage = open(&dir);
        let call = |action| execute(&storage, "vm", Some("turn".into()), action);
        for bad in [
            json!({"type":"user","content":"not a record"}),
            json!({"type":"tag","tag":null}),
            json!({"type":"error","message":false}),
            json!({"type":"error","message":"x","content":"duplicate"}),
        ] {
            assert!(call(Record(bad)).is_err());
        }
        call(Record(json!({"type":"tag","tag":{"step":1}}))).unwrap();
        call(Record(
            json!({"type":"error","message":"x","code":"failed","request_id":"request"}),
        ))
        .unwrap();
        let saved = output(call(HistoryAppend(message("a").concat(&message("b")))).unwrap());
        let values = rows(saved).unwrap();
        assert_eq!(values[0]["sequence"], 3);
        assert_eq!(values[1]["sequence"], 4);
        let StorageValue::HistoryEntries(entries) =
            execute_storage(&storage, StorageOperation::ReadAgentMessages).unwrap()
        else {
            panic!()
        };
        assert_eq!(entries.len(), 4);
        assert!(
            entries
                .iter()
                .all(|e| e.record.turn.as_deref() == Some("turn"))
        );
        assert_eq!(entries[3].record.payload, values[1]);
    }

    #[test]
    fn failed_decode_and_invalid_temp_write_leave_queue_intact() {
        let dir = tempfile::tempdir().unwrap();
        let storage = open(&dir);
        let call = |action| execute(&storage, "vm", None, action);
        let target = MessageSelector {
            block: "q".into(),
            instance: Some("vm".into()),
            selection: MessageSelection::All,
        };
        call(Create {
            block: "q".into(),
            temporary: true,
        })
        .unwrap();
        let record = json!({"type":"tag","tag":{}});
        execute_storage(
            &storage,
            StorageOperation::ReplaceMessages {
                target: target.clone(),
                sources: vec![MessageSource::Literal(vec![record.clone()])],
            },
        )
        .unwrap();
        assert!(call(Take { block: "q".into() }).is_err());
        call(Create {
            block: "out".into(),
            temporary: false,
        })
        .unwrap();
        assert!(
            call(Move {
                from: "q".into(),
                to: "out".into()
            })
            .is_err()
        );
        assert!(
            output(
                call(Take {
                    block: "out".into()
                })
                .unwrap()
            )
            .empty()
        );
        let invalid =
            serde_json::from_value(json!([{"type":"user","content":"x","sequence":0}])).unwrap();
        assert!(
            call(Set {
                block: "q".into(),
                messages: invalid
            })
            .is_err()
        );
        assert_eq!(
            execute_storage(
                &storage,
                StorageOperation::ReadMessages {
                    selectors: vec![target]
                }
            )
            .unwrap(),
            StorageValue::Messages(vec![record])
        );
    }

    #[test]
    fn config_text_roundtrip_and_stale_update() {
        let dir = tempfile::tempdir().unwrap();
        let storage = open(&dir);
        let call = |action| execute(&storage, "vm", None, action);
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
                "content": "# 私密\r\nx=1",
                "revision": "c41badcf83c2fc1a0e9e5aece4ccc02bfa6bbbd8b1279506cdf6674bfa7daa79"
            })
        );
    }

    #[test]
    fn config_roundtrip_and_unhandled_actions() {
        let dir = tempfile::tempdir().unwrap();
        let storage = open(&dir);
        let call = |action| execute(&storage, "vm", None, action);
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
        assert_eq!(call(Wake).unwrap_err().kind, "UnsupportedAction");
    }
}
