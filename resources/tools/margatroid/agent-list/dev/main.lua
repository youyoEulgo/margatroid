function configure()
    return { timeout_ms = 30000 }
end

function execute(argument)
    local context = margatroid.context
    local agents = margatroid.workspace:agents()
    local result = margatroid.data.null
    if not argument.address then
        table.sort(agents, function(a, b) return a.address < b.address end)
        result = { agents = agents }
    end
    for _, entry in ipairs(agents) do
        if not argument.address or argument.address == entry.address then
            local scope = { agent = entry.address }
            entry.self = entry.address == context.agent_info.address
            -- Closing members are still listed, but their storage is no longer readable.
            local function field(key)
                if entry.state == "closing" then return margatroid.data.null end
                return margatroid.agent:get_data(key, scope) or margatroid.data.null
            end
            entry.description = field("delegation.description")
            if argument.address then
                entry.guide = field("delegation.guide")
                result = entry
                break
            end
        end
    end
    margatroid.task:return_result(result)
    margatroid.task:finish(context.task_id)
end
