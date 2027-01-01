//! Optional Unix IPC adapter. Keep the returned connection alive through `run_until`.
use crate::{FrameDriver, InspectorCommand, InspectorReply};
use protocol::{Command, Frame};
use sekaio_core::{SystemSlot, ValueInfo};
pub use sekaio_debug_protocol as protocol;
use std::{
    io,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::Duration,
};

fn value(v: ValueInfo) -> protocol::Value {
    protocol::Value {
        name: v.name.into(),
        fields: v.fields.into_iter().map(|(k, v)| (k.into(), v)).collect(),
    }
}
fn slot(s: SystemSlot) -> protocol::Slot {
    protocol::Slot {
        schedule: s.schedule,
        index: s.index as u64,
        name: s.name.into(),
    }
}
fn ns(duration: Duration) -> u64 {
    duration.as_nanos().try_into().unwrap_or(u64::MAX)
}
fn execution(e: sekaio_core::Execution) -> protocol::Execution {
    protocol::Execution {
        system: slot(e.system),
        elapsed_ns: ns(e.elapsed),
    }
}
fn sample(frame: crate::InspectorTick) -> protocol::Sample {
    let tick = frame.tick;
    protocol::Sample {
        frame: tick.schedule.total_frames,
        elapsed_ns: ns(frame.elapsed),
        events: tick.events as u64,
        event_types: tick.event_types as u64,
        systems: tick.schedule.active_systems as u64,
        registered: tick.schedule.registered_systems as u64,
        entities: tick.entities as u64,
        pending: tick.pending as u64,
        pending_types: tick.pending_types as u64,
        expected: tick.expected as u64,
        slowest_ns: ns(tick.slowest),
        trace: tick.trace.map(|t| protocol::Trace {
            delivered: t.delivered.iter().cloned().map(value).collect(),
            pending: t.pending.iter().copied().map(String::from).collect(),
            executed: t.executed.iter().cloned().map(execution).collect(),
            next_tick: t.next_tick.iter().cloned().map(slot).collect(),
        }),
    }
}
// Leave room for retained tick traces, tasks and metrics within MAX_BYTES.
// Skip oversized names rather than aliasing two concrete types by truncation.
fn flow(s: sekaio_core::FlowSnapshot) -> protocol::FlowSnapshot {
    let mut remaining = 512 * 1024_usize;
    let mut dropped = s.dropped;
    let edges = s
        .edges
        .into_iter()
        .filter_map(|edge| {
            let bytes = 192 + (edge.from.len() + edge.to.len()) * 6;
            if bytes > remaining {
                dropped = dropped.saturating_add(edge.count);
                return None;
            }
            remaining -= bytes;
            Some(protocol::FlowEdge {
                from_kind: edge.from_kind.into(),
                from: edge.from.into(),
                to: edge.to.into(),
                relation: edge.relation.into(),
                count: edge.count,
                last: edge.last,
                task_id: edge.task_id,
            })
        })
        .collect();
    protocol::FlowSnapshot { edges, dropped }
}
fn tasks(s: sekaio_core::TaskSnapshot) -> protocol::TaskSnapshot {
    use sekaio_core::TaskState as State;
    protocol::TaskSnapshot {
        queued: s.queued,
        active: s.active,
        submitted: s.submitted,
        completed: s.completed,
        panicked: s.panicked,
        cancelled: s.cancelled,
        now_ns: s.now_ns,
        tasks: s
            .tasks
            .into_iter()
            .take(256)
            .map(|t| protocol::TaskInfo {
                id: t.id,
                name: t.name.chars().take(120).collect(),
                state: match t.state {
                    State::Queued => protocol::TaskState::Queued,
                    State::Polling => protocol::TaskState::Polling,
                    State::Waiting => protocol::TaskState::Waiting,
                    State::Completed => protocol::TaskState::Completed,
                    State::Panicked => protocol::TaskState::Panicked,
                    State::Cancelled => protocol::TaskState::Cancelled,
                },
                started_ns: t.started_ns,
                elapsed_ns: t.elapsed_ns,
                polls: t.polls,
                busy_ns: t.busy_ns,
            })
            .collect(),
    }
}
fn snapshot(reply: InspectorReply) -> Frame {
    let f = reply.frame;
    Frame {
        paused: reply.paused,
        total_frames: f.schedule.total_frames,
        registered_systems: f.schedule.registered_systems as u64,
        active_systems: f.schedule.active_systems as u64,
        entities: f
            .entities
            .into_iter()
            .map(|v| protocol::Entity {
                index: v.entity.index(),
                generation: v.entity.generation(),
                components: v.components.into_iter().map(value).collect(),
            })
            .collect(),
        resources: f.resources.into_iter().map(value).collect(),
        peak_event_count: f.events.peak_event_count as u64,
        total_enqueued: f.events.total_enqueued,
        total_delivered: f.events.total_delivered,
        delivered: f.delivered.into_iter().map(value).collect(),
        pending: f.pending.into_iter().map(|e| e.name.into()).collect(),
        executed: f.executed.into_iter().map(execution).collect(),
        next_tick: f.next_tick.into_iter().map(slot).collect(),
    }
}

