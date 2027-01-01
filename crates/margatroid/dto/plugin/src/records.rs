use crate::{handler, projection, types::*};
use agent_core::Agent;
use sekaio_async_runtime_core::AsyncRuntimeHandle;
use sekaio::World;
use margatroid_protocol::{ServerMessage, encode_server_message};
use serde_json::json;
use std::time::Duration;
use storage_core::{AgentStorage, RecordRange};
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

/// Publishes new Agent log entries and token usage changes to clients.
#[allow(dead_code)]
#[sekaio::async_task()]
enum RecordMonitorTask {}

pub(crate) fn refresh_record_watch(
    world: &mut World,
    entity: sekaio::Entity,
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
    if let Err(error) = world
        .get_resource::<AsyncRuntimeHandle>()
        .unwrap()
        .spawn_named("Record monitor", async move {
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
        })
    {
        world
            .get_resource_mut::<SyncObservations>()
            .unwrap()
            .records
            .remove(&entity);
        tracing::warn!(%error, "record monitor submission rejected");
    }
    waits
}
pub(crate) fn stop_record_watch(
    world: &mut World,
    entity: sekaio::Entity,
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
fn read_logs(
    storage: &AgentStorage,
    address: &str,
    position: u64,
    high: u64,
) -> Result<(u64, Option<std::sync::Arc<client_core::ClientFrame>>), DtoAsyncError> {
    let range = RecordRange {
        after_sequence: Some(position),
        before_sequence: high.checked_add(1).filter(|v| *v <= i64::MAX as u64),
        limit: 50,
    };
    let records = storage_core::read_agent_log_page(storage, range)
        .map_err(|e| DtoAsyncError(e.to_string()))?
        .records;
    let Some(next) = records.last().map(|r| r.sequence) else {
        return Ok((high, None));
    };
    let frame = json!({"type":"agent.log.sync","address":address,"records":records.into_iter().map(handler::log_record).collect::<Vec<_>>()});
    let value: ServerMessage =
        serde_json::from_value(frame).map_err(|e| DtoAsyncError(e.to_string()))?;
    let text = encode_server_message(&value).map_err(|e| DtoAsyncError(e.to_string()))?;
    Ok((
        next,
        Some(std::sync::Arc::new(client_core::ClientFrame::Text(text))),
    ))
}
async fn run_record_watch(mut context: RecordMonitorContext) -> Result<(), DtoAsyncError> {
    let mut position = context.position.agent_log;
    loop {
        tokio::select! {
            biased;
            _=context.cancel.cancelled()=>return Ok(()),
            _=context.lifetime.cancelled()=>return Ok(()),
            changed=context.changes.changed()=>if changed.is_err(){return Ok(());},
        }
        let high = context.changes.borrow_and_update().agent_log;
        let mut previous_error = None;
        while position != high {
            if context.cancel.is_cancelled() || context.lifetime.is_cancelled() {
                return Ok(());
            }
            let storage = context.storage.clone();
            let address = context.address.clone();
            let read =
                tokio::task::spawn_blocking(move || read_logs(&storage, &address, position, high))
                    .await
                    .map_err(|e| DtoAsyncError(e.to_string()))
                    .and_then(|v| v);
            let (next, frame) = match read {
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
            if let Some(frame) = frame {
                context
                    .clients
                    .send_scoped(&context.targets, frame, context.active.clone());
            }
            position = next;
        }
    }
}
