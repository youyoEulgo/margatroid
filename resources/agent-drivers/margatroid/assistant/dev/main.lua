function configure()
    return {timeout_ms = 0}
end

function execute(argument)
    local context = margatroid.context
    local subdriver = argument.instructions ~= nil
    local relative_work = argument.path or "."
    assert(type(relative_work) == "string" and relative_work ~= "" and relative_work:sub(1, 1) ~= "/", "path must be relative")
    for part in relative_work:gmatch("[^/]+") do
        assert(part ~= "..", "path must remain inside the creator work directory")
    end
    local work_root = context.project_root
    assert(type(work_root) == "string" and work_root:sub(1, 1) == "/", "creator project_root must be absolute")
    if relative_work ~= "." then work_root = work_root:gsub("/+$", "") .. "/" .. relative_work end
    local agent = margatroid.agent:create({
        node_name = argument.node_name,
        alias = argument.alias,
        project_root = work_root,
        config_path = context.resource_dir .. "/setting.toml",
        ui_path = context.resource_dir .. (subdriver and "/subagent-ui" or "/ui"),
    })
    local turn
    local inference_sequence = 0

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
        if config.inference and next(config.inference) ~= nil then
            checked(margatroid.inference:set_model(config.inference))
        end
        for name, mode in pairs(config.blocks) do
            assert(mode == "temporary" or mode == "persistent", "invalid Block mode: " .. name)
            checked(margatroid.block:create(name, {temporary = mode == "temporary"}))
        end
        for alias, address in pairs(config.tools) do
            checked(margatroid.tools:import(address, alias))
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
            local reply = result:to_table()[1]
            assert(not reply.failed, reply.content)
        end
        checked(margatroid.config:set("driver_task", {
            agent = context.agent_info and context.agent_info.address or assert(context.workspace.address),
            task_id = context.task_id,
        }))
        if not subdriver then
            margatroid.tools:register({agent = agent.address, tools = {{
                alias = "subagent",
                description_path = context.resource_dir .. "/subagent-description.md",
                schema_path = context.resource_dir .. "/subagent.schema.json",
                script_path = context.resource_dir .. "/main.lua",
            }}})
        end
        checked(margatroid.agent:ready())
    end

    local conversation = margatroid.mcl:expression("conversation")

    local function evaluate(expr)
        return checked(expr:eval():unwrap())
    end

    local function resource(address)
        return margatroid.mcl:expression("@" .. address)
    end

    local function inference_tag(kind, tag, value)
        if not tag then
            inference_sequence = inference_sequence + 1
            tag = {token = context.task_id .. ":inference:" .. inference_sequence}
        end
        checked(margatroid.history:record({type = "tag", tag = {
            token = tag.token, [kind] = value or margatroid.data:decode("json", "{}"),
        }}))
        return tag
    end

    local function record_failure(err, tag)
        -- Do not continue writing state when the host cannot confirm an operation.
        if err.kind == "CommitUnknown" or err.kind == "CleanupFailed" then error(err.message, 2) end
        local details = err.details
        checked(margatroid.history:record({type = "error", code = err.kind, message = err.message,
            request_id = err.request_id, details = details, tag = tag}))
        margatroid:log("warn", err.message, {
            code = err.kind, request_id = err.request_id, details = details, tag = tag,
        })
        if subdriver then margatroid.task:append_output("[subagent error] " .. err.message) end
    end

    local function compaction_split(messages, keep)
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
        local tag = inference_tag("compact")
        local config = settings()
        local messages = evaluate(conversation)
        local split = compaction_split(messages, config.compaction.keep_messages)
        if split == 0 then
            return nil, {message = "No earlier context to compact"}, tag
        end
        local input = evaluate(resource(config.messages.soul)) + messages:slice(0, split)
            + evaluate(resource(config.messages.compact))
        local summary, err = input:run(margatroid.mcl:effect("inference", {tag = tag})):unwrap()
        return summary, err, tag, split
    end

    local function process_compaction(summary, err, tag, split)
        local content
        if summary then
            summary = checked(margatroid.history:append(summary))
            content = summary:content()
            if summary:kind() ~= "assistant" or summary:stop_reason() ~= "completed" or not content or content == "" then
                tag = summary:tag() or tag
                err = {message = "Compaction did not produce a completed non-empty summary"}
            end
        end
        if err then
            record_failure(err, tag)
            inference_tag("failed", tag)
            return false
        end
        local checkpoint = margatroid.message:from_table({{
            type = "user", content = "Conversation checkpoint:\n" .. content,
        }})
        -- Keep host injections received while the summary was being generated.
        checked(margatroid.block:snapshot("conversation"))
        local replacement = checkpoint + evaluate(conversation):slice(split, nil)
        checked(margatroid.block:set("conversation", replacement))
        return true
    end

    local function retryable(err)
        if err.kind == "Timeout" or err.kind == "RequestFailed" or err.kind == "ResponseIncomplete" then return true end
        return (err.kind == "ResponseStatus" or err.kind == "ProviderError") and err.retryable == true
    end

    local function infer(tag)
        tag = inference_tag("inference", tag)
        for attempt = 0, 5 do
            local input = evaluate(resource(settings().messages.soul) + conversation)
            local response, err = input:run(margatroid.mcl:effect("inference", {turn = turn, tag = tag})):unwrap()
            if response then return response end
            record_failure(err, tag)
            if attempt == 5 then
                margatroid:log("error", "Inference retries exhausted", {
                    code = err.kind, message = err.message, request_id = err.request_id, details = err.details, total = 5, tag = tag,
                })
                break
            end
            if err.kind == "RequestBodyTooLarge" then
                if not process_compaction(compact()) then break end
            elseif not retryable(err) then break end
            margatroid:log("warn", "Retrying inference", {
                code = err.kind, message = err.message, request_id = err.request_id, details = err.details,
                attempt = attempt + 1, total = 5, delay_ms = 5000, tag = tag,
            })
            inference_tag("retry", tag, {attempt = attempt + 1, total = 5, delay_ms = 5000})
            local timer = margatroid.process:start("/bin/sleep", {"5"})
            local status = timer:wait()
            timer:close()
            if status.exit_code ~= 0 then
                margatroid:log("error", "Inference retry wait failed", {attempt = attempt + 1, tag = tag})
                break
            end
        end
        inference_tag("failed", tag)
    end

    local function append(message)
        local recorded = checked(margatroid.history:append(message))
        checked(margatroid.block:append("conversation", recorded))
    end

    local function run_turn(user)
        append(user)
        turn = checked(margatroid.turn:start())
        while true do
            local message = infer()
            if not message then break end
            message = checked(margatroid.history:append(message))
            local content = message:content()
            local calls = message:has_tool_calls()
            if subdriver and content and content ~= "" then margatroid.task:append_output(content) end
            if calls or (content and content ~= "") or message:has_reasoning() or message:has_data() then
                checked(margatroid.block:append("conversation", message))
            end
            if calls then
                local results = checked(message:run(margatroid.mcl:effect("toolcall", {turn = turn})):unwrap())
                append(results)
            end
            if maybe_compact(message) then process_compaction(compact()) end
            if not calls then break end
        end
        checked(margatroid.turn:finish(turn))
        turn = nil
    end

    initialize()
    margatroid.task:return_result({address = agent.address, task_id = context.task_id})
    if subdriver then
        run_turn(margatroid.message:from_table({{type = "user", content = argument.instructions}}))
        while true do margatroid.task:receive() end
    end
    while true do
        local message = checked(margatroid.block:take("pending"))
        if message:empty() then
            local source, value = margatroid:wait_any({
                wake = function() return margatroid:wait(agent.address) end,
                task = function() return margatroid.task:receive() end,
            })
            if source == "task" and type(value) == "table" and value.type == "compact" then
                process_compaction(compact())
            end
        else
            run_turn(message)
        end
    end
end
