function configure()
    return { timeout_ms = 30000 }
end

function execute(argument)
    local context = margatroid.context
    margatroid.task:send(argument.task_id, argument.value, nil)
    margatroid.task:return_result({ delivered = true })
    margatroid.task:finish(context.task_id)
end
