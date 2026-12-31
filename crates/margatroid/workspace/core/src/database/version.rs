use super::*;
use crate::AgentDatabaseInfo;

fn backup_file(source: &Path, dest: &Path) -> Result<(), WorkspaceError> {
    if !source.symlink_metadata().map_err(db_error)?.is_file() {
        return Err(error(K::StateRejected, "expected a regular backup source"));
    }
    let mut input = fs::File::open(source).map_err(db_error)?;
    let mut output = fs::File::create_new(dest).map_err(db_error)?;
    std::io::copy(&mut input, &mut output).map_err(db_error)?;
    output.sync_all().map_err(db_error)
}

impl WorkspaceDatabase {
    pub(super) fn database_info(&self, record: &WorkspaceAgent) -> AgentDatabaseInfo {
        let Ok(dir) = self.agent_directory(record) else {
            return AgentDatabaseInfo::default();
        };
        self.inspector
            .get()
            .map(|inspect| inspect(&dir))
            .unwrap_or_default()
    }

    /// The plugin supplies the storage schema policy. Workspace core owns only
    /// the registry and the lifetime of the versioned watch projection.
    pub fn install_database_inspector(
        &self,
        inspect: fn(&Path) -> AgentDatabaseInfo,
    ) -> Result<(), WorkspaceError> {
        let c = self.conn()?;
        let c = c.as_ref().unwrap();
        if self.inspector.set(inspect).is_ok() {
            self.publish_committed(read_metadata(c)?, read_agents(c)?);
        }
        Ok(())
    }

    /// Reject before dispatching any Driver code, even when the client has stale metadata.
    pub fn check_database_version(&self, record: &WorkspaceAgent) -> Result<(), WorkspaceError> {
        let info = self.database_info(record);
        if info.status != "compatible" {
            return Err(error(
                K::StateRejected,
                format!(
                    "Agent database {} (version {}, host {})",
                    info.status,
                    info.version
                        .map_or_else(|| "unknown".into(), |v| v.to_string()),
                    info.current_version
                ),
            ));
        }
        Ok(())
    }

    pub fn upgrade_database(
        &self,
        operation: &WorkspaceOperation,
        id: &str,
        from: i64,
        to: i64,
        upgrade: impl FnOnce(&Path, &Path, &str, &Path) -> Result<(), WorkspaceError>,
    ) -> Result<(), WorkspaceError> {
        self.validate_operation(operation)?;
        let record = self.agent_by_id(id)?;
        if record.category != AgentCategory::Normal
            || record.node_name.as_ref() != Some(&operation.key)
        {
            return Err(error(
                K::InvalidRequest,
                "upgrade requires the registered normal Agent",
            ));
        }
        self.ensure_startable(id)?;
        let info = self.database_info(&record);
        if info.version != Some(from)
            || info.current_version != to
            || info.status != "upgrade_required"
        {
            return Err(error(
                K::StateRejected,
                "database version changed or no supported upgrade path; refresh the workspace",
            ));
        }
        let dir = self.agent_directory(&record)?;
        let defaults = fs::read_to_string(record.tool_path.with_file_name("setting.toml"))
            .map_err(db_error)?;
        let legacy = dir.join("setting.toml");
        reject_symlinks(&legacy)?;
        let root = self.managed_directory().join("backups");
        reject_symlinks(&root)?;
        fs::create_dir_all(&root).map_err(db_error)?;
        require_directory(&root)?;
        let backup = tempfile::Builder::new()
            .prefix(&format!("{}-v{from}-", record.id))
            .tempdir_in(root)
            .map_err(db_error)?;
        // Snapshot indexes are immutable while stopped. Refuse unexpected entries rather
        // than silently backing up a live WAL or following links out of the Agent.
        let snapshots = dir.join("snapshots");
        require_directory(&snapshots)?;
        let indexes = backup.path().join("snapshots");
        fs::create_dir(&indexes).map_err(db_error)?;
        for item in fs::read_dir(snapshots).map_err(db_error)? {
            let item = item.map_err(db_error)?;
            if !item.file_type().map_err(db_error)?.is_file()
                || item.path().extension().is_none_or(|s| s != "sqlite")
            {
                return Err(error(
                    K::StateRejected,
                    "unexpected snapshot entry; ensure Agent is stopped",
                ));
            }
            backup_file(&item.path(), &indexes.join(item.file_name()))?;
        }
        if legacy.try_exists().map_err(db_error)? {
            backup_file(&legacy, &backup.path().join("setting.toml"))?;
        }
        #[cfg(unix)]
        for directory in [
            indexes.as_path(),
            backup.path(),
            backup.path().parent().unwrap(),
            self.managed_directory(),
        ] {
            fs::File::open(directory)
                .and_then(|f| f.sync_all())
                .map_err(db_error)?;
        }
        let saved = backup.path().join("state.sqlite");
        let result = upgrade(&dir.join("state.sqlite"), &legacy, &defaults, &saved);
        // Keep any published backup, including after a failed migration. Only
        // discard the temporary indexes when no state file was ever published.
        if result.is_ok() || saved.try_exists().unwrap_or(true) {
            let _ = backup.keep();
        }
        // Also refresh after an uncertain commit (rename succeeded but directory sync failed).
        let c = self.conn()?;
        let c = c.as_ref().unwrap();
        self.publish_committed(read_metadata(c)?, read_agents(c)?);
        result
    }
}
