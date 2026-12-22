function configure()
    return { timeout_ms = 30000 }
end

function execute(argument)
    local context = margatroid.context
    margatroid.task:return_result(margatroid.task:read_output(argument.task_id))
    margatroid.task:finish(context.task_id)
end
