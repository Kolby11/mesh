-- How an awaited service call ended. Core services settle as "applied" and
-- providers as "completed"; a failure carries `ok = false` or one of these.
local FAILED_STATUS = {
    failed = true, rejected = true, denied = true, error = true, cancelled = true, refused = true,
    timed_out = true, queue_full = true, stale_generation = true, stale_provider_epoch = true,
}

local outcome = {}

-- A write replaced by a newer one to the same setting is not a failure: the
-- newer write reports its own outcome.
local function superseded(completion)
    if completion.status == "superseded" then
        return true
    end
    local result = completion.result
    return type(result) == "table" and type(result.error) == "string" and string.find(result.error, "superseded", 1, true) == 1
end

function outcome.failed(completion)
    if type(completion) ~= "table" then
        return true
    end
    if superseded(completion) then
        return false
    end
    if type(completion.result) == "table" and completion.result.ok == false then
        return true
    end
    return FAILED_STATUS[tostring(completion.status)] == true
end

-- Whether `call` is a service call ticket rather than a plain return value.
function outcome.pending(call)
    return type(call) == "table" or type(call) == "userdata"
end

return outcome
