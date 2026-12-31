function configure()
    return { api_version = 1, timeout_ms = 30000 }
end

local function query(entries, detail)
    local pending = {}
    for _, entry in ipairs(entries) do
        if entry.state ~= "closing" then
            local address = entry.address
            local ok, tasks = pcall(function() return margatroid.task:list(address) end)
            if ok then
                for _, task in ipairs(tasks) do
                    if task.tool_name == "agent_introduce" then
                        local target = { agent = address, task_id = task.task_id }
                        if pcall(function()
                            margatroid.task:send(target, { type = "introduction", detail = detail }, margatroid.task.self)
                        end) then
                            pending[address] = pending[address] or { entry = entry, ids = {} }
                            pending[address].ids[task.task_id] = true
                        end
                    end
                end
            end
        end
    end
    while next(pending) do
        local reply, source = margatroid.task:receive()
        local request = source and pending[source.agent]
        if request and request.ids[source.task_id] and type(reply) == "table"
            and type(reply.description) == "string" and (not detail or type(reply.guide) == "string") then
            request.entry.description = reply.description
            if detail then request.entry.guide = reply.guide end
            pending[source.agent] = nil
        end
    end
    return true
end

function execute(argument)
    local context = margatroid.context
    local agents = margatroid.workspace:agents()
    local detail = argument.address ~= nil
    local result = margatroid.data.null
    if not detail then
        table.sort(agents, function(a, b) return a.address < b.address end)
        result = { agents = agents }
    end
    for _, entry in ipairs(agents) do
        if not detail or argument.address == entry.address then
            entry.self = entry.address == context.agent_info.address
            entry.description = margatroid.data.null
            if detail then
                entry.guide = margatroid.data.null
                result = entry
                break
            end
        end
    end
    -- One deadline for all peers, including services that vanish after send.
    if result ~= margatroid.data.null then
        margatroid:wait_any({
            replies = function() return query(detail and { result } or agents, detail) end,
            timeout = function() margatroid.time:sleep(1500) return true end,
        })
    end
    margatroid.task:return_result(result)
    margatroid.task:finish({ agent = context.agent_info.address, task_id = context.task_id })
end
