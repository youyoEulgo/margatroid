//! Public entry point. See the `counter` example for explicit assembly.
#![doc = include_str!("../docs/contracts.md")]
extern crate self as sekaio;

#[cfg(feature = "async")]
pub use sekaio_async_runtime::*;
pub use sekaio_core::*;
/// ```
/// sekaio::compose! {
///     pub Client {
///         runtime { Runtime::default() }
///         schedules { Update {} }
///     }
/// }
/// assert!(Client::build().contains_schedule(sekaio::Startup));
/// ```
///
/// Explicit standard schedules must follow runtime order:
/// ```compile_fail
/// sekaio::compose! {
///     pub Client {
///         runtime { Runtime::default() }
///         schedules { Update {} Startup {} }
///     }
/// }
/// ```
pub use sekaio_macros::compose;
pub use sekaio_macros::{async_task, system, Component, Event, Resource, Schedule};
pub use sekaio_runtime::*;

pub mod prelude {
    pub use crate::{
        async_task, compose, system, App, AppRunExt, Component, Definition, Entity, Event,
        PostUpdate, PreUpdate, Resource, Runtime, Schedule, ScheduleLabel, Startup, System, Update,
        World, WorldEventExt,
    };
    #[cfg(feature = "async")]
    pub use crate::{AsyncRuntime, AsyncRuntimeHandle, Reply};
    #[cfg(feature = "inspector")]
    pub use crate::{
        FrameInspection, Inspect, InspectorCommand, InspectorError, InspectorExt, InspectorHandle,
        InspectorReply,
    };
}

#[cfg(all(unix, feature = "debug-ipc"))]
pub mod debug;
