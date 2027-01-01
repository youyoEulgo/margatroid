use std::net::SocketAddr;

use axum::Router;
use sekaio_runtime_core::RuntimeHandle;

use axum_core::AxumHandle;

pub(crate) struct AxumContext {
    pub router: Router,
    pub bind: SocketAddr,
    pub handle: AxumHandle,
    pub runtime: RuntimeHandle,
    pub owner: Option<crate::handler::CompletionOwner>,
}
