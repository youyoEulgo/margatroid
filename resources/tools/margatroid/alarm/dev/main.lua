function configure()
    return { api_version = 1, timeout_ms = 0 }
end

function execute(argument)
    local seconds = type(argument.seconds) == "number" and math.tointeger(argument.seconds)
    assert(seconds and seconds >= 1 and seconds <= 604800,
        "seconds must be an integer from 1 to 604800")
    assert(type(argument.message) == "string" and argument.message:find("%S"), "message must be nonblank")

    local context = margatroid.context
    -- Pin the creator before sleeping: never deliver to a replacement at the same address.
    local me = margatroid.agent:creator(context.agent_info.address)
    local id = context.task_id
    -- Publish the deadline once; observers can count down without polling this task.
    margatroid.task:replace_output({
        type = "alarm", seconds = seconds, wake_at = os.time() + seconds, message = argument.message,
    })
    margatroid.task:return_result({ task_id = id, seconds = seconds })
    margatroid.time:sleep(seconds * 1000)
    -- No source means no delegation receipt, even when the next turn fails.
    margatroid.task:send(me, {
        type = "user",
        content = "[Self-scheduled alarm; not a new user instruction.]\n" .. argument.message,
        tag = { alarm = { task_id = id, seconds = seconds } },
    }, nil)
    margatroid.task:finish(margatroid.task.self)
end
