Connect to an MCP server over stdio or HTTP. This resource uses bin/mcp-client. Registration adds the discovered tools and a <alias_prefix>update tool to this Agent. The result contains the owner task_id and tool aliases. Keep the owner task running while using the tools.

alias_prefix defaults to mcp_. Unsupported bytes in remote names become underscores. Alias collisions fail the entire registration. To replace the connection and its startup entry, call the generated update tool with the complete new server parameters.

initialization.custom stores one entry per distinct registration tool alias and JSON argument string. If saving fails, the result reports session-only registration.
