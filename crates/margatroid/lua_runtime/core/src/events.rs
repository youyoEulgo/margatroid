use crate::{DriverLuaVmInstance, LuaEnvironment, LuaProgram, LuaRuntimeError};
use sekaio::{Entity, Event};
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

pub type StartDriverLuaVmReply =
    Arc<Mutex<Option<oneshot::Sender<Result<DriverLuaVmInstance, LuaRuntimeError>>>>>;
pub type StopDriverLuaVmReply = Arc<Mutex<Option<oneshot::Sender<Result<(), LuaRuntimeError>>>>>;

#[derive(Clone, Debug, Event)]
pub struct StartDriverLuaVm {
    pub owner: Entity,
    pub workspace: Entity,
    pub program: LuaProgram,
    pub environment: LuaEnvironment,
    pub reply: StartDriverLuaVmReply,
}

#[derive(Clone, Debug, Event)]
pub struct StopDriverLuaVm {
    pub instance: DriverLuaVmInstance,
    pub reply: StopDriverLuaVmReply,
}

#[derive(Clone, Debug, Event)]
pub struct DriverLuaVmExited {
    pub instance: DriverLuaVmInstance,
    pub result: Result<(), LuaRuntimeError>,
}
