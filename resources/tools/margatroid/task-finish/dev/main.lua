function configure()
    return { api_version = 1, timeout_ms = 30000 }
end

function execute(argument)
    local context = margatroid.context
    margatroid.task:finish({agent = context.task_address, task_id = argument.task_id})
    margatroid.task:return_result({ closed = true })
    margatroid.task:finish(margatroid.task.self)
end
