use std::net::SocketAddr;

use app_runtime_plugin::RuntimeEventSender;
use axum::Router;
use core_plugin::{Event, Resource};

use crate::{AxumError, AxumHandle};

pub(crate) struct AxumBind(pub SocketAddr);
impl Resource for AxumBind {}

pub(crate) struct AxumContext {
    pub router: Router,
    pub bind: SocketAddr,
    pub handle: AxumHandle,
    pub events: Option<RuntimeEventSender>,
    pub owner: Option<crate::handler::CompletionOwner>,
}

pub(crate) struct AxumStarted(pub SocketAddr);
impl Event for AxumStarted {}

pub(crate) struct AxumStopped;

pub(crate) struct AxumTaskError(pub AxumError);
pub(crate) struct AxumFinished(pub Result<AxumStopped, AxumTaskError>);
impl Event for AxumFinished {}
