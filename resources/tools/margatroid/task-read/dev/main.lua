function configure()
    return { api_version = 1, timeout_ms = 30000 }
end

function execute(argument)
    local context = margatroid.context
    margatroid.task:return_result(margatroid.task:read_output({agent = context.task_address, task_id = argument.task_id}))
    margatroid.task:finish(margatroid.task.self)
end
