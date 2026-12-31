use std::net::SocketAddr;

use sekaio::RuntimeEventSender;
use axum::Router;
use sekaio::{Event, Resource};

use crate::{AxumError, AxumHandle};

#[derive(Resource)]
pub(crate) struct AxumBind(pub SocketAddr);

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
