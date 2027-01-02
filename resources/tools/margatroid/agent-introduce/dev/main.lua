function configure()
    return { api_version = 1, timeout_ms = 0 }
end

local function registrations()
    local config = margatroid:current_agent():run(margatroid.execution.config:get())
    local custom = config.initialization and config.initialization.custom
    assert(type(custom) == "table" and margatroid.data:encode("json", custom):sub(1, 1) == "[",
        "initialization.custom must be an array")
    return custom
end

local function persist(alias, argument)
    local custom = registrations()
    local first, changed
    for i = #custom, 1, -1 do
        if custom[i].tool == alias then
            if first then
                table.remove(custom, first)
                changed = true
            end
            first = i
        end
    end
    if first and not changed then
        local old = margatroid.data:decode("json", custom[first].arguments)
        if old.description == argument.description and old.guide == argument.guide then return end
    end
    custom[first or #custom + 1] = { tool = alias, arguments = margatroid.data:encode("json", argument) }
    margatroid:current_agent():run(margatroid.execution.config:set("initialization.custom", custom))
end

local function services(address, alias)
    local ids = {}
    for _, task in ipairs(margatroid.task:list(address)) do
        if task.tool_name == alias then ids[#ids + 1] = task.task_id end
    end
    return ids
end

function execute(argument)
    local length = type(argument.description) == "string" and utf8.len(argument.description)
    if not length or length > 1024 or not argument.description:find("%S") then
        error("description must be nonblank and at most 1024 Unicode characters")
    end
    if type(argument.guide) ~= "string" or not argument.guide:find("%S") then
        error("guide must be nonblank Markdown")
    end
    local context = margatroid.context
    local address, alias = context.agent_info.address, context.alias
    local function target(id) return { agent = address, task_id = id } end
    local previous = services(address, alias)
    if not (context.call_id or ""):match("^initialize%-builtin%-%d+$") then
        persist(alias, argument)
    end
    for _, id in ipairs(previous) do
        if id ~= context.task_id then pcall(function() margatroid.task:finish(target(id)) end) end
    end
    local function show_introduction()
        margatroid.task:replace_output({
            type = "agent_introduce", description = argument.description, guide = argument.guide,
        })
    end
    show_introduction()
    margatroid.task:return_result(true)

    -- Only returned tasks are discoverable. Concurrent publishers can both miss
    -- each other before returning. Elect one reader of the last committed value.
    local function refresh()
        for _, item in ipairs(registrations()) do
            if item.tool == alias then
                argument = margatroid.data:decode("json", item.arguments)
                show_introduction()
                return
            end
        end
    end
    local active = services(address, alias)
    if #active > 1 then
        table.sort(active)
        if active[1] ~= context.task_id then
            margatroid.task:send(target(active[1]), { type = "refresh" }, margatroid.task.self)
            return margatroid.task:finish(target(context.task_id))
        end
        for i = 2, #active do pcall(function() margatroid.task:finish(target(active[i])) end) end
        refresh()
    end

    while true do
        local query, source = margatroid.task:receive()
        if source and type(query) == "table" then
            if query.type == "introduction" then
                local reply = { description = argument.description, guide = query.detail and argument.guide or nil }
                -- A timed-out reader must not take the service down.
                pcall(function() margatroid.task:send(source, reply, margatroid.task.self) end)
            elseif query.type == "refresh" and source.agent == address then
                refresh()
            end
        end
    end
end
