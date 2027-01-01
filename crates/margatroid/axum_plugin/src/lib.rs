mod handler;
mod system;
mod types;

use axum::Router;
use axum_core::AxumHandle;
use sekaio::Resource;
use std::net::SocketAddr;

pub use system::{axum_result_system, start_axum_system};

/// Holds the composed router until startup and requests shutdown on World drop.
#[derive(Resource)]
pub struct AxumServer {
    bind: SocketAddr,
    router: Option<Router>,
    handle: AxumHandle,
}

impl AxumServer {
    pub fn new(bind: SocketAddr, router: Router, handle: &AxumHandle) -> Self {
        Self {
            bind,
            router: Some(router),
            handle: handle.clone(),
        }
    }
}

impl Drop for AxumServer {
    fn drop(&mut self) {
        self.handle.request_shutdown();
    }
}
