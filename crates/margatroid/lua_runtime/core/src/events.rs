use crate::{DriverLuaVmInstance, LuaEnvironment, LuaProgram, LuaRuntimeError};
use sekaio::{Entity, Event};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

pub type StartDriverLuaVmReply =
    Arc<Mutex<Option<oneshot::Sender<Result<DriverLuaVmInstance, LuaRuntimeError>>>>>;
pub type StopDriverLuaVmReply = Arc<Mutex<Option<oneshot::Sender<Result<(), LuaRuntimeError>>>>>;

/// Requests a driver VM for the supplied program and environment, with a reply on readiness or failure.
#[derive(Clone, Debug, Event)]
pub struct StartDriverLuaVm {
    pub owner: Entity,
    pub workspace: Entity,
    pub program: LuaProgram,
    pub environment: LuaEnvironment,
    pub reply: StartDriverLuaVmReply,
}

/// Requests cancellation and cleanup of a specific driver VM instance.
#[derive(Clone, Debug, Event)]
pub struct StopDriverLuaVm {
    pub instance: DriverLuaVmInstance,
    pub reply: StopDriverLuaVmReply,
}

/// Reports how a driver VM ended so the World can coordinate cleanup.
#[derive(Clone, Debug, Event)]
pub struct DriverLuaVmExited {
    pub instance: DriverLuaVmInstance,
    pub result: Result<(), LuaRuntimeError>,
}
