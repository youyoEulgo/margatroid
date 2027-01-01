use crate::{DriverLuaVmInstance, DriverWakeSlot, LuaRuntimeError};
use sekaio::Component;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

pub type DriverReadySender = Arc<Mutex<Option<oneshot::Sender<Result<(), LuaRuntimeError>>>>>;

/// Tracks the owner's current Lua VM and its wake, readiness, cancellation and exit signals.
#[derive(Debug, Component)]
pub struct DriverLuaVm {
    pub instance: DriverLuaVmInstance,
    pub wake: Arc<Mutex<DriverWakeSlot>>,
    pub ready: DriverReadySender,
    pub ended: Option<oneshot::Receiver<Result<(), LuaRuntimeError>>>,
    pub cancel: CancellationToken,
}

/// Observes one actual execution; dropping the Agent session unlinks the monitor.
#[derive(Component)]
pub struct LuaAgentMonitor {
    unlink: Option<Box<dyn FnOnce() + Send + Sync>>,
}
impl LuaAgentMonitor {
    pub fn new(unlink: impl FnOnce() + Send + Sync + 'static) -> Self {
        Self {
            unlink: Some(Box::new(unlink)),
        }
    }
}
impl Drop for LuaAgentMonitor {
    fn drop(&mut self) {
        if let Some(unlink) = self.unlink.take() {
            unlink();
        }
    }
}
