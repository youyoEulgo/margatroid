//! Definitions are independent of runtime instances. Names are diagnostic, not wire IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Component,
    Resource,
    Event,
    Schedule,
    System,
    AsyncTask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub package: &'static str,
    pub module: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub kind: Kind,
    pub name: &'static str,
    pub source: Source,
    /// Present only for event definitions.
    pub requires_listener: Option<bool>,
    /// Present only for schedule definitions.
    pub once: Option<bool>,
    /// Present only for systems; false means event-driven.
    pub always: Option<bool>,
    pub docs: &'static str,
    /// Declared relations, not a trace or an access control list.
    pub inputs: Vec<&'static str>,
    pub reads: Vec<&'static str>,
    pub writes: Vec<&'static str>,
    pub resources: Vec<&'static str>,
    pub resources_mut: Vec<&'static str>,
    pub emits: Vec<&'static str>,
    pub spawns: Vec<&'static str>,
}

pub trait TaskDefinition: Definition {}

pub trait Definition {
    fn definition() -> Descriptor;
}

/// A schedule's identity is independent of its registration order.
pub trait ScheduleLabel {
    fn definition_info(&self) -> Option<crate::Descriptor> {
        None
    }
    fn name(&self) -> &str;
    fn once(&self) -> bool {
        false
    }
}
impl ScheduleLabel for &str {
    fn name(&self) -> &str {
        self
    }
}
impl ScheduleLabel for String {
    fn name(&self) -> &str {
        self
    }
}

#[cfg(feature = "inspector")]
#[derive(Clone, Debug, Default)]
pub struct Assembly {
    pub schedules: Vec<ScheduleInfo>,
}
#[cfg(feature = "inspector")]
#[derive(Clone, Debug)]
pub struct ScheduleInfo {
    pub definition: Option<Descriptor>,
    pub name: String,
    pub once: bool,
    pub systems: Vec<SystemInfo>,
}
#[cfg(feature = "inspector")]
#[derive(Clone, Debug)]
pub struct SystemInfo {
    pub name: &'static str,
    pub definition: Option<Descriptor>,
    pub always: bool,
    pub inputs: Vec<&'static str>,
}

/// Value access is opt-in, and never part of a normal assembly snapshot.
#[cfg(feature = "inspector")]
pub trait Inspect {
    fn inspect_fields(&self) -> Vec<(&'static str, String)>;
}

// Evaluate the flag in Sekaio, not in the downstream application's feature namespace.
#[cfg(feature = "inspector")]
#[doc(hidden)]
#[macro_export]
macro_rules! __sekaio_inspector { ($($item:item)*) => { $($item)* }; }
#[cfg(not(feature = "inspector"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __sekaio_inspector {
    ($($item:item)*) => {};
}