#[must_use = "keep the debug connection alive while the application runs"]
pub struct Connection {
    finished: Arc<AtomicBool>,
    shutdown: Option<Box<dyn FnOnce() + Send>>,
    worker: Option<thread::JoinHandle<io::Result<()>>>,
}
impl Connection {
    /// Whether the transport has closed. Use `close` to retrieve its result.
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire) || self.worker.as_ref().unwrap().is_finished()
    }
    fn disconnect(&mut self) {
        if let Some(stop) = self.shutdown.take() {
            stop();
        }
    }
    /// Close the socket and collect any worker error after leaving the runtime loop.
    pub fn close(mut self) -> io::Result<()> {
        self.disconnect();
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| io::Error::other("debug worker panicked"))?
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// Connect explicitly to a trusted launcher's endpoint after starting the frame driver.
pub fn connect(app: &mut FrameDriver, path: &Path, paused: bool) -> io::Result<Connection> {
    let server = protocol::Server::connect(path)?;
    let shutdown = server.shutdown_handle()?;
    let handle = app
        .attach_inspector(paused)
        .map_err(|e| io::Error::other(format!("cannot attach inspector: {e:?}")))?;
    let finished = Arc::new(AtomicBool::new(false));
    let closed = finished.clone();
    let worker = thread::Builder::new()
        .name("sekaio-debug".into())
        .spawn(move || {
            let result = server.serve_with_poll(
                |command| {
                    let cmd = match command {
                        Command::Snapshot => InspectorCommand::Snapshot,
                        Command::Step => InspectorCommand::Step,
                        Command::Pause => InspectorCommand::Pause,
                        Command::Resume => InspectorCommand::Resume,
                    };
                    let rx = handle
                        .request(cmd)
                        .map_err(|e| io::Error::other(format!("inspector request: {e:?}")))?;
                    let reply = rx
                        .recv_timeout(Duration::from_secs(8))
                        .map_err(|e| match e {
                            std::sync::mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut,
                            std::sync::mpsc::RecvTimeoutError::Disconnected => {
                                io::ErrorKind::BrokenPipe
                            }
                        })?;
                    Ok(snapshot(reply))
                },
                |after| {
                    let batch = handle.poll(after);
                    Ok(protocol::Batch {
                        tasks: batch.tasks.map(tasks),
                        flow: batch.flow.map(flow),
                        paused: batch.paused,
                        idle: batch.idle,
                        budget_ns: batch.budget.map(ns),
                        frames: batch.frames.into_iter().map(sample).collect(),
                    })
                },
            );
            // Publish before dropping the handle: its wake may be the last one
            // an idle event-driven run_until loop ever receives.
            closed.store(true, Ordering::Release);
            drop(handle);
            result
        })?;
    Ok(Connection {
        finished,
        shutdown: Some(Box::new(shutdown)),
        worker: Some(worker),
    })
}
