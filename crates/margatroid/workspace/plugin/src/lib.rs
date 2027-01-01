mod handler;
mod system;
mod types;

pub use system::{
    archive_agent_system, create_workspace_system, delete_workspace_system, load_workspace_system,
    start_agent_system, start_workspace_system, upgrade_database_system,
};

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
