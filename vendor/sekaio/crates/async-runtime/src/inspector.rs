use std::collections::VecDeque;
use std::future::Future;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::Instant;

use sekaio_async_runtime_core::backend::{
    FlowSource, Task, TaskInfo, TaskSnapshot, TaskSource, TaskState,
};
use tokio::sync::mpsc::{error::SendError, UnboundedSender};

const LIVE: usize = 192;
const RECENT: usize = 64;

// Neither the snapshot source nor the history holds futures, wakers or admission.
#[derive(Clone)]
pub(crate) struct Tracker(Arc<Mutex<History>>);

struct History {
    origin: Instant,
    totals: TaskSnapshot,
    live: VecDeque<Record>,
    recent: VecDeque<Record>,
}

#[derive(Clone, Copy)]
struct Record {
    id: u64,
    name: &'static str,
    state: TaskState,
    started: u64,
    changed: u64,
    polls: u64,
    busy: u64,
}

impl Record {
    fn finished(&self) -> bool {
        matches!(
            self.state,
            TaskState::Completed | TaskState::Panicked | TaskState::Cancelled
        )
    }

    fn info(&self, now: u64) -> TaskInfo {
        let end = if self.finished() { self.changed } else { now };
        let polling = if self.state == TaskState::Polling {
            now - self.changed
        } else {
            0
        };
        TaskInfo {
            id: self.id,
            name: self.name.chars().take(120).collect(),
            state: self.state,
            started_ns: self.started,
            elapsed_ns: end - self.started,
            polls: self.polls,
            busy_ns: self.busy + polling,
        }
    }
}

impl History {
    fn now(&self) -> u64 {
        self.origin.elapsed().as_nanos() as u64
    }

    // Keep the most recently changing tasks. Eviction never affects accounting:
    // the wrapper can publish its record again on the next poll or on drop.
    fn publish(&mut self, record: Record) {
        if let Some(index) = self.live.iter().position(|r| r.id == record.id) {
            self.live.remove(index);
        }
        if record.finished() {
            self.recent.truncate(RECENT - 1);
            self.recent.push_front(record);
        } else {
            self.live.truncate(LIVE - 1);
            self.live.push_front(record);
        }
    }
}

impl Tracker {
    pub(crate) fn new() -> Self {
        Self(Arc::new(Mutex::new(History {
            origin: Instant::now(),
            totals: TaskSnapshot::default(),
            live: VecDeque::with_capacity(LIVE),
            recent: VecDeque::with_capacity(RECENT),
        })))
    }

    fn lock(&self) -> MutexGuard<'_, History> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn source(&self) -> TaskSource {
        let tracker = self.clone();
        Arc::new(move || {
            let history = tracker.lock();
            let mut snapshot = history.totals.clone();
            snapshot.now_ns = history.now();
            let records: Vec<_> = history
                .live
                .iter()
                .chain(&history.recent)
                .copied()
                .collect();
            drop(history);
            snapshot.tasks = records.iter().map(|r| r.info(snapshot.now_ns)).collect();
            snapshot
        })
    }

    pub(crate) fn send(
        &self,
        sender: &UnboundedSender<Tracked>,
        name: &'static str,
        task: Task,
        flow: Option<&FlowSource>,
    ) -> Result<(), SendError<Tracked>> {
        // Lock order: admission -> history -> flow. A concurrent first
        // poll or cancellation must see the submission before updating totals.
        let mut history = self.lock();
        let now = history.now();
        let record = Record {
            id: history.totals.submitted + 1,
            name,
            state: TaskState::Queued,
            started: now,
            changed: now,
            polls: 0,
            busy: 0,
        };
        let work = Tracked {
            // Pin attribution to the submitting world even if the handle moves later.
            flow: flow.cloned(),
            task,
            tracker: self.clone(),
            record,
        };
        if let Err(mut rejected) = sender.send(work) {
            // Disarm Drop and return ownership until admission is unlocked too.
            rejected.0.record.state = TaskState::Cancelled;
            return Err(rejected);
        }
        if let Some(flow) = flow {
            flow.spawned(name, record.id);
        }
        history.totals.submitted += 1;
        history.totals.queued += 1;
        history.publish(record);
        Ok(())
    }
}

pub(crate) struct Tracked {
    flow: Option<FlowSource>,
    task: Task,
    tracker: Tracker,
    record: Record,
}

impl Tracked {
    fn transition(&mut self, next: TaskState) {
        let mut history = self.tracker.lock();
        let now = history.now();
        let totals = &mut history.totals;
        let r = &mut self.record;
        // Queued until first poll, active until terminal (not JoinSet reap).
        if r.state == TaskState::Queued {
            totals.queued -= 1;
            totals.active += 1;
        }
        if r.state == TaskState::Polling {
            r.busy += now - r.changed;
        }
        r.state = next;
        r.changed = now;
        match next {
            TaskState::Polling => r.polls += 1,
            TaskState::Completed => totals.completed += 1,
            TaskState::Panicked => totals.panicked += 1,
            TaskState::Cancelled => totals.cancelled += 1,
            TaskState::Waiting => (),
            TaskState::Queued => unreachable!(),
        }
        if r.finished() {
            totals.active -= 1;
        }
        history.publish(*r);
    }
}

impl Future for Tracked {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.transition(TaskState::Polling);
        // No lock across user code. Preserve Tokio's panic handling and payload.
        let work = self.as_mut().get_mut();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let mut poll = || work.task.as_mut().poll(cx);
            match &work.flow {
                Some(flow) => flow.poll_task(work.record.name, work.record.id, poll),
                None => poll(),
            }
        }));
        match result {
            Ok(poll) => {
                self.transition(if poll.is_ready() {
                    TaskState::Completed
                } else {
                    TaskState::Waiting
                });
                poll
            }
            Err(payload) => {
                self.transition(TaskState::Panicked);
                resume_unwind(payload)
            }
        }
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        if !self.record.finished() {
            self.transition(TaskState::Cancelled);
        }
    }
}
