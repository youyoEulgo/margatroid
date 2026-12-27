use config_plugin::ConfigPlugin;
use inference_plugin::InferencePlugin;
use std::path::PathBuf;
use workspace_plugin::WorkspacePlugin;
#[derive(Clone, Debug)]
pub struct ApplicationOptions {
    pub resource_root: PathBuf,
    pub data_root: PathBuf,
    pub runner_path: PathBuf,
}
pub(crate) struct ApplicationParts {
    pub options: ApplicationOptions,
    pub config: ConfigPlugin,
    pub tool_limits: tool_core::ToolExecutionLimits,
    pub inference: InferencePlugin,
    pub workspace: WorkspacePlugin,
}

pub(crate) struct ApplicationDraining;
impl core_plugin::Component for ApplicationDraining {}
