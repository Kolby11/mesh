local delay = ...

return function(callback, ...)
    assert(type(callback) == "function", "task.job expects a function")
    local args = table.pack(...)
    local status, progress, message, result, failure = "queued", 0
    local owner = setmetatable({}, { __mode = "v" })
    local handle = delay(0, function()
        status = "running"
        owner[1] = coroutine.running()
        local function report(value, label)
            assert(status == "running" and owner[1] == coroutine.running(), "inactive job")
            assert(type(value) == "number" and value >= 0 and value <= 1, "job progress must be between 0 and 1")
            assert(label == nil or (type(label) == "string" and #label <= 256), "job message must be at most 256 bytes")
            progress, message = value, label
        end
        local ok, value = pcall(callback, report, table.unpack(args, 1, args.n))
        owner[1] = nil
        if not ok then
            status, failure = "failed", tostring(value)
            error(value, 0)
        end
        status, progress, result = "completed", 1, value
    end)
    local cancelled, pending = handle.cancelled, handle.pending
    function handle.poll()
        local state, err = status, failure
        if cancelled() then
            state = "cancelled"
        elseif status == "running" and not pending() and (owner[1] == nil or owner[1] ~= coroutine.running()) then
            state, err = "failed", "job stopped by scheduler"
        end
        return {
            status = state,
            done = state ~= "queued" and state ~= "running",
            progress = progress,
            message = message,
            result = result,
            error = err,
        }
    end
    return handle
end
