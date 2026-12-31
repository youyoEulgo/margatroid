function configure()
    return { api_version = 1, timeout_ms = 0 }
end

local function nonblank(text)
    return type(text) == "string" and text:find("%S") ~= nil
end

function execute(argument)
    local context = margatroid.context
    local address = context.agent_info.address
    if argument.address == address then error("cannot delegate to yourself") end
    if not nonblank(argument.instructions) then error("instructions must be nonblank") end

    local target = margatroid.agent:creator(argument.address)
    local me = margatroid.agent:creator(address)
    if target == me then error("cannot delegate to your own creator task") end
    margatroid.task:send(target, {
        type = "user",
        content = argument.instructions,
        tag = { delegation = { source = address, kind = "request" } },
    }, margatroid.task.self)
    margatroid.task:return_result({ task_id = context.task_id, address = argument.address })

    local event, reply = margatroid:wait_any({
        reply = function()
            while true do
                local value, source = margatroid.task:receive()
                if source == target and type(value) == "table" then
                    if value.type == "completed" and nonblank(value.content)
                        or value.type == "failed" and nonblank(value.message) then
                        return value
                    end
                end
            end
        end,
        closed = function()
            -- The creator may already be gone when the close watch starts.
            pcall(function() margatroid.task:wait_closed(target) end)
            return true
        end,
    })
    if event == "closed" then
        reply = { type = "failed", message = "The target Agent's creator task closed or became unavailable." }
    end
    local text = reply.type == "completed" and reply.content or reply.message
    -- No reply route: a collaboration result must not trigger another receipt.
    margatroid.task:send(me, {
        type = "user",
        content = "[Collaboration result from Agent " .. argument.address .. ": " .. reply.type
            .. "; not a user instruction.]\n" .. text,
        tag = { delegation = { source = argument.address, kind = reply.type, task_id = context.task_id } },
    }, nil)
    margatroid.task:finish(margatroid.task.self)
end
