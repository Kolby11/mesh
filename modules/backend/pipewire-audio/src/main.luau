-- PipeWire audio backend.
--
-- Reads volume via wpctl. Reacts to volume changes from any client through
-- native PipeWire Node/Metadata invalidations (`pipewire.observe`), or the
-- `pw-mon` monitor when that grant is missing or the source fails. A slow
-- safety-net poll covers a missed record; without either stream the provider
-- polls quickly.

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

local function debug_info(message)
    mesh.log.info("[pipewire-audio] " .. message)
end

local function debug_warn(message)
    mesh.log.warn("[pipewire-audio] " .. message)
end

-- Every wpctl invocation registers a short-lived PipeWire client, which
-- pw-mon reports as a Client added/removed batch. Without accounting, each
-- refresh would spawn wpctl, whose connect event would arrive as a new
-- pw-mon batch and trigger another refresh — a self-sustaining exec loop
-- (~22 wpctl spawns/sec measured). This counter tracks connects we caused
-- ourselves so on_stream_batch can swallow them.
local pending_self_noise = 0
local stream_active = false
local native_stream = false
local monitor_program = nil

local function wpctl(args)
    if stream_active and not native_stream then
        pending_self_noise = pending_self_noise + 1
    end
    return mesh.exec("wpctl", args)
end

local FALLBACK_POLL_MS = 250
local SAFETY_POLL_MS = 30000
-- Without PipeWire every poll spawns a failing wpctl; back off to the safety
-- interval instead of retrying four times a second.
local unavailable_poll_ms = FALLBACK_POLL_MS
-- A native monitor that closes this soon after starting is failing, not
-- interrupted; fall back instead of retrying it at once.
local MONITOR_MIN_LIFETIME_S = 5
-- Without a monitor, each attempt to start one waits twice as long as the
-- last, up to this limit.
local MAX_MONITOR_RETRY_S = 60

local pw_mon_handle = nil
local monitor_started_at = 0
local monitor_retry_s = 1
local monitor_retry_at = 0

local function start_native()
    local started = mesh.pipewire_subscribe()
    if not started then return false end
    native_stream = true
    stream_active = true
    monitor_program = started.program
    monitor_started_at = os.time()
    return true
end

local function start_pw_mon()
    local args = { "--hide-props", "--hide-params", "--print-separator" }
    if not mesh.service.can_exec("pw-mon", args) then return false end
    local started = mesh.exec_stream("pw-mon", args)
    if not started then return false end
    pw_mon_handle = started
    monitor_program = started.program
    monitor_started_at = os.time()
    stream_active = true
    return true
end

function start(self)
    mesh.service.set_poll_interval(FALLBACK_POLL_MS)
    if start_native() or start_pw_mon() then
        mesh.service.set_poll_interval(SAFETY_POLL_MS)
    end
end

function on_stream_closed(self, program, _success)
    if program ~= monitor_program then return end
    monitor_program = nil
    stream_active = false
    pending_self_noise = 0
    local lived = os.time() - monitor_started_at >= MONITOR_MIN_LIFETIME_S
    if lived then monitor_retry_s = 1 end
    if native_stream then
        native_stream = false
        if not (lived and start_native()) then
            start_pw_mon()
        end
    else
        pw_mon_handle = nil
    end
    mesh.service.set_poll_interval(stream_active and SAFETY_POLL_MS or FALLBACK_POLL_MS)
end

-- pw-mon sees every wpctl run as a client connect; return to the native
-- monitor as soon as it works again. Without either, PipeWire may have been
-- restarting when both closed.
local function retry_monitor()
    if native_stream then return end
    if pw_mon_handle == nil then
        local now = os.time()
        if now < monitor_retry_at then return end
        monitor_retry_at = now + monitor_retry_s
        monitor_retry_s = math.min(monitor_retry_s * 2, MAX_MONITOR_RETRY_S)
        if start_native() or start_pw_mon() then mesh.service.set_poll_interval(SAFETY_POLL_MS) end
        return
    end
    local fallback = pw_mon_handle
    if start_native() then
        pw_mon_handle = nil
        pending_self_noise = 0
        mesh.close_stream(fallback)
        mesh.service.set_poll_interval(SAFETY_POLL_MS)
    end
