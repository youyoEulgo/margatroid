# Margatroid Driver UI

The Assistant Driver handles conversation, tool selection, and configuration. The `@` alias points to `../margatroid/src`.

```sh
(cd ../margatroid && bun install --frozen-lockfile)
bun run build
```

`install.sh` copies `dist/index.html` to
`$MARGATROID_HOME/agent-drivers/margatroid/assistant/dev/ui/index.html`.

## Runtime and saved settings

**Resources → Sandbox** switches the active wrapper through `agent.wrapper.set` and stores `execution.wrapper` for future starts. **No Sandbox** masks `execution.wrapper`, including any Driver default. Running tasks keep their launch settings. Saving updates the stored startup value; the selected wrapper stays active, and selecting it again retries the save.

**Advanced → Configuration** edits effective TOML (Driver defaults plus Agent overrides). Submit the full document with the last read revision. Only field changes persist; omitted fields are masked. Comments and formatting are discarded. A revision conflict requires copying the draft before reloading. Model and wrapper activation use their respective controls.

**Advanced → Context** edits or deletes a row in `recent` by block index and revision. A revision conflict requires reloading the block. Slices and combined expressions provide read-only previews.
