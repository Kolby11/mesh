-- PulseAudio audio backend.
-- Reads volume via pactl. Reacts to external volume changes (hardware keys,
-- other clients) through `pactl subscribe`, with polling as a fallback.

local SOUNDS_ROOT = "/usr/share/mesh/sounds/"

state = { available = false, percent = 0, muted = false }
local last_availability = nil
local last_state_snapshot = nil
local last_emitted_percent = nil
local last_emitted_muted = nil
-- The volume after the last read or write. Steps start from here because
-- `state` lags behind writes the monitor has not confirmed yet.
local current_percent = nil
local writes = 0

local function note_write(percent)
    writes += 1
    current_percent = percent
end
local stream_active = false

local STREAM_SAFETY_POLL_MS = 30000
local FALLBACK_POLL_MS = 250
-- Each poll without the stream starts three pactl processes, so the delay
-- doubles until the stream holds: up to the first limit while the server
-- answers, up to the safety interval while it does not.
local MAX_FALLBACK_POLL_MS = 2000
local STREAM_MIN_LIFETIME_S = 5
local retry_ms = FALLBACK_POLL_MS
local subscribed_at = 0

local function debug_info(message)
    mesh.log.info("[pulseaudio-audio] " .. message)
end

local function debug_warn(message)
    mesh.log.warn("[pulseaudio-audio] " .. message)
end

local function back_off()
    mesh.service.set_poll_interval(retry_ms)
    retry_ms = math.min(retry_ms * 2, state.available and MAX_FALLBACK_POLL_MS or STREAM_SAFETY_POLL_MS)
end

-- With `pactl subscribe` active, live changes arrive on the stream and
-- the poll path is only a safety net for missed/batched events.
local function subscribe()
    stream_active = mesh.exec_stream("pactl", { "subscribe" }) and true or false
    subscribed_at = os.time()
    if stream_active then mesh.service.set_poll_interval(STREAM_SAFETY_POLL_MS) end
end

function start(self)
    subscribe()
    if not stream_active then
        debug_warn("pactl subscribe unavailable; polling")
        back_off()
    end
end

function on_stream_closed(self, program, _success)
    if program ~= "pactl" then
        return
    end
    stream_active = false
    if os.time() - subscribed_at >= STREAM_MIN_LIFETIME_S then
        debug_warn("pactl subscribe exited; subscribing again")
        retry_ms = FALLBACK_POLL_MS
    end
    back_off()
end

local function read_state()
    local volume = mesh.exec("pactl", { "get-sink-volume", "@DEFAULT_SINK@" })
    local mute = mesh.exec("pactl", { "get-sink-mute", "@DEFAULT_SINK@" })
    if not volume.success or not mute.success then
        return nil
    end

    local percent = tonumber((volume.stdout or ""):match("(%d+)%%")) or 0
    local muted = (mute.stdout or ""):match("Mute:%s+yes") ~= nil
    return {
        available = true,
        percent = math.min(100, percent),
        muted = muted,
    }
end

local function refresh_state()
    local writes_before = writes
    local next_state = read_state()
    if next_state then
        state = next_state
    else
        state = { available = false, percent = 0, muted = false }
    end
    -- A volume written while this read waited is newer than its result.
    if writes == writes_before then current_percent = state.available and state.percent or nil end

    if last_availability ~= state.available then
        last_availability = state.available
        if state.available then
            debug_info("audio became available")
        else
            debug_warn("audio became unavailable")
        end
    end

    local snapshot = string.format(
        "available=%s percent=%s muted=%s",
        tostring(state.available),
        tostring(state.percent),
        tostring(state.muted)
    )
    if snapshot ~= last_state_snapshot then
        last_state_snapshot = snapshot
        debug_info("state " .. snapshot)
    end
end

local function emit_volume_changed(self)
    if state.available then
        self.VolumeChanged:fire({
            device_id = "default",
            level = state.percent,
        })
    end
end

local function clamp_percent(percent)
    percent = tonumber(percent) or 0
    return math.max(0, math.min(100, percent))
end

local function command_percent_from_payload(payload)
    return clamp_percent(payload.percent)
end

