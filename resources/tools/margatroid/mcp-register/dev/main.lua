-- Author budgets, independent of the host's stricter execution limits.
local FRAME_BYTES = 128 * 1024 * 1024
local BUFFER_BYTES = FRAME_BYTES + 8192
local MAX_PENDING = 4096
local MAX_QUEUE = 4096
local QUEUE_BYTES = 2 * FRAME_BYTES

function configure(_, binding)
    if type(binding) == "table" and binding.kind == "mcp_tool" then
        return { api_version = 1, timeout_ms = 30000 }
    end
    return { api_version = 1, timeout_ms = 0 }
end

local function failure(message)
    return { ok = false, content = "MCP: " .. tostring(message) }
end

local function send_reply(task_id, response)
    local ok, err = pcall(function() return margatroid.task:send({agent = margatroid.context.task_address, task_id = task_id}, response, nil) end)
    -- Only an already removed B may be forgotten; all other errors are fatal.
    if not ok and not tostring(err):find("TaskMissing:", 1, true) then error(err) end
end

local function rpc_error(code, message)
    return { code = code, message = tostring(message) }
end

local function object(value)
    -- json_decode preserves the JSON object/array distinction when re-encoded.
    return type(value) == "table" and margatroid.data:encode("json", value):sub(1, 1) == "{"
end

local function json_equal(left, right)
    if left == margatroid.data.null or right == margatroid.data.null then return left == right end
    if type(left) ~= type(right) then return false end
    if type(left) ~= "table" then return left == right end
    local count = 0
    for key, value in pairs(left) do
        if not json_equal(value, right[key]) then return false end
        count = count + 1
    end
    local remaining = count
    for _ in pairs(right) do remaining = remaining - 1 end
    if remaining ~= 0 then return false end
    -- Nonempty arrays have numeric keys; JSON objects have string keys.
    -- Empty tables require the preserved JSON kind to distinguish [] from {}.
    return count ~= 0 or object(left) == object(right)
end