end

local function resolve_sink_id()
    local result = wpctl({ "status" })
    if not result.success then
        return nil
    end

    local first = nil
    local in_sinks = false
    for line in (result.stdout or ""):gmatch("([^\n]+)") do
        if line:match("Sinks:") then
            in_sinks = true
        elseif in_sinks and line:match("Sources:") then
            in_sinks = false
        elseif in_sinks then
            local selected = line:match("%*%s*(%d+)%.")
            if selected then
                return selected
            end
            first = first or line:match("(%d+)%.")
        end
    end

    return first
end

local function read_state()
    -- @DEFAULT_AUDIO_SINK@ resolves server-side, avoiding a second wpctl
    -- status call. Each saved wpctl invocation is ~20ms, which matters at
    -- key-repeat rates (~30Hz) where every refresh is on the hot path.
    local result = wpctl({ "get-volume", "@DEFAULT_AUDIO_SINK@" })
    if not result.success then
        return nil
    end

    local raw = result.stdout or ""
    local level = tonumber(raw:match("(%d+%.%d+)")) or 0
    return {
        available = true,
        percent = math.min(100, math.floor((level * 100) + 0.5)),
        muted = raw:match("%[MUTED%]") ~= nil,
    }
end

-- The provider keeps running without the daemon or without a live monitor,
-- so it says which of the two it is missing.
local function report_health()
    if not state.available then
        mesh.diagnostics.unavailable("PipeWire did not answer wpctl", {
            fix_suggestion = "Start PipeWire and WirePlumber, for example: systemctl --user start pipewire wireplumber",
        })
    elseif not stream_active then
        mesh.diagnostics.degraded("No live PipeWire monitor; volume changed elsewhere shows after the next poll", {
            features = { "live-updates" },
            fix_suggestion = "Install pw-mon (PipeWire tools) or grant this module pipewire.observe",
        })
    else
        mesh.diagnostics.healthy()
    end
end

local function refresh_state()
    local writes_before = writes
    local next_state = read_state()
    if next_state then
        state = next_state
    else
        state = { available = false, percent = 0, muted = false }
    end
    report_health()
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

local function wpctl_with_sink_fallback(args)
    local result = wpctl(args)
    if result.success or not (result.stderr and result.stderr:find("not a valid ID", 1, true)) then
        return result
    end
    local sink_id = resolve_sink_id()
    if not sink_id then
        return result
    end
    debug_info("@DEFAULT_AUDIO_SINK@ alias failed; retrying with resolved sink id=" .. sink_id)
    local fallback_args = {}
    for _, arg in ipairs(args) do
        table.insert(fallback_args, arg == "@DEFAULT_AUDIO_SINK@" and sink_id or arg)
    end
    return wpctl(fallback_args)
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

function on_poll(self)
    retry_monitor()
    refresh_state()
    if stream_active then return end
    if state.available then
        unavailable_poll_ms = FALLBACK_POLL_MS
    else
        unavailable_poll_ms = math.min(unavailable_poll_ms * 2, SAFETY_POLL_MS)
    end
    mesh.service.set_poll_interval(unavailable_poll_ms)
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

-- A successful write is reflected by the shell's optimistic state binding and
-- confirmed by the live stream or the safety poll. Avoid a synchronous
-- get-volume process on the command path; retain the read-back for failures
-- so the provider can recover its actual state.
local function refresh_after_command(self, succeeded)
    if stream_active and succeeded then
        return
    end
    refresh_state()
    maybe_emit_volume_changed(self)
end

