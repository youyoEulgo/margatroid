//! A lightweight ECS with explicit system order and next-tick events.
//!
//! A [`World`] owns entities, components and resources. An [`App`] runs its
//! schedules in order. Systems can mutate the World immediately, but events
//! emitted during [`App::tick`] reach listeners on the **next** tick.
//!
//! ```
//! # #[cfg(feature = "macros")]
//! # {
//! use sekaio::prelude::*;
//!
//! #[derive(Event)]
//! struct Ping;
//!
//! #[derive(Resource, Default)]
//! struct Count(usize);
//!
//! #[system(on(Ping), resources_mut(Count))]
//! fn count(world: &mut World) {
//!     let n = world.event_reader::<Ping>().len();
//!     world.get_resource_mut::<Count>().unwrap().0 += n;
//! }
//!
//! let mut step = Schedule::new("step");
//! step.add_system(count);
//! let mut app = App::from_parts(World::new(), vec![step]);
//! app.world_mut().insert_resource(Count::default());
//! app.world().emit_event(Ping);
//! app.tick();
//! assert_eq!(app.world().get_resource::<Count>().unwrap().0, 1);
//! # }
//! ```
//!
//! Start with [`prelude`]. Use `compose!` (default `macros` feature) for declarative assembly.
//! A frame driver and an async executor are separate, optional crates.
//!
#![cfg_attr(feature = "macros", doc = include_str!("../docs/contracts.md"))]
extern crate self as sekaio;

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

#[cfg(feature = "async")]
pub mod executor;
pub mod runtime;

#[cfg(feature = "macros")]
pub use sekaio_macros::{async_task, compose, system, Component, Event, Resource, Schedule};

/// Common ECS types and contracts. Drivers and executors stay in their own packages.
pub mod prelude {
    #[cfg(feature = "async")]
    pub use crate::executor::{AsyncRuntimeHandle, Reply};
    pub use crate::runtime::{
        PostUpdate, PreUpdate, RuntimeEventSender, RuntimeHandle, Startup, Update, WorldEventExt,
    };
    #[cfg(feature = "macros")]
    pub use crate::{async_task, compose};
    pub use crate::{
        system, App, Component, Definition, Entity, Event, Resource, Schedule, ScheduleLabel,
        System, World,
    };
    #[cfg(feature = "inspector")]
    pub use crate::{FrameInspection, Inspect};
}
