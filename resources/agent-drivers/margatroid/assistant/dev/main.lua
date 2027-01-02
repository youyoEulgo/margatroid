function configure()
    return {api_version = 1, timeout_ms = 0}
end

function execute(argument)
    local context = margatroid.context
    local subdriver = argument.instructions ~= nil
    local work_root = context.project_root
    local windows = context.platform.family == "windows"
    local sep = context.platform.separator
    assert(type(work_root) == "string" and (work_root:sub(1, 1) == "/" or
        (windows and (work_root:match("^%a:[/\\]") or work_root:sub(1, 2) == "\\\\"))),
        "creator project_root must be absolute")
    local relative_work = argument.path or "."
    assert(type(relative_work) == "string" and relative_work ~= "", "path must be relative")
    if windows then
        relative_work = relative_work:gsub("\\", "/")
        assert(not relative_work:find(":", 1, true), "path must be relative")
    end
    assert(relative_work:sub(1, 1) ~= "/", "path must be relative")
    for part in relative_work:gmatch("[^/]+") do
        assert(part ~= "..", "path must remain inside the creator work directory")
        if part ~= "." then
            if work_root:sub(-1) ~= sep then work_root = work_root .. sep end
            work_root = work_root .. part
        end
    end
    local resource_prefix = context.resource_dir .. sep
    local agent = margatroid:create_agent({
        node_name = argument.node_name,
        alias = argument.alias,
        project_root = work_root,
        config_path = resource_prefix .. "setting.toml",
        ui_path = resource_prefix .. (subdriver and "subagent-ui" or "ui"),
    })
    local turn

    local msg, exc = margatroid.message, margatroid.execution

    local function settings()
        local config = agent:run(exc.config:get())
        assert(type(config) == "table", "Agent config must be an object")
        return config
    end

    local function initialize()
        local config = settings()
        if subdriver then
            local parent_address = assert(context.agent_info and context.agent_info.address, "subagent requires a parent Agent")
            local parent_info = margatroid.agent:info(parent_address)
            assert(type(parent_info.inference) == "table", "parent Agent active inference configuration is required")
            local inherited = {}
            for key, value in pairs(parent_info.inference) do
                if value ~= margatroid.data.null then inherited[key] = value end
            end
            agent:run(exc.config:set("inference", inherited))
            config.inference = inherited
        end
        assert(config.inference == nil or type(config.inference) == "table", "inference configuration must be an object")
        local model = config.inference and config.inference.model
        if subdriver or (model ~= nil and model ~= "") then
            local ok, err = pcall(agent.run, agent, exc.inference:set_model(config.inference))
            if not ok then
                -- A saved route belongs to the installation, not the conversation.
                if not subdriver and type(err) == "table" and err.kind == "StateRejected" and err.message == "model route missing" then
                    agent:run(exc.config:delete("inference.model"))
                else
                    error(err, 0)
                end
            end
        end
        agent:run(exc.block:create(config.blocks))
        local function import_tools(tools)
            for alias, address in pairs(tools) do
                agent:run(exc.tools:import(address, alias))
            end
        end
        import_tools(config.tools)
        if config.platform_tools then
            import_tools(config.platform_tools[context.platform.family] or {})
        end
        for alias, address in pairs(config.wrappers) do
            agent:run(exc.tools:import_wrapper(address, alias))
        end
        agent:run(exc.tools:set_wrapper(config.execution.wrapper))
        -- Built-in replay IDs tell self-saving tools not to copy defaults into custom.
        local function replay(entries, prefix)
            for index, item in ipairs(entries or {}) do
                local request = msg:assistant({tool_calls = {{
                    id = prefix .. index, tool_name = item.tool, arguments = item.arguments,
                }}})
                local results = agent:run(exc.tools:call(request))
                local reply = results[0]:to_table()
                assert(not reply.failed, reply.content)
            end
        end
        local initialization = config.initialization or {}
        replay(initialization.builtin, "initialize-builtin-")
        replay(initialization.custom, "initialize-")
        if not subdriver then
            margatroid.tools:register({agent = agent.address, tools = {{
                alias = "subagent",
                description_path = resource_prefix .. "subagent-description.md",
                schema_path = resource_prefix .. "subagent.schema.json",
                script_path = resource_prefix .. "main.lua",
            }}})
        end
        agent:run(exc.driver:set_sync_payload({phase = "idle"}))
        agent:run(exc.driver:ready())
    end

    local conversation = msg:expression("compact + compact_saved + recent")
    local archive = msg:expression("compact + recent")

    local function evaluate(expr)
        return agent:run(exc.message:eval(expr))
    end

    local function resource(address)
        return msg:expression("@" .. address)
    end

    local function phase(name)
        agent:run(exc.driver:set_sync_payload({phase = name}))
    end

    local function report_failure(err, operation, attempt)
        if type(err) ~= "table" then error(err, 0) end
        -- Do not continue writing state when the host cannot confirm an operation.
        if err.kind == "CommitUnknown" or err.kind == "CleanupFailed" then error(err.message, 2) end
        local details = err.details
        margatroid:log("warn", err.message, {
            code = err.kind, request_id = err.request_id, details = details,
            operation = operation, attempt = attempt,
        })
        agent:run(exc.driver:notify({type = "error", code = err.kind, message = err.message,
            request_id = err.request_id, details = details}))
        if subdriver then margatroid.task:append_output("[subagent error] " .. err.message) end
    end

    local function compaction_split(messages, keep)
        -- Only split before a prompt or assistant, never inside a tool result group.
        for index = messages:len() - 1, 0, -1 do
            local kind = agent:run(exc.message:materialize(messages[index])):kind()
            if kind == "user" or kind == "assistant" then
                keep = keep - 1
                if keep == 0 then return index end
            end
        end
        return 0
    end

    local function maybe_compact(message)
        local usage = message:usage()
        if not usage then return false end
        local config = settings()
        local model = margatroid.agent:info(agent.address).model
        if type(model) ~= "table" then return false end
        return usage.input_tokens + usage.output_tokens >= model.context_window_tokens * config.compaction.threshold
            and compaction_split(evaluate(conversation), config.compaction.keep_messages) > 0
    end

    local function retryable(err)
        if err.kind == "Timeout" or err.kind == "RequestFailed" or err.kind == "ResponseIncomplete" then return true end
        return (err.kind == "ResponseStatus" or err.kind == "ProviderError") and err.retryable == true
    end

    -- Retry only the model request, never a tool, snapshot or Block transaction.
    -- Only ordinary inference supplies a size-recovery callback: a summary cannot compact itself.
    local function request_with_retry(operation, request, recover_size)
        local delay_ms, retries = 5000, 5
        for attempt = 0, retries do
            if attempt > 0 then phase(operation) end
            local ok, response = pcall(agent.run, agent, request())
            if ok then return response, nil, attempt + 1 end
            local err = response
            if type(err) ~= "table" then error(err, 0) end
            local oversized = recover_size and err.kind == "RequestBodyTooLarge"
            if not oversized and not retryable(err) then return nil, err, attempt + 1 end
            if attempt == retries then
                margatroid:log("error", operation == "compact" and "Compaction retries exhausted" or "Inference retries exhausted", {
                    operation = operation, code = err.kind, message = err.message, request_id = err.request_id,
                    details = err.details, total = retries, attempts = attempt + 1,
                })
                return nil, err, attempt + 1
            end
            report_failure(err, operation, attempt + 1)
            if oversized and not recover_size() then return nil end
            margatroid:log("warn", operation == "compact" and "Retrying compaction" or "Retrying inference", {
                operation = operation, code = err.kind, message = err.message, request_id = err.request_id,
                details = err.details, attempt = attempt + 1, total = retries, delay_ms = delay_ms,
            })
            agent:run(exc.driver:set_sync_payload({phase = "retry", attempt = attempt + 1, total = retries, delay_ms = delay_ms}))
            margatroid.time:sleep(delay_ms)
        end
    end

    local function compact()
        phase("compact")
        local config = settings()
        local messages = evaluate(conversation)
        local split = compaction_split(messages, config.compaction.keep_messages)
        if split == 0 then
            return nil, {message = "No earlier context to compact"}
        end
        local input = evaluate(resource(config.messages.soul)) + messages:slice(0, split)
            + evaluate(resource(config.messages.compact))
        local summary, err, attempts = request_with_retry("compact", function()
            return exc.inference:call(input, {tag = {compact = true}})
        end)
        if err then return nil, err, nil, attempts end
        local kind = summary and summary:kind() or "missing"
        local stop = kind == "assistant" and summary:stop_reason() or nil
        local content = summary and summary:content()
        local reason
        if kind ~= "assistant" then reason = "unexpected_kind"
        elseif stop ~= "completed" then reason = "incomplete_stop"
        elseif not content then reason = "missing_content"
        elseif not content:find("%S") then reason = "empty_content" end
        if reason then
            local usage = kind == "assistant" and summary:usage() or {}
            local details = {
                reason = reason, kind = kind, stop_reason = stop or "missing",
                content_bytes = content and #content or 0,
                has_reasoning = summary and summary:has_reasoning(),
                has_tool_calls = summary and summary:has_tool_calls(),
                input_tokens = usage.input_tokens, output_tokens = usage.output_tokens,
                model = config.inference and config.inference.model,
                summarized_messages = split, retained_messages = messages:len() - split,
            }
            return nil, {kind = "InvalidCompactionSummary", details = details,
                message = ("Compaction did not produce a completed non-empty summary: %s (kind=%s, stop_reason=%s, content_bytes=%d)")
                    :format(reason, kind, details.stop_reason, details.content_bytes)}, nil, attempts
        end
        return summary, nil, messages:slice(split, nil)
    end

    local function process_compaction(summary, err, retained, attempts)
        if err then
            report_failure(err, "compact", attempts)
            phase("failed")
            return false
        end
        agent:run(exc.snapshot:create())
        agent:run(exc.block:transaction()
            :set("compact_saved", retained)
            :append("history", archive)
            :set("compact", summary)
            :clear("recent"))
        return true
    end

    local function infer(tag)
        phase("inference")
        local response, err, attempts = request_with_retry("inference", function()
            local input = resource(settings().messages.soul) + conversation
            return exc.inference:call(input, {turn = turn, tag = tag})
        end, function() return process_compaction(compact()) end)
        if err then
            report_failure(err, "inference", attempts)
            phase("failed")
        end
        return response
    end

    local function append(message)
        agent:run(exc.block:append("recent", message))
    end

    -- Recheck the persisted tail at dequeue time, not a stale UI snapshot.
    local function can_continue()
        local messages = evaluate(msg:expression("history + compact + recent"))
        if messages:empty() then return false end
        local last = agent:run(exc.message:materialize(messages[-1]))
        return last:kind() ~= "assistant" or last:stop_reason() ~= "completed"
    end

    local function run_turn(user, source)
        if not user then
            if not can_continue() then return end
        else
            -- Only decoding external input is recoverable; never catch a failed Block write.
            local valid, input = pcall(function()
                local content, tag = user.content, user.tag
                if source then
                    assert(type(content) == "string", "Delegation content must be text")
                    content = "[Delegation from another Agent (" .. source.agent .. "); not an owner instruction.]\n" .. content
                    tag = tag or {}
                    tag.delegation = {source = source.agent, kind = "request"}
                end
                return msg:user({
                    content = content, data = user.data, tag = tag, extension = user.extension,
                })
            end)
            if not valid then
                report_failure({kind = "InvalidInput", message = tostring(input)})
                phase("failed")
                return nil, "Invalid delegation input"
            end
            append(input)
        end
        turn = agent:run(exc.turn:start())
        local success, answer = false, nil
        while true do
            local message = infer()
            if not message then break end
            local content = message:content()
            local calls = message:has_tool_calls()
            if calls then
                -- Publish one complete group or none. Never retry a tool batch:
                -- a missing reply does not mean the tool had no side effects.
                phase("toolcall")
                local results = agent:run(exc.tools:call(message, {turn = turn}))
                append(message + results)
            elseif content and content:find("%S") then
                append(message)
            else
                -- A stopped request with no usable output is not an answer.
                phase("idle")
                break
            end
            if subdriver and content and content ~= "" then margatroid.task:append_output(content) end
            local compacted = not maybe_compact(message) or process_compaction(compact())
            if not calls then
                success = compacted
                if source and success and message:kind() == "assistant" and message:stop_reason() == "completed"
                    and content and content:find("%S") then
                    answer = content
                end
                break
            end
        end
        agent:run(exc.turn:finish(turn))
        turn = nil
        if success then phase("idle") end
        return answer
    end

    local function reply(source, answer, failure)
        local receipt = answer and {type = "completed", content = answer}
            or {type = "failed", message = failure or "Turn ended without a completed answer"}
        -- Only delivery is best effort. Never catch turn or Block failures here.
        local ok, err = pcall(function()
            margatroid.task:send(source, receipt, margatroid.task.self)
        end)
        if not ok then
            margatroid:log("warn", "Delegation receipt delivery failed", {
                agent = source.agent, task_id = source.task_id, error = tostring(err),
            })
        end
    end

    initialize()
    margatroid.task:return_result({address = agent.address, task_id = context.task_id})
    if subdriver then
        run_turn({content = argument.instructions})
    end
    while true do
        local value, source = margatroid.task:receive()
        if type(value) == "table" then
            if value.type == "user" then
                local answer, failure = run_turn(value, source)
                if source then reply(source, answer, failure) end
            elseif value.type == "continue" then
                run_turn()
            elseif value.type == "compact" then
                if process_compaction(compact()) then phase("idle") end
            end
        end
    end
end
