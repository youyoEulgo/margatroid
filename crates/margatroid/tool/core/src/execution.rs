use crate::{ToolTaskHandle, ToolTaskInput, ToolTasks};
use sekaio::{Component, Entity};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Mutex;
/// Connects a Lua execution to its tool task, input stream, workspace and resource directory.
#[derive(Clone, Component)]
pub struct LuaExecutionTask {
    pub workspace: Entity,
    pub handle: ToolTaskHandle,
    pub tasks: ToolTasks,
    pub input: Arc<Mutex<ToolTaskInput>>,
    pub resource_dir: PathBuf,
}
