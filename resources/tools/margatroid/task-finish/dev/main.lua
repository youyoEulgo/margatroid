function configure()
    return { timeout_ms = 30000 }
end

function execute(argument)
    local context = margatroid.context
    margatroid.task:finish(argument.task_id)
    margatroid.task:return_result({ closed = true })
    margatroid.task:finish(context.task_id)
end
