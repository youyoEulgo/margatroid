# Margatroid Subagent UI

The subagent view shows conversation history, status, and activity in read-only mode. The `@` alias points to `../margatroid/src`.

```sh
(cd ../margatroid && bun install --frozen-lockfile)
bun run build
```

`install.sh` copies `dist/index.html` to
`$MARGATROID_HOME/agent-drivers/margatroid/assistant/dev/subagent-ui/index.html`.
