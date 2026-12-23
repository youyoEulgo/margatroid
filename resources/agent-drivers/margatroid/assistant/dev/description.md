General-purpose Assistant Driver with persistent ordinary and temporary child Agents.

Use `agent.driver.send` with the Agent address and a JSON `value` for the Driver task. `{"type":"user","content":"Hello","data":[]}` starts a turn; `agent.message.send` maps ordinary messages to the same queue. A user message may include a `tag` object. `{"type":"compact"}` requests compaction. Unknown message types are ignored. The Driver finishes each turn, including tool calls and retries, before receiving the next item.

The model sees `compact + compact_saved + recent` after the system prompt. Display `history + compact + recent` instead. The summary inference carries `tag.compact = true`. Hide its temporary stream and show the saved summary as a collapsed Compact entry. After a successful summary the Driver snapshots all Blocks, replaces `compact_saved` with the retained suffix (including complete tool groups), appends the previous `compact + recent` to `history`, replaces `compact` with the summary and empties `recent`. The retained messages are already in the display history.

Driver state reports `idle`, `inference`, `toolcall`, `compact`, `retry` or `failed`. Input, inference and compaction errors are logged and sent as one-time `error` notifications, not conversation entries. After a recoverable failure the Driver waits for the next request. Unconfirmed commits and cleanup failures stop execution.

`setting.toml` declares Blocks, message resources, tools and wrappers. After selecting the execution wrapper, the Driver runs `initialization.custom` in order. Each entry specifies a tool alias and a JSON argument string, for example `{ tool = "list_dir", arguments = '{"path":"."}' }`. A failed initialization call stops startup before the Agent becomes ready.