local function resolve_sound_path(path)
    if type(path) ~= "string" or path == "" then
        return nil
    end
    if path:find("..", 1, true) then
        return nil
    end
    if path:sub(1, #SOUNDS_ROOT) ~= SOUNDS_ROOT then
        return nil
    end
    return path
end

local function maybe_emit_volume_changed(self)
    if not state.available then
        return
    end
    if last_emitted_percent == state.percent and last_emitted_muted == state.muted then
        return
    end
    last_emitted_percent = state.percent
    last_emitted_muted = state.muted
    emit_volume_changed(self)
end

-- Successful writes are confirmed by pactl's event stream. Keep the read-back
-- only for fallback mode or failed writes, where it is needed to recover the
-- provider's actual state.
local function refresh_after_command(self, succeeded)
    if stream_active and succeeded then
        return
    end
    refresh_state()
    maybe_emit_volume_changed(self)
end

function on_poll(self)
    if not stream_active then subscribe() end
    refresh_state()
    maybe_emit_volume_changed(self)
    if not stream_active then back_off() end
end

function on_stream_batch(self, program, lines)
    if program ~= "pactl" then
        return
    end
    local relevant = false
    for _, line in ipairs(lines) do
        -- `sink-input` lines report application streams, not the output.
        if line:match(" on sink #") or line:match(" on server") then
            relevant = true
            break
        end
    end
    if not relevant then
        return
    end
    refresh_state()
    maybe_emit_volume_changed(self)
end

-- A relative step has no upper limit, so raising writes the bounded result.
local function raised_percent()
    if not current_percent then refresh_state() end
    return current_percent and math.min(100, current_percent + 5)
end

function on_command_volume_up(self)
    debug_info("received volume_up()")
    local percent = raised_percent()
    note_write(percent)
    local volume = mesh.exec("pactl", { "set-sink-volume", "@DEFAULT_SINK@", percent and percent .. "%" or "+5%" })
    local mute = mesh.exec("pactl", { "set-sink-mute", "@DEFAULT_SINK@", "0" })
    local ok = volume.success and mute.success
    refresh_after_command(self, ok)
    return { ok = ok, error = volume.stderr ~= "" and volume.stderr or mute.stderr }
end

function on_command_volume_down(self)
    debug_info("received volume_down()")
    note_write(current_percent and math.max(0, current_percent - 5))
    local result = mesh.exec("pactl", { "set-sink-volume", "@DEFAULT_SINK@", "-5%" })
    refresh_after_command(self, result.success)
    return { ok = result.success, error = result.stderr }
end

function on_command_set_volume(self)
    local payload = mesh.service.payload()
    local percent = command_percent_from_payload(payload)
    debug_info("received set_volume payload percent=" .. tostring(percent))
    note_write(percent)
    local result = mesh.exec("pactl", { "set-sink-volume", "@DEFAULT_SINK@", tostring(percent) .. "%" })
    refresh_after_command(self, result.success)
    return { ok = result.success, error = result.stderr }
end

-- Another client may change mute between the last snapshot and this command.
-- Read the resulting state even when the monitor coalesces the change.
function on_command_toggle_mute(self)
    debug_info("received toggle_mute()")
    local result = mesh.exec("pactl", { "set-sink-mute", "@DEFAULT_SINK@", "toggle" })
    refresh_state()
    maybe_emit_volume_changed(self)
    return { ok = result.success, error = result.stderr }
end

function on_command_set_muted(self)
    local payload = mesh.service.payload()
    local muted = payload.muted == true
    debug_info("received set_muted(" .. tostring(muted) .. ")")
    local result = mesh.exec("pactl", { "set-sink-mute", "@DEFAULT_SINK@", muted and "1" or "0" })
    refresh_state()
    maybe_emit_volume_changed(self)
    return { ok = result.success, error = result.stderr }
end

function on_command_play_sound(self)
    local payload = mesh.service.payload()
    local path = resolve_sound_path(payload.path)
    if not path then
        return { ok = false, error = "invalid sound path" }
    end
    local result = mesh.exec("aplay", { path })
    return { ok = result.success, error = result.stderr }
end
