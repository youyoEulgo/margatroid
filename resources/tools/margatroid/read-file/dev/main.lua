function configure()
    return { api_version = 1, timeout_ms = 30000 }
end

-- read-file
--
-- Reads numbered text or a media attachment. Absolute paths are used unchanged;
-- relative paths are resolved against the current agent's project root.
--
-- Tools are trusted code: parent components such as "../" and absolute paths are
-- used as given. What a tool may actually touch is decided by the process sandbox,
-- not by this resolution.

local MAX_TEXT_BYTES = 16 * 1024 * 1024

local function is_absolute(path)
    local separator = package.config:sub(1, 1)

    if separator == "\\" then
        local drive_qualified = path:sub(1, 1):match("%a") ~= nil
            and path:sub(2, 2) == ":"
            and (path:sub(3, 3) == "\\" or path:sub(3, 3) == "/")
        return drive_qualified or path:sub(1, 1) == "\\"
    end

    return path:sub(1, 1) == "/"
end

local function resolve_path(path, project_root)
    if is_absolute(path) then
        return path
    end

    local separator = package.config:sub(1, 1)
    local last = project_root:sub(-1)
    if last == "/" or last == "\\" then
        return project_root .. path
    end
    return project_root .. separator .. path
end

-- Padded Base64 takes four bytes for each group of up to three input bytes.
local MAX_RAW_BYTES = (10 * 1024 * 1024 // 4) * 3
local MEDIA_TYPES = {
    png = "image/png", jpg = "image/jpeg", jpeg = "image/jpeg", gif = "image/gif", webp = "image/webp",
    mp3 = "audio/mpeg", wav = "audio/wav", ogg = "audio/ogg", flac = "audio/flac", m4a = "audio/mp4",
    mp4 = "video/mp4", webm = "video/webm", mov = "video/quicktime", pdf = "application/pdf",
}

local function image_type(bytes)
    if bytes:sub(1, 8) == "\x89PNG\r\n\x1a\n" then return "image/png" end
    if bytes:sub(1, 3) == "\xff\xd8\xff" then return "image/jpeg" end
    local header = bytes:sub(1, 6)
    if header == "GIF87a" or header == "GIF89a" then return "image/gif" end
    if bytes:sub(1, 4) == "RIFF" and bytes:sub(9, 12) == "WEBP" then return "image/webp" end
end

-- Match the host's media admission checks before returning an attachment.
local function matches_header(media_type, bytes)
    if media_type:sub(1, 6) == "image/" then return image_type(bytes) == media_type end
    if media_type == "audio/mpeg" then
        return bytes:sub(1, 3) == "ID3" or (#bytes >= 2 and bytes:byte(1) == 0xff and bytes:byte(2) >= 0xe0)
    end
    if media_type == "audio/wav" then
        return bytes:sub(1, 4) == "RIFF" and bytes:sub(9, 12) == "WAVE"
    end
    if media_type == "audio/ogg" then return bytes:sub(1, 4) == "OggS" end
    if media_type == "audio/flac" then return bytes:sub(1, 4) == "fLaC" end
    if media_type == "video/webm" then return bytes:sub(1, 4) == "\x1a\x45\xdf\xa3" end
    if media_type == "application/pdf" then return bytes:sub(1, 5) == "%PDF-" end
    local atom = bytes:sub(5, 8)
    if media_type == "audio/mp4" or media_type == "video/mp4" then return atom == "ftyp" end
    return media_type == "video/quicktime" and (atom == "ftyp" or atom == "moov" or atom == "mdat" or atom == "wide" or atom == "free")
end

local function failure(message)
    return { ok = false, content = message }
end

local function too_large()
    return failure("Attachment exceeds the 10 MiB Base64 limit per item (7.5 MiB before encoding). " ..
        "Use image compression, split the PDF, or trim or transcode audio/video with ffmpeg.")
end

local function should_compress(arguments, media_type)
    return arguments.compress ~= false and media_type:sub(1, 6) == "image/"
end

local function attachment(arguments, media_type, bytes)
    if #bytes == 0 then return failure("Empty media file: " .. arguments.path) end
    if not matches_header(media_type, bytes) then
        return failure("File header does not match MIME type " .. media_type .. ": " .. arguments.path)
    end
    local content = string.format("Loaded %s (%s, %d bytes).", arguments.path, media_type, #bytes)
    if should_compress(arguments, media_type) then
        local ok, preview = pcall(function()
            return margatroid.data:image_prepare(bytes, {
                max_dimension = arguments.max_dimension,
                quality = arguments.quality,
                target_bytes = arguments.target_bytes,
            })
        end)
        if not ok then return failure("Image preview could not be prepared: " .. tostring(preview)) end
        bytes, media_type = preview.data, preview.media_type
        content = content .. string.format(" Original %dx%d; preview %dx%d (%s, %d bytes). Animations use the first frame.",
            preview.original_width, preview.original_height, preview.width, preview.height, media_type, #bytes)
    end
    if #bytes > MAX_RAW_BYTES then return too_large() end
    return {
        ok = true, content = content,
        data = {{ media_type = media_type, data = margatroid.data:encode("base64", bytes) }},
    }
end

local function perform(arguments, context)
    local path = resolve_path(arguments.path, context.project_root)
    local media_type = MEDIA_TYPES[(path:match("%.(%w+)$") or ""):lower()]
    local info = margatroid.files:info(path)
    if info.kind == "symlink" and info.resolved_path then info = margatroid.files:info(info.resolved_path) end
    if info.kind == "file" then
        if media_type then
            if not should_compress(arguments, media_type) and info.size > MAX_RAW_BYTES then return too_large() end
        elseif info.size > MAX_TEXT_BYTES then
            return failure("file exceeds the size limit")
        end
    end
    local content = margatroid.files:read(path)
    if not media_type or media_type:sub(1, 6) == "image/" then
        media_type = image_type(content) or media_type
    end
    if media_type then return attachment(arguments, media_type, content) end
    if #content > MAX_TEXT_BYTES then return failure("file exceeds the size limit") end
    if not utf8.len(content) then return failure("file is not valid UTF-8") end

    local offset = arguments.offset or 1
    local limit = arguments.limit or 2000
    local output = {}
    local total, start, output_bytes = 0, 1, 0
    while start <= #content do
        local newline = content:find("\n", start, true)
        local last = newline and newline - 1 or #content
        total = total + 1
        if total >= offset and total - offset < limit then
            local line = content:sub(start, last):gsub("\r$", "")
            local numbered = string.format("%6d\t%s", total, line)
            output_bytes = output_bytes + #numbered + 1
            if output_bytes > 256 * 1024 then
                return { ok = false, content = "requested lines exceed the 256 KiB output limit; reduce limit or select shorter lines" }
            end
            output[#output + 1] = numbered
        end
        if not newline then break end
        start = newline + 1
    end
    if offset > total then
        return { ok = true, content = string.format("%s (%d lines)\n(end of file)", arguments.path, total) }
    end
    local last = offset + #output - 1
    local header = string.format("%s (lines %d-%d of %d)", arguments.path, offset, last, total)
    return { ok = true, content = header .. "\n" .. table.concat(output, "\n") }

end

function execute(argument)
    local context = margatroid.context
    local result = perform(argument, context)
    margatroid.task:return_result(result)
    margatroid.task:finish(margatroid.task.self)
end
