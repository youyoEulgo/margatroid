//! Public entry point. See the `counter` example for explicit assembly.
#![doc = include_str!("../docs/contracts.md")]
extern crate self as sekaio;

pub use sekaio_core::*;
pub use sekaio_macros::{async_task, compose, system, Component, Event, Resource, Schedule};

pub mod prelude {
    pub use crate::{
        async_task, compose, system, App, Component, Definition, Entity, Event, Resource, Schedule,
        ScheduleLabel, System, World,
    };
    #[cfg(feature = "inspector")]
    pub use crate::{FrameInspection, Inspect};
}
