General-purpose Assistant Driver for persistent Agents and temporary child Agents.

On startup, the main Assistant clears only `inference.model` if the saved route is absent locally. It starts without a model and keeps other inference settings for the next selection. Other activation errors stop startup.

The Driver’s `setting.toml` supplies defaults for Blocks, message resources, tools and wrappers. Startup merges the Agent’s saved overrides into these defaults. The Driver imports `[tools]` first, then only `[platform_tools.<family>]` for the local host. Unix uses `bash` and `bash_exec`; Windows uses `pwsh` and `pwsh_exec`. Only import trusted `.mga` packages: overrides can change platform tools and include secrets or custom initialization commands that run automatically. After selecting the wrapper, the Driver runs `initialization.builtin` and then `initialization.custom`, each in order. Each entry supplies a tool alias and a JSON argument string, for example `{ tool = "list_dir", arguments = '{"path":"."}' }`. A failed call stops startup. The Agent becomes ready after initialization succeeds.

`agent.driver.send` delivers a JSON `value` to the Driver. `agent.message.send` delivers ordinary user messages to the same queue. The Driver finishes the current turn, including tools and retries, before reading the next input.

- `{"type":"user","content":"Hello","data":[]}` starts a turn. The optional `tag` field holds a JSON object.
- `{"type":"continue"}` reuses the existing conversation. At dequeue, the Driver skips empty histories and histories ending in an assistant message with `stop_reason="completed"`. Otherwise it resumes inference and executes newly requested tools. Stopped generations retain partial text. A reasoning-only result leaves the conversation intact.
- `{"type":"compact"}` requests compaction. The Driver skips other message types.

The Driver imports `agent_introduce`, `agent_list` and `agent_delegate` by default. A host-provided task source identifies a delegation and determines the reply target. The Driver treats the request solely as another Agent's task and sets `tag.delegation` to `{source = source.agent, kind = "request"}`.

After the turn finishes successfully, the Driver sends the final completed assistant text to the source task. Recoverable failures, interruptions and missing answers produce a `failed` receipt. Delivery runs once and logs errors. Inputs with `source = nil`, including forwarded `completed` and `failed` results, start ordinary turns. Tags serve as metadata only.

`alarm` returns a task ID immediately. After the delay, the original creator receives one reminder with `tag.alarm = {task_id, seconds}` and no reply route. The reminder waits behind any current turn. Cancel a pending alarm with `task_finish`; stopping the Agent drops its alarms.

The model receives the system prompt followed by `compact + compact_saved + recent`. The UI displays `history + compact + recent`. Summary inference uses `tag.compact = true`. The UI displays the saved summary as a collapsed Compact entry and hides its temporary stream.

Summary requests use the same retry policy as ordinary inference: at most five additional attempts, five seconds apart, for `Timeout`, `RequestFailed`, `ResponseIncomplete`, or `ResponseStatus` and `ProviderError` with explicit retry advice. Each retry uses the same prefix and no turn ID. An oversized summary request does not trigger nested compaction. An invalid summary is not a transport failure: `InvalidCompactionSummary` reports the message kind, stop reason, content byte count and available usage without logging the summary text. Failed summary requests and rejected summaries leave the conversation unchanged.

After a successful summary the Driver snapshots all Blocks, saves the retained suffix and complete tool groups to `compact_saved`, appends the old `compact + recent` to `history`, replaces `compact` with the summary and clears `recent`.

The Driver appends each assistant tool request and its ordered results to `recent` together. A missing task target yields a failed tool result and inference continues. A fatal tool effect stops the Driver before publishing the group. Each append runs once because executed tools may already have changed external state.

Driver phases: `idle`, `inference`, `toolcall`, `compact`, `retry` and `failed`. Input, inference and compaction errors go to logs and one-time `error` notifications. The Driver awaits the next request after a recoverable failure. Unconfirmed commits and cleanup failures stop execution.
