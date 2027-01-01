//! Optional Tokio executor with explicit shutdown for Sekaio applications.
//!
//! Start with the [`sekaio`](https://docs.rs/sekaio) crate.

#[cfg(feature = "inspector")]
mod inspector;
mod runtime;

pub use runtime::{AsyncExecutorController, AsyncRuntime};
pub use sekaio::executor::{
    AsyncRuntimeError, AsyncRuntimeHandle, AsyncRuntimeSnapshot, AsyncRuntimeState, Reply,
};

#[cfg(test)]
mod tests;