local function format_result(response)
    if response.error ~= nil then
        return failure(margatroid.data:encode("json", response.error))
    end
    local result = response.result
    if not object(result) or type(result.content) ~= "table" then
        return failure("invalid MCP call result: expected an object with content array")
    end
    local text, media = {}, {}
    for _, item in ipairs(result.content) do
        if type(item) ~= "table" then error("invalid MCP content item") end
        if item.type == "text" and type(item.text) == "string" then
            local mirrored = false
            if result.structuredContent ~= nil then
                local decoded, value = pcall(function() return margatroid.data:decode("json", item.text) end)
                mirrored = decoded and json_equal(value, result.structuredContent)
            end
            if not mirrored then text[#text + 1] = item.text end
        elseif (item.type == "image" or item.type == "audio") and type(item.data) == "string"
            and type(item.mimeType) == "string" and result.isError ~= true then
            if #item.data > 10 * 1024 * 1024 then return failure("Attachment exceeds 10 MiB Base64 limit") end
            local mime = item.mimeType
            if item.type == "audio" then
                if mime == "audio/mp3" then mime = "audio/mpeg" end
                if mime == "audio/x-wav" then mime = "audio/wav" end
                if mime ~= "audio/mpeg" and mime ~= "audio/wav" and mime ~= "audio/ogg"
                    and mime ~= "audio/flac" and mime ~= "audio/mp4" then
                    return failure("Unsupported audio format: " .. mime)
                end
            end
            media[#media + 1] = { media_type = mime, data = item.data }
        else
            -- Preserve resource/unknown content, and media on failed calls,
            -- in text: the host rejects media on failed result envelopes.
            text[#text + 1] = margatroid.data:encode("json", item)
        end
    end
    if result.structuredContent ~= nil then
        text[#text + 1] = margatroid.data:encode("json", result.structuredContent)
    end
    local envelope = { ok = result.isError ~= true, content = table.concat(text, "\n") }
    if #media > 0 then envelope.data = media end
    return envelope
end

local function call_remote(arguments, context, binding)
    if type(binding) ~= "table" or binding.kind ~= "mcp_tool"
        or type(binding.remote_tool) ~= "string" or type(binding.agent) ~= "string"
        or type(binding.task_id) ~= "string" then
        error("missing remote_tool binding")
    end
    margatroid.task:send({agent=binding.agent,task_id=binding.task_id}, {
        operation = "call", id = context.task_id, reply_to = context.task_id,
        tool = binding.remote_tool, arguments = arguments,
    }, nil)
    while true do
        local response = margatroid.task:receive()
        if type(response) == "table" and response.id == context.task_id then
            margatroid.task:return_result(format_result(response))
            return
        end
    end
end


local function startup_entries(builtin)
    local config = margatroid:current_agent():run(margatroid.execution.config:get())
    local key = builtin and "builtin" or "custom"
    local entries = config.initialization and config.initialization[key]
    if type(entries) ~= "table" or object(entries) then error("initialization." .. key .. " must be an array", 0) end
    return entries, "initialization." .. key
end

local function make_replay(register_alias, arguments)
    return {tool = register_alias, arguments = margatroid.data:encode("json", arguments)}
end

-- A restart may re-encode the same arguments with different JSON key order.
local function same_replay(item, replay)
    if item.tool ~= replay.tool then return false end
    if item.arguments == replay.arguments then return true end
    return json_equal(margatroid.data:decode("json", item.arguments),
        margatroid.data:decode("json", replay.arguments))
end

local function locate_replay(entries, binding)
    local found
    for index, item in ipairs(entries) do
        if same_replay(item, binding.replay)
            or (binding.previous_replay ~= nil and same_replay(item, binding.previous_replay)) then
            if found then error("multiple matching MCP startup registrations", 0) end
            found = index
        end
    end
    if not found then error("MCP startup registration is missing", 0) end
    return found
end

-- Only the saved registration entry is replaced; unrelated order and entries stay intact.
local function persist_registration(replay, replacing, builtin)
    -- Defaults are already saved. Only an explicit update pins an Agent override.
    if builtin and not replacing then return end
    local entries, path = startup_entries(builtin)
    if replacing then
        local index = locate_replay(entries, replacing)
        entries[index] = replay
    else
        for _, item in ipairs(entries) do
            if same_replay(item, replay) then return end
        end
        entries[#entries + 1] = replay
    end
    margatroid:current_agent():run(margatroid.execution.config:set(path, entries))
end

local function prepare_registration(arguments, context, state, binding)
    if type(context.agent_info) ~= "table" or type(context.agent_info.address) ~= "string" then
        error("MCP registration requires a calling Agent", 0)
    end
    if not object(arguments.server) then error("missing MCP server parameters", 0) end
    local server = arguments.server
    if server.transport == "stdio" then
        if type(server.command) ~= "string" or server.command == "" then error("missing MCP server command", 0) end
    elseif server.transport == "http" then
        if type(server.url) ~= "string" or server.url == "" then error("missing MCP server URL", 0) end
    else
        error("unsupported MCP transport", 0)
    end
    state.prefix = arguments.alias_prefix or "mcp_"
    if type(state.prefix) ~= "string" then error("invalid MCP alias prefix", 0) end
    state.update_schema = margatroid.data:decode("json", margatroid.files:read(context.resource_dir .. context.platform.separator .. "input.schema.json"))
    if not object(state.update_schema) then error("invalid MCP registration schema", 0) end
    if binding ~= nil then
        if type(binding) ~= "table" or binding.kind ~= "mcp_update"
            or binding.agent ~= context.agent_info.address
            or type(binding.task_id) ~= "string" or binding.task_id == ""
            or binding.task_id == context.task_id
            or type(binding.register_alias) ~= "string" or binding.register_alias == ""
            or not object(binding.replay) then
            error("invalid MCP update binding", 0)
        end
        state.builtin = binding.builtin
        local entries = startup_entries(state.builtin)
        local index = locate_replay(entries, binding)
        state.replacing = {replay = entries[index]}
        state.register_alias = binding.register_alias
    else
        state.builtin = (context.call_id or ""):match("^initialize%-builtin%-%d+$") ~= nil
        state.register_alias = context.alias
        if type(state.register_alias) ~= "string" or state.register_alias == "" then error("missing MCP registration alias", 0) end
    end
    state.replay = make_replay(state.register_alias, state.builtin and arguments or {server = server, alias_prefix = state.prefix})
    if binding ~= nil then
        margatroid.task:finish({agent = binding.agent, task_id = binding.task_id})
    end
end

local function register_server(arguments, context, state)
    local sep = context.platform.separator
    local client = context.platform.family == "windows" and "mcp-client.exe" or "mcp-client"
    local process = margatroid.process:start(context.resource_dir .. sep .. "bin" .. sep .. client, {})
    state.process = process
    local queue, queue_bytes = {}, 0
    local pending, pending_count = state.pending, 0
    local buffer, stderr_open = "", true
    local register_id = context.task_id
    local discovery = nil
    local registered = false
    local register_frame
    -- Empty Lua tables serialize as arrays. Construct the exact wire with JSON
    -- defaults explicitly, so args is [] while env/headers remain {}.
    local server = arguments.server
    if server.transport == "stdio" then
        register_frame = '{"id":' .. margatroid.data:encode("json", register_id)
            .. ',"operation":"register","server":{"transport":"stdio","command":'
            .. margatroid.data:encode("json", server.command) .. ',"args":'
            .. (server.args and margatroid.data:encode("json", server.args) or "[]") .. ',"env":'
            .. (server.env and margatroid.data:encode("json", server.env) or "{}") .. '}}\n'
    else
        register_frame = '{"id":' .. margatroid.data:encode("json", register_id)
            .. ',"operation":"register","server":{"transport":"http","url":'
            .. margatroid.data:encode("json", server.url) .. ',"headers":'
            .. (server.headers and margatroid.data:encode("json", server.headers) or "{}") .. '}}\n'
    end

    local function enqueue(frame)
        if #frame > FRAME_BYTES then return false, "request frame exceeds byte budget" end
        if #queue >= MAX_QUEUE or queue_bytes + #frame > QUEUE_BYTES then
            return false, "request write queue exceeds budget"
        end
        queue[#queue + 1] = { frame = frame }
        queue_bytes = queue_bytes + #frame
        return true
    end
    local queued, queue_error = enqueue(register_frame)
    if not queued then error(queue_error) end

    local function write_next()
        local entry = queue[1]
        if not entry then return end
        -- The process API retains a partially written frame across await_any
        -- cancellation. Keep the same queue head until that write completes.
        process:write(entry.frame)
        queue_bytes = queue_bytes - #entry.frame
        table.remove(queue, 1)
    end

    local function handle_response(response)
        if not object(response) or type(response.id) ~= "string"
            or ((response.result ~= nil) == (response.error ~= nil)) then
            error("invalid response frame: expected id and exactly one of result/error")
        end
        if response.error ~= nil and (not object(response.error)
            or type(response.error.message) ~= "string" or response.error.code == nil) then
            error("invalid response error frame")
        end
        if not registered and response.id == register_id then
            if discovery ~= nil then error("duplicate registration response") end
            discovery = response
        elseif pending[response.id] ~= nil then
            local reply_to = pending[response.id]
            pending[response.id] = nil
            pending_count = pending_count - 1
            send_reply(reply_to, response)
        else
            margatroid.task:append_output({ diagnostic = "ignored unknown or duplicate MCP response id", id = response.id })
        end
    end

    local function consume_stdout(chunk)
        if type(chunk.data) ~= "string" then error("invalid raw stdout read") end
        if #buffer + #chunk.data > BUFFER_BYTES then error("stdout buffer exceeds byte budget") end
        buffer = buffer .. chunk.data
        while true do
            local newline = buffer:find("\n", 1, true)
            if not newline then break end
            if newline > FRAME_BYTES then error("response frame exceeds byte budget") end
            local line = buffer:sub(1, newline - 1)
            buffer = buffer:sub(newline + 1)
            if line == "" then error("empty response frame") end
            local ok, response = pcall(function() return margatroid.data:decode("json", line) end)
            if not ok then error("invalid JSON response frame: " .. tostring(response)) end
            handle_response(response)
        end
        if #buffer >= FRAME_BYTES then error("response frame exceeds byte budget") end
        if chunk.eof then
            if #buffer > 0 then error("MCP client EOF with incomplete response frame") end
            error("MCP client stdout closed")
        end
    end

    local function inject_discovery()
        if discovery.error ~= nil then error(margatroid.data:encode("json", discovery.error), 0) end
        local result = discovery.result
        if not object(result) or type(result.tools) ~= "table"
            or margatroid.data:encode("json", result.tools):sub(1, 1) ~= "[" then
            error("invalid discovery result: expected tools array")
        end
        local prefix = state.prefix
        local update_alias = prefix .. "update"
        local definitions, aliases, seen = {}, {}, {[update_alias] = true}
        for _, tool in ipairs(result.tools) do
            if not object(tool) or type(tool.name) ~= "string" or tool.name == ""
                or not object(tool.inputSchema)
                or (tool.description ~= nil and type(tool.description) ~= "string") then
                error("invalid discovered tool definition")
            end
            local alias = prefix .. tool.name:gsub("[^A-Za-z0-9_-]", "_")
            if seen[alias] then error("discovered tool aliases collide: " .. alias) end
            seen[alias] = true
            aliases[#aliases + 1] = alias
            local description = tool.description
            if description == nil or description:match("^%s*$") then
                description = tool.name
            end
            definitions[#definitions + 1] = {
                alias = alias, description = description,
                script_path = context.resource_dir .. context.platform.separator .. "main.lua",
                input_schema = tool.inputSchema, lifetime = {agent = context.task_address, task_id = context.task_id},
                binding = { kind = "mcp_tool", remote_tool = tool.name,
                    agent = context.agent_info.address, task_id = context.task_id },
            }
        end
        aliases[#aliases + 1] = update_alias
        definitions[#definitions + 1] = {
            alias = update_alias,
            script_path = context.resource_dir .. context.platform.separator .. "main.lua",
            description = "Replace this MCP server connection with complete new server and alias_prefix parameters, and replace its saved startup registration. Closes the old server task before connecting the new one.",
            input_schema = state.update_schema, lifetime = {agent = context.task_address, task_id = context.task_id},
            binding = {kind = "mcp_update", agent = context.agent_info.address, builtin = state.builtin,
                task_id = context.task_id, register_alias = state.register_alias,
                replay = state.replay,
                previous_replay = state.replacing and state.replacing.replay or nil},
        }
        -- The host validates and commits the entire batch, including the updater.
        margatroid.tools:register({tools=definitions})
        registered = true
        local saved, save_error = pcall(persist_registration, state.replay, state.replacing, state.builtin)
        if saved then
            -- Keep the serving task alive after returning; aliases depend on it.
            margatroid.task:return_result('{"task_id":' .. margatroid.data:encode("json", context.task_id) .. ',"aliases":'
                .. (#aliases == 0 and "[]" or margatroid.data:encode("json", aliases)) .. '}')
        else
            margatroid.task:return_result(failure("Tools registered for this session, but startup registration was not saved: " .. tostring(save_error)
                .. "; serving task_id=" .. context.task_id))
        end
        state.returned = true
    end

    while true do
        local operations = {
            stdout = function() return process:read() end,
            exited = function() return process:wait() end,
        }
        if stderr_open then operations.stderr = function() return process:read_stderr() end end
        if #queue > 0 then operations.write = write_next end
        if registered then operations.input = function() return margatroid.task:receive() end end
        local source, value = margatroid:wait_any(operations)
        if source == "stdout" then
            consume_stdout(value)
        elseif source == "stderr" then
            -- Diagnostics are intentionally discarded, but always drained.
            stderr_open = not value.eof
        elseif source == "exited" then
            error("MCP client exited: " .. margatroid.data:encode("json", value))
        elseif source == "input" then
            if type(value) ~= "table" or value.operation ~= "call"
                or type(value.id) ~= "string" or type(value.reply_to) ~= "string"
                or type(value.tool) ~= "string" or not object(value.arguments) then
                error("invalid owner call message")
            end
            if pending[value.id] then error("duplicate pending call id") end
            local frame = margatroid.data:encode("json", { id = value.id, operation = "call",
                tool = value.tool, arguments = value.arguments }) .. "\n"
            local accepted, reason = false, "in-flight requests exceed budget"
            if pending_count < MAX_PENDING then accepted, reason = enqueue(frame) end
            if accepted then
                pending[value.id] = value.reply_to
                pending_count = pending_count + 1
            else
                send_reply(value.reply_to, { id = value.id,
                    error = rpc_error("budget_exceeded", reason) })
            end
        end
        if discovery and not registered then inject_discovery() end
    end
end

function execute(argument, binding)
    local context = margatroid.context
    local state = { pending = {}, returned = false }
    local ok, err = pcall(function()
        local kind = type(binding) == "table" and binding.kind or nil
        if binding == nil or kind == "mcp_update" then
            prepare_registration(argument, context, state, binding)
            register_server(argument, context, state)
        elseif kind == "mcp_tool" then
            call_remote(argument, context, binding)
            state.returned = true
        else
            error("unknown MCP binding kind", 0)
        end
    end)
    if not ok then
        -- Keep draining associations even if one reply fails. Only TaskMissing
        -- is swallowed by send_reply; other delivery failures are diagnosed.
        for id, reply_to in pairs(state.pending) do
            local sent, send_error = pcall(send_reply, reply_to,
                { id = id, error = rpc_error("disconnected", err) })
            state.pending[id] = nil
            if not sent then margatroid.task:append_output({ error = tostring(send_error) }) end
        end
        if not state.returned then margatroid.task:return_result(failure(err))
        else margatroid.task:append_output({ error = "MCP session ended: " .. tostring(err) }) end
    end
    -- Self finish never returns. Keep it outside pcall; host worker cleanup owns
    -- process termination and releases this task's dynamic aliases; already accepted
    -- calls are independent tasks and are not cancelled with those definitions.
    margatroid.task:finish(margatroid.task.self)
end
