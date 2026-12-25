# Margatroid Driver UI

The Assistant Driver handles conversation, tool selection, and configuration. The `@` alias points to `../margatroid/src`.

```sh
(cd ../margatroid && bun install --frozen-lockfile)
bun run build
```

`install.sh` copies `dist/index.html` to
`$MARGATROID_HOME/agent-drivers/margatroid/assistant/dev/ui/index.html`.

## Runtime and saved settings

**Resources → Sandbox** switches the active wrapper via `agent.wrapper.set`, then saves `execution.wrapper` for future starts. Choosing **No Sandbox** removes the key. Running tasks keep their launch settings. If saving fails, the selected wrapper stays active. Select it again to retry the save.

**Advanced → Configuration** saves the full `setting.toml` against its last read revision. On conflict, copy the draft before reloading. Model and wrapper activation use their respective controls.

**Advanced → Context** edits or deletes a row in `recent` using its block index and revision. Reload the block after a revision conflict. Slices and combined expressions provide read-only previews.
