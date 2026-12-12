function configure()
    return {timeout_ms = 0}
end

function execute(arguments, context)
    local subdriver = arguments.instructions ~= nil
    local function execute_command(address, text, parameters)
        local result = margatroid.mcl:execute(address, text, parameters)
        if result.Error then
            error(string.format("%s [MCL: %s; request_id: %s]", result.Error.message, text, result.Error.request_id), 2)
        end
        return result
    end
    local relative_work = arguments.path or "."
    assert(type(relative_work) == "string" and relative_work ~= "" and relative_work:sub(1, 1) ~= "/", "path must be relative")
    for part in relative_work:gmatch("[^/]+") do
        assert(part ~= "..", "path must remain inside the creator work directory")
    end
    local work_root = context.project_root
    assert(type(work_root) == "string" and work_root:sub(1, 1) == "/", "creator project_root must be absolute")
    if relative_work ~= "." then work_root = work_root:gsub("/+$", "") .. "/" .. relative_work end
    local config_path = context.resource_dir .. "/setting.toml"
    local agent = margatroid.agent:create({
        node_name = arguments.node_name,
        alias = arguments.alias,
        project_root = work_root,
        config_path = config_path,
        ui_path = context.resource_dir .. (subdriver and "/subagent-ui" or "/ui"),
    })
    local turn
    local pending_tool_results = 0
    local subdriver_finished = false
    local inference_sequence = 0

    local function command(text, arguments)
        return execute_command(agent.address, text, arguments)
    end

    local function settings()
        return command("CONFIG GET").Config
    end

    local function append_history(message)
        return command("EFFECT history_append ?", {{message}}).Array.Message[1]
    end

    local handle_error

    local function inference_tag(kind, previous, value)
        local tag = {}
        for key, value in pairs(previous or {}) do tag[key] = value end
        if tag.token == nil then
            inference_sequence = inference_sequence + 1
            tag.token = context.task_id .. ":inference:" .. inference_sequence
        end
        append_history({type = "tag", tag = {token = tag.token, [kind] = value or margatroid.data:decode("json", "{}")}})
        return tag
    end

    local function enqueue_inference(previous_tag)
        local tag = inference_tag("inference", previous_tag)
        local message = command("EFFECT inference (msg.instructions, session.conversation) ? ?", {turn or margatroid.data.null, tag}).Inference.message
        command("INJECT ? TO entry.pending[-1]", {{message}})
    end

    local function compaction_split(conversation, keep_messages)
        local count = 0
        for index = #conversation, 1, -1 do
            local kind = conversation[index].type
            if kind == "user" or kind == "assistant" then
                count = count + 1
                if count == keep_messages then return index end
            end
        end
        return 1
    end

    local function maybe_compact(message)
        if not message.usage then return false end
        local config = settings()
        local model = margatroid.agent:info(agent.address).model
        if type(model) ~= "table" then return false end
        local threshold = model.context_window_tokens * config.compaction.threshold
        if message.usage.input_tokens + message.usage.output_tokens < threshold then
            return false
        end
        local conversation = command("GET session.conversation").Array.Message
        return compaction_split(conversation, config.compaction.keep_messages) > 1
    end

    local function compact()
        local tag = inference_tag("compact")
        local config = settings()
        local conversation = command("GET session.conversation").Array.Message
        local split = compaction_split(conversation, config.compaction.keep_messages)
        if split == 1 then
            return {type = "error", tag = tag, message = "No earlier context to compact"}
        end

        local earlier = {}
        for index = 1, split - 1 do
            earlier[#earlier + 1] = conversation[index]
        end
        command("INJECT ? TO msg.compact_context", {earlier})
        command("INJECT compact TO msg.compact_prompt")
        return command("EFFECT inference (msg.instructions, msg.compact_context, msg.compact_prompt) ? ?", {margatroid.data.null, tag}).Inference.message
    end

    local function process_compaction(message)
        if message.type == "error" then
            handle_error(message, true)
            return false
        end
        message = append_history(message)
        if message.type ~= "assistant" or message.stop_reason ~= "completed"
            or not message.content or message.content == "" then
            handle_error({type = "error", tag = message.tag, message = "Compaction did not produce a completed non-empty summary"}, true)
            return false
        end

        local config = settings()
        local conversation = command("GET session.conversation").Array.Message
        local split = compaction_split(conversation, config.compaction.keep_messages)
        if split == 1 then
            handle_error({type = "error", tag = message.tag, message = "No earlier context to compact"}, true)
            return false
        end
        local replacement = {
            {type = "user", content = "Conversation checkpoint:\n" .. message.content}
        }
        for index = split, #conversation do
            replacement[#replacement + 1] = conversation[index]
        end
        command("EFFECT block_snapshot ?", {"session"})
        command("INJECT ? TO session.conversation", {replacement})
        command("INJECT soul TO msg.instructions")
        return true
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
            command("CONFIG SET ? ?", {"inference", inherited})
            config.inference = inherited
        end
        assert(config.inference == nil or type(config.inference) == "table", "inference configuration must be an object")
        if config.inference and next(config.inference) ~= nil then
            command("EFFECT model_set ?", {config.inference})
        end
        local initialization = config.initialization or {}
        for _, instruction in ipairs(initialization.default or {}) do command(instruction.command, instruction.arguments) end
        for _, instruction in ipairs(initialization.custom or {}) do command(instruction.command, instruction.arguments) end
        command("EFFECT sandbox_use ?", {config.sandbox})
        command("CONFIG SET ? ?", {"driver_task", {agent = context.agent_info and context.agent_info.address or assert(context.workspace.address), task_id = context.task_id}})
        if not subdriver then
            margatroid.tools:register({agent = agent.address, tools = {{
                alias = "subagent",
                description_path = context.resource_dir .. "/subagent-description.md",
                schema_path = context.resource_dir .. "/subagent.schema.json",
                script_path = context.resource_dir .. "/main.lua",
            }}})
        end
        command("EFFECT ready")
    end

    initialize()
    margatroid.task:return_result({address = agent.address, task_id = context.task_id})
    if subdriver then
        command("INJECT ? TO entry.pending[-1]", {{{type = "user", content = assert(context.arguments.instructions)}}})
    end

    local function finish_turn()
        command("EFFECT finish_turn")
        if subdriver then
            subdriver_finished = true
        end
    end

    handle_error = function(message, during_compaction)
        local function record_failure(failure)
            failure = append_history(failure)
            margatroid:log("warn", failure.message or "Inference failed", {
                code = failure.code, request_id = failure.request_id,
                details = failure.details, tag = failure.tag,
            })
            if subdriver then
                margatroid.task:append_output("[subagent error] " .. tostring(failure.message or "unknown error"))
            end
            return failure
        end
        local function retryable(failure)
            if failure.code == "Timeout" or failure.code == "RequestFailed"
                or failure.code == "ResponseIncomplete" then return true end
            local details = type(failure.details) == "table" and failure.details or {}
            if failure.code == "ResponseStatus" then
                local status = details.http_status
                return status == 408 or status == 425 or status == 429
                    or status == 500 or status == 502 or status == 503 or status == 504
            end
            if failure.code == "ResponseInvalid" then
                local temporary = {
                    server_is_overloaded = true, slow_down = true,
                    rate_limit_exceeded = true, server_error = true,
                    temporarily_unavailable = true,
                }
                return temporary[details.provider_code] == true or temporary[details.provider_type] == true
            end
            return false
        end

        message = record_failure(message)
        if during_compaction then
            inference_tag("failed", message.tag)
            return
        end
        pending_tool_results = 0
        local tag = message.tag
        local function fail_turn()
            inference_tag("failed", tag)
            finish_turn()
        end
        for attempt = 1, 5 do
            if message.code == "RequestBodyTooLarge" then
                if not process_compaction(compact()) then
                    fail_turn()
                    return
                end
            elseif not retryable(message) then
                fail_turn()
                return
            end

            margatroid:log("warn", "Retrying inference", {
                code = message.code, message = message.message,
                request_id = message.request_id, details = message.details,
                attempt = attempt, total = 5, delay_ms = 5000, tag = tag,
            })
            tag = inference_tag("retry", tag, {attempt = attempt, total = 5, delay_ms = 5000})
            local timer = margatroid.process:start("/bin/sleep", {"5"})
            local status = timer:wait()
            timer:close()
            if status.exit_code ~= 0 then
                margatroid:log("error", "Inference retry wait failed", {attempt = attempt, tag = tag})
                fail_turn()
                return
            end
            local response = command("EFFECT inference (msg.instructions, session.conversation) ? ?", {turn or margatroid.data.null, tag}).Inference.message
            if response.type ~= "error" then
                command("INJECT ? TO entry.pending[-1]", {{response}})
                return
            end
            message = record_failure(response)
        end
        margatroid:log("error", "Inference retries exhausted", {
            code = message.code, message = message.message,
            request_id = message.request_id, details = message.details,
            total = 5, tag = tag,
        })
        fail_turn()
    end

    local function inject_context(message)
        for _, item in ipairs(message.messages or {}) do
            item = append_history(item)
            command("INJECT ? TO session.conversation[-1]", {{item}})
        end
    end

    local function process_next()
        local message = command("GET entry.pending[0]").Array.Message[1]
        if not message then
            local source, value = margatroid:wait_any({
                wake = function() return margatroid:wait(agent.address) end,
                task = function() return margatroid.task:receive() end,
            })
            if source == "task" and type(value) == "table" and value.type == "compact" then
                process_compaction(compact())
            end
            return
        end
        command("INJECT [] TO entry.pending[0,1]")
        if message.type ~= "inject" and message.type ~= "error" then message = append_history(message) end

        if message.type == "inject" then
            inject_context(message)
        elseif message.type == "user" then
            command("INJECT ? TO session.conversation[-1]", {{message}})
            turn = command("EFFECT start_turn").Turn
            enqueue_inference()
        elseif message.type == "assistant" then
            if subdriver and type(message.content) == "string" and message.content ~= "" then
                margatroid.task:append_output(message.content)
            end
            if (message.content and message.content ~= "")
                or (message.reasoning and message.reasoning ~= "")
                or #(message.tool_calls or {}) > 0 then
                command("INJECT ? TO session.conversation[-1]", {{message}})
            end
            if #(message.tool_calls or {}) == 0 then
                if maybe_compact(message) then process_compaction(compact()) end
                finish_turn()
            else
                local results = command("EFFECT tool_call (session.conversation[-1].tool_calls) ?", {turn}).Array.Message
                pending_tool_results = #results
                command("INJECT ? TO entry.pending[-1]", {results})
                if maybe_compact(message) then process_compaction(compact()) end
            end
        elseif message.type == "error" then
            handle_error(message)
        elseif message.type == "tool_call" then
            command("INJECT ? TO session.conversation[-1]", {{message}})
            pending_tool_results = pending_tool_results - 1
            if pending_tool_results == 0 then
                enqueue_inference()
            end
        end
    end

    while true do
        if subdriver_finished then margatroid.task:receive() else process_next() end
    end
end
