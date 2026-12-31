function configure()
    return { api_version = 1, timeout_ms = 30000 }
end

function execute()
    local context = margatroid.context
    local tasks = margatroid.task:list(context.task_address)
    -- Preserve the empty JSON array kind supplied by the host.
    margatroid.task:return_result({tasks = tasks})
    margatroid.task:finish(margatroid.task.self)
end
