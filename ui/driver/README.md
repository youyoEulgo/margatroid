# Margatroid Driver UI

The Assistant Driver handles conversation, tool selection, and configuration. The `@` alias points to `../margatroid/src`.

```sh
(cd ../margatroid && bun install --frozen-lockfile)
bun run build
```

`install.sh` copies `dist/index.html` to
`$MARGATROID_HOME/agent-drivers/margatroid/assistant/dev/ui/index.html`.

## Runtime and saved settings

**Resources → Sandbox** switches the active wrapper through `agent.wrapper.set` and stores `execution.wrapper` for future starts. **No Sandbox** removes `execution.wrapper`. Running tasks keep their launch settings. Saving updates the stored startup value; the selected wrapper stays active, and selecting it again retries the save.

**Advanced → Configuration** saves the full `setting.toml` against the last read revision. A revision conflict requires copying the draft before reloading. Model and wrapper activation use their respective controls.

**Advanced → Context** edits or deletes a row in `recent` by block index and revision. A revision conflict requires reloading the block. Slices and combined expressions provide read-only previews.
