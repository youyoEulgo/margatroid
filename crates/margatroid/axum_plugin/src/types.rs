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

#[derive(Event)]
pub(crate) struct AxumStarted(pub SocketAddr);

pub(crate) struct AxumStopped;

pub(crate) struct AxumTaskError(pub AxumError);
#[derive(Event)]
pub(crate) struct AxumFinished(pub Result<AxumStopped, AxumTaskError>);
