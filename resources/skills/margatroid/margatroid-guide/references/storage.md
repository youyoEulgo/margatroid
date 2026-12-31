# Conversation memory, snapshots and data recovery

## Select the right memory operation

Start with the target Agent and the intended outcome. For a read-only question use **Advanced → Context**. For a point-in-time copy use **Snapshots**. For shorter model input use **Compact context**. Project files use project backups or version control.

### Read the built-in Assistant

Enter one expression in **Message expression** and choose **Evaluate** (`recent` uses Reload). Use the relevant rows, keeping sensitive content local.

| Goal | Expression |
| --- | --- |
| Last five recent messages | `recent[len-5:len]` |
| Latest 50 visible rows | `(history + compact + recent)[len-50:len]` |
| Main inference input with the default system resource | `@message:margatroid/assistant-soul:dev + compact + compact_saved + recent` |

`history` holds archived originals, `compact` the latest summary and `compact_saved` the retained suffix already present in display history. A custom Driver defines its own Blocks.

### Save or restore

1. In **Advanced → Snapshots**, choose a unique optional name such as `readme`. Select **Snapshot** and record the actual positive ID and filename from the list.
2. For restore, wait for active work to finish. Confirm the exact Agent, ID and scope with the user: **all its Blocks** switch together. Project files, configuration overrides, model usage and running tasks keep their own state.
3. Choose **Restore** on the matching row and confirm the ID. Verify the conversation tail and snapshot list. The former timeline becomes another snapshot. Resolve an uncertain outcome by rereading the list and messages first.

### Compact

The built-in Assistant defaults to `compaction.threshold = 0.8` and `keep_messages = 16`. It counts user and assistant messages and keeps related tool groups together. Manual compaction via **+ → Compact context** uses a model request. A valid summary triggers a snapshot and Block reorganization. Inspect `compact` or expand **Compact**. `No earlier context to compact` means the retained suffix already covers the eligible conversation.

## Trace a message or recover data

Start with the requested scope: a message version, project file, node setting or entire installation. Get explicit authorization for private reads, copying, downtime and restores. Preserve the current environment separately and use consistent offline copies for inspection. Keep credentials and message bodies local.

### Map paths and references

The service's startup `data directory` identifies `MARGATROID_DATA` (defaults to the resource root for source installs, `%APPDATA%\Margatroid` for packaged Windows). For `/project/counter`, the workspace registration is `workspaces/project/workspace.sqlite`; ordinary node files are in `workspaces/project/agents/normal/counter/`. The v12 `state.sqlite` stores a private JSON merge patch in `agent_config.patch`. Each open applies it to current Driver defaults. Edit effective TOML via the configuration API, not the node directory. Only field changes persist, not comments or formatting.

Check `state.sqlite` via `PRAGMA user_version` (current: 12). Never edit the version manually. An incompatible Agent will not start. For a stopped normal Agent use **… → Upgrade database** or **Upgrade and start**. The workspace retains a pre-upgrade backup in `backups/`. Newer versions require a newer host.

Explicitly upgrading a v11 database compares the old node `setting.toml` (if present) with Driver defaults and stores the differences. The file remains but is no longer used. Eligible workspace introductions migrate to `agent_introduce` in `initialization.custom`. Other keys stay in the `legacy_agent_data` configuration table as original JSON strings, including `"null"`. Record the program version, project root and absolute Driver path.

`state.sqlite` stores immutable message pages plus snapshot mappings. `snapshots/@.sqlite` stores ordered Block indexes. Each named snapshot copies the complete index database, sharing this Agent's pool. Example: `recent=[1,2,3,4]`, `excerpt=[1,2]`. Replace the first recent message and only its pointer changes to page 5. Delete it and the pool still contains page 5. Restoring a snapshot archives the current index, then copies the saved index into the working position. A new message continues the existing pool. Disk cost includes old pages, media and copied indexes; compaction reduces model input.

On a stopped copy, from the node directory, inspect metadata first:

```bash
sqlite3 -readonly snapshots/@.sqlite 'SELECT name,inode FROM blocks ORDER BY inode;'
sqlite3 -readonly state.sqlite 'SELECT page_id,role FROM pages ORDER BY page_id;'
```

For inode 3, use `SELECT page_id FROM block_3 ORDER BY position;` against the chosen index. `position` can have gaps; logical index means zero-based rank. Execution reuses same-pool references, reconstructed Lua tables create fresh messages. Edit via `agent.block.read` on a registered connection and `agent.block.edit` using the same full read's version and index. Resolve `BlockConflict` by rereading. Page and index commits are separate; verify `CommitUnknown` before retry.

### Choose recovery

- Conversation: confirm full Agent address and positive snapshot ID via `agent.block.snapshots`. Wait for active work and confirm all-Block scope before `agent.block.restore`. Check the tail and the newly archived timeline. Usage and configuration overrides retain their own state.
- Project files: use the authorized project backup or version control at `project_root`.
- Installation: wait for full service shutdown, copy the entire application directory to protected storage, preserve the current directory, restore a matching copy at the original path with a compatible binary. Verify startup, workspace registrations, model settings, Agent address and latest rows. Test on a separate fixture first.
