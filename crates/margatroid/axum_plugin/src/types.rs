use std::net::SocketAddr;

use axum::Router;
use sekaio::Event;
use sekaio_runtime_core::RuntimeEventSender;

use axum_core::{AxumError, AxumHandle};

pub(crate) struct AxumContext {
    pub router: Router,
    pub bind: SocketAddr,
    pub handle: AxumHandle,
    pub events: RuntimeEventSender,
    pub owner: Option<crate::handler::CompletionOwner>,
}

/// Reports the listener's actual local address after binding.
#[derive(Event)]
pub(crate) struct AxumStarted(pub SocketAddr);

pub(crate) struct AxumStopped;

pub(crate) struct AxumTaskError(pub AxumError);
/// Reports the HTTP server's result after tracked work has drained.
#[derive(Event)]
pub(crate) struct AxumFinished(pub Result<AxumStopped, AxumTaskError>);
