function configure()
    return { timeout_ms = 30000 }
end

function execute(argument)
    local length = type(argument.description) == "string" and utf8.len(argument.description)
    if not length or length > 1024 or not argument.description:find("%S") then
        error("description must be nonblank and at most 1024 Unicode characters")
    end
    if type(argument.guide) ~= "string" or not argument.guide:find("%S") then
        error("guide must be nonblank Markdown")
    end
    margatroid.agent:set_data({
        ["delegation.description"] = argument.description,
        ["delegation.guide"] = argument.guide,
    }, { visibility = "workspace" })
    margatroid.task:return_result(true)
    margatroid.task:finish(margatroid.context.task_id)
end
