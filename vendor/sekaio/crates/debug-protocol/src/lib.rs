//! Versioned, owned data for local debuggers. No dependency on the ECS runtime.
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Snapshot,
    Pause,
    Step,
    Resume,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Value {
    pub name: String,
    pub fields: Vec<(String, String)>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entity {
    pub index: u32,
    pub generation: u32,
    pub components: Vec<Value>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Slot {
    pub schedule: String,
    pub index: u64,
    pub name: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Execution {
    pub system: Slot,
    pub elapsed_ns: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Frame {
    pub paused: bool,
    pub total_frames: u64,
    pub registered_systems: u64,
    pub active_systems: u64,
    pub entities: Vec<Entity>,
    pub resources: Vec<Value>,
    pub peak_event_count: u64,
    pub total_enqueued: u64,
    pub total_delivered: u64,
    pub delivered: Vec<Value>,
    pub pending: Vec<String>,
    pub executed: Vec<Execution>,
    pub next_tick: Vec<Slot>,
}

#[cfg(unix)]
mod local;
#[cfg(unix)]
pub use local::{Client, Endpoint, Server};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Batch {
    pub paused: bool,
    pub idle: bool,
    pub budget_ns: Option<u64>,
    pub frames: Vec<Sample>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Sample {
    pub frame: u64,
    pub elapsed_ns: u64,
    pub events: u64,
    pub event_types: u64,
    pub systems: u64,
    pub registered: u64,
    pub entities: u64,
    pub pending: u64,
    pub pending_types: u64,
    pub expected: u64,
    pub slowest_ns: u64,
    pub trace: Option<Trace>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Trace {
    pub delivered: Vec<Value>,
    pub pending: Vec<String>,
    pub executed: Vec<Execution>,
    pub next_tick: Vec<Slot>,
}
