function configure()
    return { api_version = 1, timeout_ms = 30000 }
end

function execute(argument)
    local context = margatroid.context
    local target = argument.task_id
    if type(target) == "string" then target = {agent = context.task_address, task_id = target} end
    margatroid.task:send(target, argument.value, nil)
    margatroid.task:return_result({ delivered = true })
    margatroid.task:finish(margatroid.task.self)
end
