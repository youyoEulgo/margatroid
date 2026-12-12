# Margatroid Subagent UI

Read-only subagent interface loaded by the platform shell through `agent.ui`.

This project is copied from the Driver UI and keeps the same message rendering,
history, status and Activity behavior. The composer and every bottom-bar
control are removed; there is no send, upload, model selector, tool manager,
compaction action or advanced editor.

- Shared protocol/store/components: `../margatroid/src` (aliased as `@`)
- Entry: `src/main.ts` and `src/DriverApp.vue`
- Build: `bun run build`
- Output:
  - `../../resources/agent-drivers/margatroid/assistant/dev/subagent-ui/index.html`

The project reuses `../margatroid/node_modules` (created as a symlink by the build) so
Vue, Pinia and the shared modules resolve to one runtime copy. `ui/driver`
builds only the full Driver UI; this project builds only the assistant subagent UI
resource.
