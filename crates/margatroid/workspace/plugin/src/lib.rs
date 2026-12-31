mod handler;
mod system;
mod types;
use app_runtime_plugin::RuntimePlugin;
use async_runtime_plugin::AsyncRuntimeHandle;
use core_plugin::{App, Plugin};
use std::path::PathBuf;
use workspace_core::WorkspaceConfig;

pub struct WorkspacePlugin {
    pub root: PathBuf,
}
impl Plugin for WorkspacePlugin {
    fn build(self, app: &mut App) {
        assert!(self.root.is_absolute(), "Workspace root must be absolute");
        assert!(
            !app.world().contains_resource::<WorkspaceConfig>(),
            "WorkspacePlugin already installed"
        );
        assert!(
            app.world().contains_resource::<AsyncRuntimeHandle>(),
            "AsyncRuntimePlugin required"
        );
        app.world_mut()
            .insert_resource(WorkspaceConfig { root: self.root });
        app.world_mut()
            .insert_resource(workspace_core::WorkspacePendingWork::default());
        app.add_system(
            RuntimePlugin::STARTUP,
            core_plugin::system(system::load_workspace_system).always(),
        )
        .add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(system::create_workspace_system)
                .on::<workspace_core::CreateWorkspace>(),
        )
        .add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(system::start_workspace_system)
                .on::<workspace_core::StartWorkspace>()
                .on::<types::WorkspaceWorkCompleted>(),
        )
        .add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(system::delete_workspace_system)
                .on::<types::WorkspaceCleanupResult>()
                .on::<workspace_core::DeleteWorkspace>(),
        )
        .add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(system::start_agent_system)
                .on::<workspace_core::StartWorkspaceAgent<
                    tool_core::ToolExecuteResponse,
                    tool_core::ToolError,
                >>(),
        )
        .add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(system::upgrade_database_system)
                .on::<workspace_core::UpgradeAgentDatabase>(),
        )
        .add_system(
            RuntimePlugin::UPDATE,
            core_plugin::system(system::archive_agent_system).on::<workspace_core::ArchiveAgent>(),
        );
    }
}

/// Attach the storage policy before publishing a workspace to clients.
pub fn install_database_inspector(
    database: &workspace_core::WorkspaceDatabase,
) -> Result<(), workspace_core::WorkspaceError> {
    database.install_database_inspector(|dir| {
        use storage_core::inspect_storage;
        use workspace_core::AgentDatabaseInfo;
        let Ok(info) = inspect_storage(&dir.join("state.sqlite")) else {
            return AgentDatabaseInfo {
                current_version: storage_core::SCHEMA_VERSION,
                ..Default::default()
            };
        };
        AgentDatabaseInfo {
            version: Some(info.version),
            current_version: info.current,
            status: if info.version == info.current {
                "compatible"
            } else if info.version > info.current {
                "newer"
            } else if info.can_upgrade {
                "upgrade_required"
            } else {
                "unsupported"
            }
            .into(),
        }
    })
}
