-- brightnessctl-backed display brightness provider.
--
-- The kernel notifies watchers of the backlight's `actual_brightness`
-- attribute on every change, so with `fs.watch` the provider reads the level
-- only when it moves and keeps a slow safety poll. Without the capability it
-- polls brightnessctl. Without a backlight only the slow poll runs, which
-- picks up a device that appears later.

state = {
    available = false,
    level = 0,
}

local last_level = nil
local last_available = nil
local watch_program = nil
-- The backlight in use, whether or not its watch started.
local known_device = nil

local FALLBACK_POLL_MS = 2000
local SAFETY_POLL_MS = 60000
-- After a write, the level is read back once this soon: a device that
-- accepts the command but keeps its level produces no attribute change, so
-- the watch alone would leave the optimistic value standing until the
-- safety poll.
local VERIFY_POLL_MS = 1500

local function log_info(message)
    mesh.log.info("[backlight-brightness] " .. message)
end

local function log_warn(message)
    mesh.log.warn("[backlight-brightness] " .. message)
end

local function clamp_percent(value, fallback)
    local number = tonumber(value)
    if number == nil then
        return fallback
    end
    return math.max(0, math.min(100, number))
end

-- Returns the level percent and the device name of the backlight. Without one,
-- brightnessctl answers with some other device, often a keyboard LED.
local function read_level()
    local result = mesh.exec("brightnessctl", { "-m" })
    if not result.success then
        return nil, nil
    end

    -- brightnessctl -m: device,class,current,percent%,maximum
    local stdout = result.stdout or ""
    local device, percent = stdout:match("^([^,\n]+),backlight,[^,\n]*,([%d%.]+)%%,")
    return clamp_percent(percent, nil), device
end

local function publish_level(self, level)
    state = {
        available = level ~= nil,
        level = level or 0,
    }

    if last_available ~= state.available then
        last_available = state.available
        if state.available then
            log_info("backlight became available")
        else
            log_warn("backlight became unavailable")
        end
    end

    if level ~= nil and level ~= last_level then
        last_level = level
        log_info(string.format("level %.1f%%", level))
        if self and self.BrightnessChanged then
            self.BrightnessChanged:fire({ level = level })
        end
    end
end

local function refresh_state(self)
    local level, device = read_level()
    publish_level(self, level)
    if watch_program then
        return
    end
    if not device then
        known_device = nil
    elseif device ~= known_device then
        known_device = device
        -- The grant is scoped to a path pattern, so only the watch itself can
        -- say whether this device's attribute is covered.
        local started = mesh.watch_path("/sys/class/backlight/" .. device .. "/actual_brightness")
        if started then
            watch_program = started.program
            log_info("watching backlight " .. device)
        end
    end
end

local function schedule_poll()
    -- A read can fail while the watched device is still there.
    local settled = not known_device or (watch_program and state.available)
    mesh.service.set_poll_interval(settled and SAFETY_POLL_MS or FALLBACK_POLL_MS)
end

local function command_amount(default_amount)
    local payload = mesh.service.payload()
    return clamp_percent(payload.amount, default_amount)
end

-- One failed read must not refuse commands until the next poll.
local function recheck_device(self)
    if not state.available then
        refresh_state(self)
        if state.available then
            schedule_poll()
        end
    end
end

local function apply(self, argument, next_level)
    if not state.available then
        return { ok = false, error = "no display backlight" }
    end
    local result = mesh.exec("brightnessctl", { "set", argument })
    if result.success then
        -- Publish the requested value optimistically; the attribute watch (or
        -- the poll without one) corrects rounding or clamping.
        publish_level(self, next_level)
        mesh.service.set_poll_interval(VERIFY_POLL_MS)
    else
        refresh_state(self)
        log_warn("brightnessctl set failed: " .. (result.stderr or "unknown error"))
    end
    return { ok = result.success, error = result.stderr }
end

function start(self)
    refresh_state(self)
    schedule_poll()
end

function on_poll(self)
    refresh_state(self)
    schedule_poll()
end

function on_stream_batch(self, program, _lines)
    if program == watch_program then
        refresh_state(self)
    end
end

function on_stream_closed(self, program, _success)
    if program == watch_program then
        log_warn("backlight watch ended; falling back to polling")
        watch_program = nil
        -- The next poll watches the device again if it is still there.
        known_device = nil
        mesh.service.set_poll_interval(FALLBACK_POLL_MS)
    end
end

function on_command_set(self)
    recheck_device(self)
    local payload = mesh.service.payload()
    local level = clamp_percent(payload.level, state.level)
    return apply(self, string.format("%.1f%%", level), level)
end

function on_command_increase(self)
    recheck_device(self)
    local amount = command_amount(5)
    local next_level = clamp_percent(state.level + amount, state.level)
    return apply(self, string.format("%.1f%%+", amount), next_level)
end

function on_command_decrease(self)
    recheck_device(self)
    local amount = command_amount(5)
    local next_level = clamp_percent(state.level - amount, state.level)
    return apply(self, string.format("%.1f%%-", amount), next_level)
end
