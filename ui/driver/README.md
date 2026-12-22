# Margatroid Driver UI

Central agent interface loaded by the platform shell through `agent.ui`.

- Shared protocol/store/components: `../margatroid/src` (aliased as `@`)
- Entry: `src/main.ts` and `src/DriverApp.vue`
- Build: `bun run build`
- Output: `../../resources/agent-drivers/margatroid/assistant/dev/ui/index.html`

The project reuses `../margatroid/node_modules` (created as a symlink by the build) so
Vue, Pinia and the shared modules resolve to one runtime copy.

Resources → Sandbox switches the active wrapper first (`agent.wrapper.set`). Only
after confirmation does Assistant save its own `execution.wrapper` key, or delete
the key for No Sandbox. Existing tasks keep their launch settings. A failed save
does not undo a confirmed switch. Selecting the same option can retry the choice.

Advanced → Configuration edits the current Agent's `setting.toml`, including
`initialization.custom`. Save validates TOML and checks the last read revision.
On conflict, copy the draft before reloading. Saving does not restart the Driver
or activate a model or wrapper. Keep `[execution]` even when omitting `wrapper`.

Advanced → Context reads `conversation` together with its revision. Select a row
to edit its text or JSON in place, or confirm deletion. The change affects live
context only. If the block changed, reload and select the row again. Slices and
combined expressions are read-only; their indices are not block positions.
