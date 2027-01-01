mod app;
mod component;
mod entity;
mod error;
mod events;
#[cfg(feature = "inspector")]
mod flow;
#[cfg(feature = "inspector")]
pub use flow::{FlowEdge, FlowSnapshot, FlowSource};
mod query;
mod resource;
mod schedule;
mod system;
mod world;

pub use app::App;
pub use component::Component;
pub use entity::Entity;
pub use error::CoreError;
pub use events::{Event, EventEmitter, EventQueue, EventReader, EventSnapshot};
pub use query::QueryResult;
pub use resource::Resource;
pub use schedule::{Schedule, ScheduleSnapshot};
pub use system::{system, System, SystemInput};
pub use world::World;
mod definition;
pub use definition::*;
#[cfg(feature = "inspector")]
mod inspector;
#[cfg(feature = "inspector")]
pub use inspector::*;
