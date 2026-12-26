function configure()
    return {timeout_ms = 0}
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
    local agent = margatroid.agent:create({
        node_name = argument.node_name,
        alias = argument.alias,
        project_root = work_root,
        config_path = resource_prefix .. "setting.toml",
        ui_path = resource_prefix .. (subdriver and "subagent-ui" or "ui"),
    })
    local turn

    local function checked(value, err)
        if err then error(err.message or tostring(err), 2) end
        return value
    end

    local function settings()
        local config = checked(margatroid.config:get())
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
            checked(margatroid.config:set("inference", inherited))
            config.inference = inherited
        end
        assert(config.inference == nil or type(config.inference) == "table", "inference configuration must be an object")
        local model = config.inference and config.inference.model
        if subdriver or (model ~= nil and model ~= "") then
            local ok, err = margatroid.inference:set_model(config.inference)
            -- A saved route belongs to the installation, not the conversation.
            if not subdriver and err and err.kind == "StateRejected" and err.message == "model route missing" then
                checked(margatroid.config:delete("inference.model"))
            else
                checked(ok, err)
            end
        end
        checked(margatroid.block:create(config.blocks))
        local function import_tools(tools)
            for alias, address in pairs(tools) do
                checked(margatroid.tools:import(address, alias))
            end
        end
        import_tools(config.tools)
        if config.platform_tools then
            import_tools(config.platform_tools[context.platform.family] or {})
        end
        for alias, address in pairs(config.wrappers) do
            checked(margatroid.tools:import_wrapper(address, alias))
        end
        checked(margatroid.tools:set_wrapper(config.execution.wrapper))
        for index, item in ipairs((config.initialization or {}).custom or {}) do
            local request = margatroid.message:from_table({{type = "assistant", tool_calls = {{
                id = "initialize-" .. index, tool_name = item.tool, arguments = item.arguments,
            }}}})
            local result = checked(request:run(margatroid.mcl:effect("toolcall")):unwrap())
            local reply = checked(result:to_table():unwrap())[1]
            assert(not reply.failed, reply.content)
        end
        if not subdriver then
            margatroid.tools:register({agent = agent.address, tools = {{
                alias = "subagent",
                description_path = resource_prefix .. "subagent-description.md",
                schema_path = resource_prefix .. "subagent.schema.json",
                script_path = resource_prefix .. "main.lua",
            }}})
        end
        checked(margatroid.agent:set_driver_state({phase = "idle"}))
        checked(margatroid.agent:ready())
    end

    local conversation = margatroid.mcl:expression("compact + compact_saved + recent")
    local archive = margatroid.mcl:expression("compact + recent")

    local function evaluate(expr)
        return checked(expr:eval():unwrap())
    end

    local function resource(address)
        return margatroid.mcl:expression("@" .. address)
    end

    local function phase(name)
        checked(margatroid.agent:set_driver_state({phase = name}))
    end

    local function report_failure(err)
        -- Do not continue writing state when the host cannot confirm an operation.
        if err.kind == "CommitUnknown" or err.kind == "CleanupFailed" then error(err.message, 2) end
        local details = err.details
        margatroid:log("warn", err.message, {
            code = err.kind, request_id = err.request_id, details = details,
        })
        checked(margatroid.agent:notify({type = "error", code = err.kind, message = err.message,
            request_id = err.request_id, details = details}))
        if subdriver then margatroid.task:append_output("[subagent error] " .. err.message) end
    end

    local function compaction_split(messages, keep)
        -- Only split before a prompt or assistant, never inside a tool result group.
        for index = messages:len() - 1, 0, -1 do
            local kind = messages[index]:kind()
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
        local summary, err = input:run(margatroid.mcl:effect("inference", {tag = {compact = true}})):unwrap()
        return summary, err, messages:slice(split, nil)
    end

    local function process_compaction(summary, err, retained)
        if summary then
            local content = summary:content()
            if summary:kind() ~= "assistant" or summary:stop_reason() ~= "completed" or not content or content == "" then
                err = {message = "Compaction did not produce a completed non-empty summary"}
            end
        end
        if err then
            report_failure(err)
            phase("failed")
            return false
        end
        checked(margatroid.block:snapshot())
        checked(margatroid.block:set("compact_saved", retained))
        checked(margatroid.block:append("history", evaluate(archive)))
        checked(margatroid.block:set("compact", summary))
        checked(margatroid.block:set("recent", margatroid.message:from_table({})))
        return true
    end

    local function retryable(err)
        if err.kind == "Timeout" or err.kind == "RequestFailed" or err.kind == "ResponseIncomplete" then return true end
        return (err.kind == "ResponseStatus" or err.kind == "ProviderError") and err.retryable == true
    end

    local function infer(tag)
        for attempt = 0, 5 do
            phase("inference")
            local input = evaluate(resource(settings().messages.soul) + conversation)
            local response, err = input:run(margatroid.mcl:effect("inference", {turn = turn, tag = tag})):unwrap()
            if response then return response end
            report_failure(err)
            if attempt == 5 then
                margatroid:log("error", "Inference retries exhausted", {
                    code = err.kind, message = err.message, request_id = err.request_id, details = err.details, total = 5,
                })
                break
            end
            if err.kind == "RequestBodyTooLarge" then
                if not process_compaction(compact()) then return nil end
            elseif not retryable(err) then break end
            margatroid:log("warn", "Retrying inference", {
                code = err.kind, message = err.message, request_id = err.request_id, details = err.details,
                attempt = attempt + 1, total = 5, delay_ms = 5000,
            })
            checked(margatroid.agent:set_driver_state({phase = "retry", attempt = attempt + 1, total = 5, delay_ms = 5000}))
            local timer = margatroid.process:start("/bin/sleep", {"5"})
            local status = timer:wait()
            timer:close()
            if status.exit_code ~= 0 then
                report_failure({message = "Inference retry wait failed"})
                break
            end
        end
        phase("failed")
    end

    local function append(message)
        checked(margatroid.block:append("recent", message))
    end

    -- Recheck the persisted tail at dequeue time, not a stale UI snapshot.
    local function can_continue()
        local messages = evaluate(margatroid.mcl:expression("history + compact + recent"))
        if messages:empty() then return false end
        local last = messages[-1]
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
                return margatroid.message:from_table({{
                    type = "user", content = content, data = user.data, tag = tag, extension = user.extension,
                }})
            end)
            if not valid then
                report_failure({kind = "InvalidInput", message = tostring(input)})
                phase("failed")
                return nil, "Invalid delegation input"
            end
            append(input)
        end
        turn = checked(margatroid.turn:start())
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
                local results = checked(message:run(margatroid.mcl:effect("toolcall", {turn = turn})):unwrap())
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
        checked(margatroid.turn:finish(turn))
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
