use config_plugin::ConfigPlugin;
use inference_plugin::InferencePlugin;
use std::path::PathBuf;
use workspace_core::WorkspaceConfig;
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
    pub workspace: WorkspaceConfig,
}

/// Distinguishes workspaces draining for shutdown from those pending deletion.
#[derive(sekaio::Component)]
pub(crate) struct ApplicationDraining;
