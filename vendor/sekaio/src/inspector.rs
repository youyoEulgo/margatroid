//! Owned frame-boundary data. No references to a live World cross threads.
use crate::{Entity, EventSnapshot, Inspect, ScheduleSnapshot};
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    time::Duration,
};

/// Executor-relative wall time, independent of the ECS frame clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    Polling,
    Waiting,
    Completed,
    Panicked,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskInfo {
    pub id: u64,
    pub name: String,
    pub state: TaskState,
    pub started_ns: u64,
    pub elapsed_ns: u64,
    pub polls: u64,
    pub busy_ns: u64,
}

/// Counters cover the executor lifetime; individual records are bounded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskSnapshot {
    pub queued: u64,
    pub active: u64,
    pub submitted: u64,
    pub completed: u64,
    pub panicked: u64,
    pub cancelled: u64,
    pub now_ns: u64,
    pub tasks: Vec<TaskInfo>,
}

/// A thread-safe reader of executor accounting, never of the live World.
pub type TaskSource = std::sync::Arc<dyn Fn() -> TaskSnapshot + Send + Sync>;

pub type Fields = Vec<(&'static str, String)>;

#[derive(Debug, Clone)]
pub struct ValueInfo {
    pub name: &'static str,
    pub fields: Fields,
}

#[derive(Debug, Clone)]
pub struct EntityInfo {
    pub entity: Entity,
    pub components: Vec<ValueInfo>,
}

#[derive(Debug, Clone)]
pub struct PendingEvent {
    pub name: &'static str,
    pub(crate) id: TypeId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSlot {
    pub schedule: String,
    /// Zero-based registration position within the schedule, even for duplicate names.
    pub index: usize,
    pub name: &'static str,
}

#[derive(Debug, Clone)]
pub struct Execution {
    pub system: SystemSlot,
    pub elapsed: Duration,
}

#[derive(Debug, Clone)]
pub struct FrameInspection {
    pub schedule: ScheduleSnapshot,
    pub entities: Vec<EntityInfo>,
    pub resources: Vec<ValueInfo>,
    pub events: EventSnapshot,
    pub delivered: Vec<ValueInfo>,
    pub pending: Vec<PendingEvent>,
    pub executed: Vec<Execution>,
    /// Prediction uses the frozen queue, excluding subsequent arrivals.
    pub next_tick: Vec<SystemSlot>,
}

type Renderer = fn(&dyn Any) -> Fields;
#[derive(Default)]
pub(crate) struct Renderers(HashMap<TypeId, Renderer>);
impl Renderers {
    pub(crate) fn register<T: Inspect + 'static>(&mut self) {
        self.0.insert(TypeId::of::<T>(), |v| {
            v.downcast_ref::<T>().unwrap().inspect_fields()
        });
    }
    pub(crate) fn value<T: 'static>(&self, value: &T, fallback: fn(&T) -> Fields) -> ValueInfo {
        let fields = match self.0.get(&TypeId::of::<T>()) {
            Some(render) => render(value),
            None => fallback(value),
        };
        ValueInfo {
            name: std::any::type_name::<T>(),
            fields,
        }
    }
}

/// Last completed tick, without component or resource inspection.
#[derive(Clone, Debug)]
pub struct TickInspection {
    pub schedule: ScheduleSnapshot,
    pub entities: usize,
    pub events: usize,
    pub event_types: usize,
    pub pending: usize,
    pub pending_types: usize,
    pub expected: usize,
    pub slowest: Duration,
    pub trace: Option<std::sync::Arc<TickTrace>>,
}

#[derive(Debug, Default)]
pub struct TickTrace {
    pub delivered: Vec<ValueInfo>,
    pub pending: Vec<&'static str>,
    pub executed: Vec<Execution>,
    pub next_tick: Vec<SystemSlot>,
}

/// Charge fixed record overhead and worst-case escaped text before retaining details.
pub(crate) struct TraceBuilder {
    pub trace: TickTrace,
    pub remaining: usize,
}

impl TraceBuilder {
    fn charge(&mut self, bytes: usize) -> Option<()> {
        self.remaining = self.remaining.checked_sub(bytes)?;
        Some(())
    }
    fn text(&mut self, text: &str) -> Option<()> {
        self.charge(16)?;
        self.charge(text.len().checked_mul(6)?)
    }
    pub fn pending(&mut self, name: &'static str) -> Option<()> {
        self.text(name)?;
        self.trace.pending.push(name);
        Some(())
    }
    pub fn slot(&mut self, slot: &SystemSlot) -> Option<()> {
        self.charge(160)?;
        self.text(slot.name)?;
        self.text(&slot.schedule)
    }
    pub fn delivered(&mut self, mut value: ValueInfo) -> Option<()> {
        self.charge(64)?;
        self.text(value.name)?;
        for (key, field) in &mut value.fields {
            self.text(key)?;
            self.text(field)?;
            field.shrink_to_fit();
        }
        value.fields.shrink_to_fit();
        self.trace.delivered.push(value);
        Some(())
    }
}
