mod handler;
mod system;
mod types;
use sekaio::{App, AsyncRuntimeHandle, Runtime};
use std::path::PathBuf;
use workspace_core::WorkspaceConfig;

pub struct WorkspacePlugin {
    pub root: PathBuf,
}
impl WorkspacePlugin {
    pub fn install(self, app: &mut App) {
        app.assert_configurable();
        assert!(self.root.is_absolute(), "Workspace root must be absolute");
        assert!(
            !app.world().contains_resource::<WorkspaceConfig>(),
            "WorkspacePlugin already installed"
        );
        assert!(
            app.world().contains_resource::<AsyncRuntimeHandle>(),
            "AsyncRuntime required"
        );
        app.world_mut()
            .insert_resource(WorkspaceConfig { root: self.root });
        app.world_mut()
            .insert_resource(workspace_core::WorkspacePendingWork::default());
        app.add_system(Runtime::STARTUP, system::load_workspace_system)
            .add_system(Runtime::UPDATE, system::create_workspace_system)
            .add_system(Runtime::UPDATE, system::start_workspace_system)
            .add_system(Runtime::UPDATE, system::delete_workspace_system)
            .add_system(Runtime::UPDATE, system::start_agent_system)
            .add_system(Runtime::UPDATE, system::upgrade_database_system)
            .add_system(Runtime::UPDATE, system::archive_agent_system);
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
