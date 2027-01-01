mod error;

pub use error::{AxumError, AxumErrorKind};

use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

use sekaio::Resource;
use tokio::sync::watch;
use tokio_util::{
    sync::CancellationToken,
    task::{task_tracker::TaskTrackerToken, TaskTracker},
};

#[derive(Clone)]
pub struct AxumLifetime {
    shutdown: CancellationToken,
    connections: TaskTracker,
}

impl AxumLifetime {
    pub async fn cancelled(&self) {
        self.shutdown.cancelled().await;
    }
    pub fn is_cancelled(&self) -> bool {
        self.shutdown.is_cancelled()
    }
    pub fn track(&self) -> AxumWorkGuard {
        AxumWorkGuard {
            _token: self.connections.token(),
        }
    }
}

pub struct AxumWorkGuard {
    _token: TaskTrackerToken,
}

/// Shares the HTTP server's bound address, shutdown signal, and completion result.
#[derive(Clone, Resource)]
pub struct AxumHandle {
    lifetime: AxumLifetime,
    address: Arc<RwLock<Option<SocketAddr>>>,
    completion: watch::Sender<Option<Result<(), AxumError>>>,
}

impl AxumHandle {
    pub fn new() -> Self {
        let (completion, _) = watch::channel(None);
        Self {
            lifetime: AxumLifetime {
                shutdown: CancellationToken::new(),
                connections: TaskTracker::new(),
            },
            address: Arc::new(RwLock::new(None)),
            completion,
        }
    }
    pub fn local_address(&self) -> Option<SocketAddr> {
        *self.address.read().unwrap()
    }
    pub fn lifetime(&self) -> AxumLifetime {
        self.lifetime.clone()
    }
    pub fn request_shutdown(&self) {
        self.lifetime.shutdown.cancel();
    }
    pub fn is_stopped(&self) -> bool {
        self.completion.borrow().is_some()
    }
    pub fn result(&self) -> Option<Result<(), AxumError>> {
        self.completion.borrow().clone()
    }
    pub async fn wait_stopped(&self) -> Result<(), AxumError> {
        let mut completion = self.completion.subscribe();
        loop {
            if let Some(result) = completion.borrow_and_update().clone() {
                return result;
            }
            if completion.changed().await.is_err() {
                return Err(AxumError::new(
                    AxumErrorKind::Cancelled,
                    "Axum completion channel closed",
                ));
            }
        }
    }
    pub fn publish_address(&self, address: SocketAddr) {
        *self.address.write().unwrap() = Some(address);
    }
    pub async fn drain_work(&self) {
        self.lifetime.connections.close();
        self.lifetime.connections.wait().await;
    }
    pub fn complete(&self, result: Result<(), AxumError>) {
        self.completion.send_if_modified(|current| {
            if current.is_some() {
                false
            } else {
                *current = Some(result);
                true
            }
        });
    }
}

impl Default for AxumHandle {
    fn default() -> Self {
        Self::new()
    }
}
