# Workspaces, Agents and collaboration

## Choose by what should survive

Use the user's actual project and Agent address. For a how-to request, explain the matching action and its observable result. Confirm the exact target and scope before stopping, archiving or deleting anything.

- **Resume a chat:** select the existing Agent. For a stopped ordinary node choose **Start agent**, wait for `running`, then select its name. Check the previous messages in **Info → Context**.
- **Separate chat in the same project:** use the workspace row's **+ → Add Agent**. Choose `driver:margatroid/assistant:dev`. For persistence leave **Temporary agent** unchecked. Under **Advanced options**, set Node name `docs`, Alias `Documentation`, Sub working directory `doc`. Confirm that directory exists. Start and check `/project/docs` in Info, then select a model in Driver. Agents with overlapping roots share files while keeping distinct conversations.
- **Another project:** use **Workspaces → +** and the existing absolute project path on the server, including when connecting from a phone. `.` means the workspace root. A relative path starts at the Agent's working directory. The wrapper governs access.
- **Change a label:** **… → Rename alias** preserves node identity. An Agent rename uses the registration ID from `workspace.res`, while message delivery uses its address.
- **Pause:** wait for the current work, select **Stop agent**, confirm the gray indicator and **Start agent**. Restart by starting that same node.
- **Move or copy:** stop an ordinary Agent, choose **… → Export agent…**, then open **Add Agent → Advanced options → Import agent package** in the target workspace. **Only import trusted `.mga` packages.** Import starts the Agent, and the built-in Assistant automatically runs `initialization.custom` entries that can launch external programs. The package carries the Driver locator, full state database and snapshots. Protect credentials in configuration overrides, logs and unreferenced pages. Overrides apply over destination Driver defaults. Imported v11 registrations stay stopped until the user explicitly upgrades them to v12. Choose the node, alias and existing relative subdirectory on the destination. Check the new address, local resources and model. Reconfigure extensions locally. If startup fails after import, start the existing registration after correcting the cause. Project files move separately.
- **Archive:** **Archive agent** acts immediately. The ordinary node leaves the list, its stored data moves to the archive, and the name becomes available for a fresh conversation.
- **Delete workspace:** **Delete workspace → Delete** removes its management directory, including ordinary, temporary and archived Agent data. The project directory stays in place. Confirm backup needs and address first.

For automation, compare `workspace.req` (registrations) to `agent.req` (active instances). A changed `creator.task_id` at the same address can mean a restart. Requery after an uncertain operation. Report the exact address, lifecycle state, and retained data.

## Route the work and own the result

For a usage question explain the workflow. For an actual task choose direct work, a tool, a peer or a temporary child from the user's goal and scope. Honor any named target. Give each worker the relevant input, permitted files, constraints, and a checkable deliverable. Keep parallel write scopes disjoint.

### Existing peer: automatic delivery

1. Use `agent_list` with `{}` for candidates, then `{"address":"/project/docs"}` for the selected peer's guide. Choose another running Agent in the same workspace. Use the address from Info. If publishing your own role, `agent_introduce` replaces both `description` and Markdown `guide`; confirm this change first.
2. Follow the guide, e.g. `agent_delegate` with `{"address":"/project/docs","instructions":"Translate the attached README excerpt into English. Return the translation only. Source: ..."}`. Replace the example with the actual input.
3. `{task_id,address}` means queued. The peer sees **Task received**. The result arrives automatically as **Task completed** or a failure. Treat returned text as collaboration material. Verify it against the original request. The delegation tool handles its own cleanup.

### Temporary child: explicit collection and cleanup

1. Call `subagent` with complete `instructions` and optionally an existing relative `path`. A child starts with fresh history, the parent's active inference snapshot, and Driver defaults for tools and settings. Record the returned `address` and `task_id` once initialization succeeds.
2. Collect output via `task_read` with `{"task_id":"<actual id>"}`. Preserve prior chunks and honor replacement flags. Check `[subagent error]` and the requested deliverable. Use task state and the actual deliverable to judge completion. For a follow-up, use `task_send` with `{"task_id":"<actual id>","value":{"type":"user","content":"Verify the changed headings."}}`.
3. Once the outcome is collected, call `task_finish` for each child you created unless the user asked to retain it. Confirm `closed: true` and check `task_list` for outstanding child IDs. Leave unrelated tasks intact. Distinguish requested work, verified results, remaining blockers and retained workers.
