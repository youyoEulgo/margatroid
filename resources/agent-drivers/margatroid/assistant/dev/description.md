General-purpose Assistant Driver with persistent ordinary and temporary child Agents.

`agent.message.send` queues user messages in the temporary `pending` Block. The Driver finishes each turn, including tool calls and retries, before taking the next message. To supply context without starting a turn, append it directly to `conversation` through the host.

`setting.toml` declares Blocks, message resources, tools and wrappers. After selecting the execution wrapper, the Driver runs `initialization.custom` in order. Each entry specifies a tool alias and a JSON argument string, for example `{ tool = "list_dir", arguments = '{"path":"."}' }`. A failed initialization call stops startup before the Agent becomes ready.
