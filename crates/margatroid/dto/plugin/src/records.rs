use crate::{handler, projection, types::*};
use agent_core::Agent;
use app_runtime_plugin::WorldEventExt;
use async_runtime_plugin::AsyncRuntimeHandle;
use closure_plugin::ClosureEvent;
use core_plugin::World;
use margatroid_protocol::{ServerMessage, encode_server_message};
use serde_json::{Value, json};
use std::time::Duration;
use storage_core::{AgentStorage, RecordRange, RecordWatermarks};
use tokio_util::sync::CancellationToken;

pub(crate) fn usage_dto(
    v: storage_core::AgentTokenUsage,
) -> margatroid_protocol::AgentTokenUsageDto {
    margatroid_protocol::AgentTokenUsageDto {
        input_tokens: v.input_tokens,
        output_tokens: v.output_tokens,
        cache_hit_tokens: v.cache_hit_tokens,
        cache_reported_input_tokens: v.cache_reported_input_tokens,
        inference_count: v.inference_count,
    }
}

pub(crate) fn refresh_record_watch(
    world: &mut World,
    entity: core_plugin::Entity,
) -> Vec<agent_core::AgentObservationWait> {
    let state = world.get_resource::<DtoState>().unwrap().clone();
    let desired = if state.lifetime.is_cancelled() || world.get_component::<Agent>(entity).is_none()
    {
        None
    } else {
        world
            .get_component::<AgentStorage>(entity)
            .cloned()
            .zip(projection::address(world, entity))
    };
    let same = world
        .get_resource::<SyncObservations>()
        .unwrap()
        .records
        .get(&entity)
        .is_some_and(|slot| {
            desired
                .as_ref()
                .is_some_and(|(storage, _)| storage.same_database(&slot.storage))
        });
    if same {
        return vec![];
    }
    let mut waits = vec![];
    if let Some(slot) = world
        .get_resource_mut::<SyncObservations>()
        .unwrap()
        .records
        .remove(&entity)
    {
        waits.push(slot.completion.clone().wait());
        drop(slot);
    }
    let Some((storage, address)) = desired else {
        return waits;
    };
    let cancel = CancellationToken::new();
    let active = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let completion = std::sync::Arc::new(crate::monitor::MonitorCompletion::default());
    let mut changes = storage_core::subscribe_record_changes(&storage);
    let position = *changes.borrow_and_update();
    let mut usage_changes = storage_core::subscribe_usage(&storage);
    let snapshot = usage_changes.clone();
    let target = address.clone();
    let usage = client_core::SyncContext::new(
        state.clients.clone(),
        client_core::SyncKey {
            topic: "agent.usage.sync".into(),
            object: address.clone(),
        },
        crate::sync_selectors(),
        move || {
            let value = *snapshot.borrow();
            Ok((value.revision, value))
        },
        move |value| {
            crate::probes::encoded(ServerMessage::AgentUsageSync {
                address: target.clone(),
                revision: value.revision,
                usage: usage_dto(value),
            })
        },
    );
    let stop = cancel.clone();
    let lifetime = state.lifetime.clone();
    let guard = state.lifetime.track();
    let done = crate::monitor::MonitorCompletionGuard(completion.clone());
    let context = RecordMonitorContext {
        changes,
        position,
        storage: storage.clone(),
        address,
        clients: state.clients.clone(),
        targets: crate::sync_selectors(),
        active: active.clone(),
        cancel: cancel.clone(),
        lifetime: state.lifetime.clone(),
    };
    world
        .get_resource_mut::<SyncObservations>()
        .unwrap()
        .records
        .insert(
            entity,
            RecordWatchSlot {
                usage: usage.clone(),
                storage,
                cancel,
                active,
                completion,
            },
        );
    world.send_event(ClosureEvent::new(move |world| {
        world
            .get_resource::<AsyncRuntimeHandle>()
            .unwrap()
            .spawn(async move {
                let result = tokio::spawn(async move {
                    let _done = done;
                    let _guard = guard;
                    let watch_usage = async move {
                        loop {
                            tokio::select! {
                                biased;
                                _ = stop.cancelled() => break,
                                _ = lifetime.cancelled() => break,
                                changed = usage_changes.changed() => {
                                    if changed.is_err() { break; }
                                    let revision = usage_changes.borrow_and_update().revision;
                                    usage.publish(revision);
                                }
                            }
                        }
                    };
                    let (records, ()) = tokio::join!(run_record_watch(context), watch_usage);
                    records
                })
                .await
                .unwrap_or_else(|error| Err(DtoAsyncError(error.to_string())));
                if let Err(error) = result {
                    tracing::warn!(reason=%error.0, "record monitor stopped");
                }
            });
    }));
    waits
}
pub(crate) fn stop_record_watch(
    world: &mut World,
    entity: core_plugin::Entity,
) -> Vec<agent_core::AgentObservationWait> {
    if let Some(slot) = world
        .get_resource_mut::<SyncObservations>()
        .unwrap()
        .records
        .remove(&entity)
    {
        let wait = slot.completion.clone().wait();
        drop(slot);
        vec![wait]
    } else {
        vec![]
    }
}
struct RecordBatch {
    messages: Vec<storage_core::StoredHistoryRecord>,
    mcl: Vec<storage_core::StoredHistoryRecord>,
    logs: Vec<storage_core::StoredAgentLog>,
}
fn read_batch(
    storage: &AgentStorage,
    position: RecordWatermarks,
    high: RecordWatermarks,
) -> Result<RecordBatch, storage_core::StorageError> {
    let range = |after, high: u64| RecordRange {
        after_sequence: Some(after),
        before_sequence: high.checked_add(1).filter(|v| *v <= i64::MAX as u64),
        limit: 50,
    };
    Ok(RecordBatch {
        messages: if high.message > position.message {
            storage_core::read_message_page(storage, range(position.message, high.message))?.records
        } else {
            vec![]
        },
        mcl: if high.mcl > position.mcl {
            storage_core::read_mcl_page(storage, range(position.mcl, high.mcl))?.records
        } else {
            vec![]
        },
        logs: if high.agent_log > position.agent_log {
            storage_core::read_agent_log_page(storage, range(position.agent_log, high.agent_log))?
                .records
        } else {
            vec![]
        },
    })
}
fn encode_batch(
    address: &str,
    batch: &RecordBatch,
) -> Result<Vec<std::sync::Arc<client_core::ClientFrame>>, DtoAsyncError> {
    let mut frames = vec![];
    for row in &batch.messages {
        // Generated assistant/error messages already finish on the inference channel.
        // Persistence is available through history queries, not another full frame.
        if matches!(
            row.record.payload.get("type").and_then(Value::as_str),
            Some("assistant" | "error")
        ) && row
            .record
            .payload
            .get("request_id")
            .and_then(Value::as_str)
            .is_some()
        {
            continue;
        }
        frames.push(json!({"type":"agent.message.full.sync","address":address,"turn":row.record.turn,"generation":null,"tag":null,"history_sequence":row.sequence,"message":row.record.payload,"error":null}));
    }
    if !batch.mcl.is_empty() {
        frames.push(json!({"type":"agent.mcl.sync","address":address,"records":batch.mcl.iter().cloned().map(handler::mcl_record).collect::<Vec<_>>()}));
    }
    if !batch.logs.is_empty() {
        frames.push(json!({"type":"agent.log.sync","address":address,"records":batch.logs.iter().cloned().map(handler::log_record).collect::<Vec<_>>()}));
    }
    frames
        .into_iter()
        .map(|frame| {
            let value: ServerMessage =
                serde_json::from_value(frame).map_err(|e| DtoAsyncError(e.to_string()))?;
            encode_server_message(&value)
                .map(|text| std::sync::Arc::new(client_core::ClientFrame::Text(text)))
                .map_err(|e| DtoAsyncError(e.to_string()))
        })
        .collect()
}
async fn run_record_watch(mut context: RecordMonitorContext) -> Result<(), DtoAsyncError> {
    let mut position = context.position;
    loop {
        tokio::select! {
            biased;
            _=context.cancel.cancelled()=>return Ok(()),
            _=context.lifetime.cancelled()=>return Ok(()),
            changed=context.changes.changed()=>if changed.is_err(){return Ok(());},
        }
        let high = *context.changes.borrow_and_update();
        let mut previous_error = None;
        while position != high {
            if context.cancel.is_cancelled() || context.lifetime.is_cancelled() {
                return Ok(());
            }
            let storage = context.storage.clone();
            let address = context.address.clone();
            let read = tokio::task::spawn_blocking(move || {
                let batch = read_batch(&storage, position, high)
                    .map_err(|e| DtoAsyncError(e.to_string()))?;
                let frames = encode_batch(&address, &batch)?;
                Ok::<_, DtoAsyncError>((batch, frames))
            })
            .await
            .map_err(|e| DtoAsyncError(e.to_string()))
            .and_then(|v| v);
            let (batch, frames) = match read {
                Ok(value) => {
                    previous_error = None;
                    value
                }
                Err(error) => {
                    if previous_error.as_ref() != Some(&error.0) {
                        tracing::warn!(reason=%error.0,"record synchronization read failed");
                        previous_error = Some(error.0);
                    }
                    tokio::select! {
                        biased;
                        _=context.cancel.cancelled()=>return Ok(()),
                        _=context.lifetime.cancelled()=>return Ok(()),
                        _=tokio::time::sleep(Duration::from_millis(250))=>(),
                    }
                    continue;
                }
            };
            if context.cancel.is_cancelled() || context.lifetime.is_cancelled() {
                return Ok(());
            }
            for frame in frames {
                context
                    .clients
                    .send_scoped(&context.targets, frame, context.active.clone());
            }
            position.message = batch
                .messages
                .last()
                .map(|r| r.sequence)
                .unwrap_or(high.message);
            position.mcl = batch.mcl.last().map(|r| r.sequence).unwrap_or(high.mcl);
            position.agent_log = batch
                .logs
                .last()
                .map(|r| r.sequence)
                .unwrap_or(high.agent_log);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_compaction_audit_does_not_block_user_or_tool_completion_records() {
        let dir = tempfile::tempdir().unwrap();
        let storage = storage_core::open_storage(
            &dir.path().join("state.sqlite"),
            &dir.path().join("setting.toml"),
            "",
        )
        .unwrap();
        let position = storage_core::read_record_watermarks(&storage).unwrap();
        let context =
            json!([{"type":"user","content":"context","extension":{"values":vec![0;179_707]}}]);
        storage_core::execute_storage(&storage, storage_core::StorageOperation::AppendHistory {
            records: vec![storage_core::HistoryRecord {
                source: Some("/demo/coder".into()), turn: None, kind: "mcl".into(),
                content: "INJECT ? TO msg.compact_context".into(),
                payload: json!({"text":"INJECT ? TO msg.compact_context","arguments":[context.clone()],"succeeded":true}),
                created_at_ms: Some(1),
            }],
        }).unwrap();
        storage_core::append_message_history(&storage, &[
            json!({"type":"user","content":"after compaction"}),
            json!({"type":"tool_call","tool_call_id":"call-1","tool_name":"test","content":"done","data":[],"failed":false}),
        ], None).unwrap();
        let high = storage_core::read_record_watermarks(&storage).unwrap();
        let batch = read_batch(&storage, position, high).unwrap();
        let frames = encode_batch("/demo/coder", &batch).unwrap();
        let frames = frames
            .iter()
            .map(|frame| {
                let client_core::ClientFrame::Text(text) = frame.as_ref() else {
                    panic!("expected text");
                };
                serde_json::from_str::<Value>(text).unwrap()
            })
            .collect::<Vec<_>>();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0]["type"], "agent.message.full.sync");
        assert_eq!(frames[0]["message"]["type"], "user");
        assert_eq!(frames[1]["message"]["type"], "tool_call");
        assert_eq!(frames[1]["message"]["failed"], false);
        for (frame, record) in frames.iter().zip(&batch.messages) {
            assert_eq!(frame["history_sequence"], record.sequence);
            assert_eq!(frame["message"]["sequence"], record.sequence);
        }
        assert_eq!(frames[2]["type"], "agent.mcl.sync");
        assert_eq!(frames[2]["records"][0]["payload"]["arguments"][0], context);
        let empty = read_batch(&storage, high, high).unwrap();
        assert!(encode_batch("/demo/coder", &empty).unwrap().is_empty());
    }
}
