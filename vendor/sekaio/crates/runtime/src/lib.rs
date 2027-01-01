//! Event-driven and fixed-rate frame loops for Sekaio applications.
//!
//! Start with the [`sekaio`](https://docs.rs/sekaio) crate.

mod driver;

pub use driver::{FrameDriver, Runtime};
pub use sekaio::runtime::*;

#[cfg(feature = "inspector")]
mod inspector;
#[cfg(feature = "inspector")]
pub use inspector::{
    InspectorBatch, InspectorCommand, InspectorError, InspectorHandle, InspectorReply,
    InspectorTick,
};

#[cfg(all(unix, feature = "debug-ipc"))]
pub mod debug;
