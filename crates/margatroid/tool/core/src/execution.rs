use crate::{ToolTaskHandle, ToolTaskInput, ToolTasks};
use core_plugin::{Component, Entity};
use std::{path::PathBuf, sync::Arc};
use tokio::sync::Mutex;
#[derive(Clone)]
pub struct LuaExecutionTask {
    pub workspace: Entity,
    pub handle: ToolTaskHandle,
    pub tasks: ToolTasks,
    pub input: Arc<Mutex<ToolTaskInput>>,
    pub resource_dir: PathBuf,
}
impl Component for LuaExecutionTask {}