-- Scan one pw-mon batch. Returns whether it carries a real signal (any
-- `changed:` block, or an `added:` block whose object is not a Client) and
-- how many Client `added:` blocks it contains. Client connects are how
-- short-lived CLI tools (wpctl, pactl, aplay) show up; `removed:` blocks
-- carry no type line and are always the tail of a connect pair or an object
-- teardown the safety poll covers.
local function classify_pwmon_batch(lines)
    local has_signal = false
    local client_added = 0
    local in_added_block = false
    local added_block_is_client = false

    local function close_added_block()
        if not in_added_block then
            return
        end
        if added_block_is_client then
            client_added = client_added + 1
        else
            has_signal = true
        end
        in_added_block = false
    end

    for _, line in ipairs(lines) do
        if line:match("^changed:") then
            close_added_block()
            has_signal = true
        elseif line:match("^added:") then
            close_added_block()
            in_added_block = true
            added_block_is_client = false
        elseif line:match("^removed:") then
            close_added_block()
        elseif in_added_block and line:find("PipeWire:Interface:Client", 1, true) then
            added_block_is_client = true
        end
    end
    close_added_block()

    return has_signal, client_added
end

function on_stream_batch(self, program, lines)
    if program ~= monitor_program then return end
    if native_stream then
        refresh_state()
        maybe_emit_volume_changed(self)
        return
    end

    local has_signal, client_added = classify_pwmon_batch(lines)

    -- Swallow Client connects caused by our own wpctl runs so a refresh
    -- cannot re-trigger itself through the monitor stream. Connects beyond
    -- our outstanding count are external clients (e.g. the compositor's
    -- wpctl for a hardware volume key) and warrant a refresh.
    local external_client = false
    if client_added > 0 then
        if pending_self_noise >= client_added then
            pending_self_noise = pending_self_noise - client_added
        else
            pending_self_noise = 0
            external_client = true
        end
    end

    if not has_signal and not external_client then
        return
    end

    -- `maybe_emit_volume_changed` dedupes identical (percent, muted)
    -- snapshots so unrelated PipeWire activity does not generate frontend
    -- traffic.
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
    local volume = wpctl_with_sink_fallback({ "set-volume", "@DEFAULT_AUDIO_SINK@", percent and percent .. "%" or "5%+" })
    local mute = wpctl_with_sink_fallback({ "set-mute", "@DEFAULT_AUDIO_SINK@", "0" })
    local ok = volume.success and mute.success
    refresh_after_command(self, ok)
    return { ok = ok, error = volume.stderr ~= "" and volume.stderr or mute.stderr }
end

function on_command_volume_down(self)
    debug_info("received volume_down()")
    note_write(current_percent and math.max(0, current_percent - 5))
    local result = wpctl_with_sink_fallback({ "set-volume", "@DEFAULT_AUDIO_SINK@", "5%-" })
    refresh_after_command(self, result.success)
    return { ok = result.success, error = result.stderr }
end

function on_command_set_volume(self)
    local payload = mesh.service.payload()
    local percent = command_percent_from_payload(payload)
    debug_info("received set_volume payload percent=" .. tostring(percent))
    note_write(percent)
    local result = wpctl_with_sink_fallback({ "set-volume", "@DEFAULT_AUDIO_SINK@", tostring(percent) .. "%" })
    if not result.success then
        refresh_after_command(self, false)
        debug_warn("set_volume failed: " .. (result.stderr or "unknown error"))
        return { ok = false, error = result.stderr }
    end
    refresh_after_command(self, true)
    return { ok = true }
end

-- Another client may change mute between the last snapshot and this command.
-- Read the resulting state even when the monitor coalesces the change.
function on_command_toggle_mute(self)
    debug_info("received toggle_mute()")
    local result = wpctl_with_sink_fallback({ "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle" })
    refresh_state()
    maybe_emit_volume_changed(self)
    return { ok = result.success, error = result.stderr }
end

function on_command_set_muted(self)
    local payload = mesh.service.payload()
    local muted = payload.muted == true
    debug_info("received set_muted(" .. tostring(muted) .. ")")
    local result = wpctl_with_sink_fallback({ "set-mute", "@DEFAULT_AUDIO_SINK@", muted and "1" or "0" })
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
