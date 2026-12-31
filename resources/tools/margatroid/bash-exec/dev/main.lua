function configure()
    return { api_version = 1, timeout_ms = 120000 }
end

function execute(argument)
    local context = margatroid.context
    assert(context.platform.family == "unix", "this tool requires unix")
    local client = dofile(context.resource_dir .. context.platform.separator .. "shell.lua")(context)
    local result = client.exec(argument.cmd, { max_output_bytes = 64 * 1024 })
    local content = result.stdout
    if result.stderr ~= "" then
        if content ~= "" and content:sub(-1) ~= "\n" then content = content .. "\n" end
        content = content .. "[stderr]\n" .. result.stderr
    end
    if content == "" then
        content = "command completed with no output"
    end
    if result.truncated then content = content .. "\n[output truncated at the size limit]" end
    content = content .. "\n[exit code: " .. tostring(result.exit_code) .. "]"
    margatroid.task:return_result({ ok = result.exit_code == 0, content = content })
    margatroid.task:finish(margatroid.task.self)
end
