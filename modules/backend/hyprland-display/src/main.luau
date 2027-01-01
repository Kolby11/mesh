-- Display outputs, adaptive sync, HDR and night light for Hyprland.
--
-- Hyprland's Lua config does not accept `hyprctl keyword`, so changes go
-- through `hyprctl eval`. They are runtime-only: they are persisted in
-- `self.storage` and re-applied on the first start in a Hyprland session.
-- A provider restarted within the same session (a profile switch, a crash
-- recovery) only restores unconfirmed previews. Repeating other monitor
-- rules would make the compositor blank the screen unnecessarily.

local function empty_preview()
    return { id = "", kind = "", name = "", primary = "", transform = 0, expires = 0, status = "" }
end

state = {
    supports_preview = true,
    preview = empty_preview(),
    available = false,
    outputs = {},
    night_light = false,
    night_light_kelvin = 4500,
    adaptive_sync = false,
    profiles = {},
    active_profile = "",
}

local POLL_MS = 3000

-- Hyprland's event socket (.socket2.sock) announces the changes this provider
-- shows, so it re-reads shortly after one of those events and otherwise polls
-- slowly. Without the socket it keeps the original poll.
local WATCHED_EVENTS = { monitoradded = true, monitoraddedv2 = true, monitorremoved = true, monitorremovedv2 = true, focusedmon = true, focusedmonv2 = true, configreloaded = true }
local HOTPLUG_EVENTS = { monitoradded = true, monitoraddedv2 = true, monitorremoved = true, monitorremovedv2 = true }
local IDLE_POLL_MS = 60000
local EVENT_DELAY_MS = 300
local event_stream = nil
local event_gen = 0
local hotplug_timer = nil
-- Hyprland's request socket beside the event socket; the monitor list is read
-- there instead of starting `hyprctl`.
local request_socket = nil
local dirty = false
-- The Hyprland instance signature. hyprctl cannot reach a compositor without
-- it, so outside Hyprland the provider neither polls nor spawns helpers.
local session = nil
local runtime_dir = nil
-- A hyprsunset this provider started because none was running, and the
-- temperature it was started with (its IPC answers only once it is up). It
-- exits with the shell; night light is restored on the next start.
local sunset = nil
local sunset_kelvin = nil

local function shell_value(script)
    local result = mesh.exec("sh", { "-c", script })
    local value = result.success and (result.stdout or ""):gsub("%s+$", "") or ""
    return value ~= "" and value or nil
end

local function subscribe_events()
    if not session then return nil end
    local dirs = {}
    runtime_dir = runtime_dir or (mesh.paths and mesh.paths.runtime) or shell_value("printf '%s' \"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}\"")
    if runtime_dir then dirs[#dirs + 1] = runtime_dir .. "/hypr/" .. session end
    dirs[#dirs + 1] = "/tmp/hypr/" .. session
    for _, dir in dirs do
        local socket = dir .. "/.socket2.sock"
        local started = mesh.socket_stream(socket)
        if started then
            request_socket = dir .. "/.socket.sock"
            return started
        end
    end
    return nil
end

local function settled_poll_ms()
    if not session then return 0 end
    return event_stream and IDLE_POLL_MS or POLL_MS
end

local IDENTITY_KELVIN = 6000
local DEFAULT_NIGHT_KELVIN = 4500

local function log_warn(message)
    mesh.log.warn("[hyprland-display] " .. message)
end

local function safe_name(name)
    return type(name) == "string" and name:match("^[%w%-%._:]+$") ~= nil
end

local function eval_ok(code)
    local result = mesh.exec("hyprctl", { "eval", code })
    if not result.success or not (result.stdout or ""):find("ok", 1, true) then
        local detail = (result.stderr ~= nil and result.stderr ~= "" and result.stderr)
            or (result.stdout ~= nil and result.stdout ~= "" and result.stdout)
            or ("exit code " .. tostring(result.code))
        log_warn("hyprctl eval failed: " .. detail)
        return false
    end
    return true
end

-- The colour preset each output last reported while enabled. A disabled output
-- reports a default instead of its own.
local color_presets = {}

local function is_hdr(preset)
    return preset == "hdr" or preset == "hdredid"
end

-- The preset for a monitor rule: the reported one, unless `hdr` changes
-- whether the output is in HDR.
local function color_preset(name, hdr)
    local preset = color_presets[name]
    if preset and is_hdr(preset) == hdr then return preset end
    return hdr and "hdr" or "auto"
end

local function read_outputs()
    local text
    local reply = request_socket and mesh.socket_request(request_socket, "j/monitors all")
    if reply and reply.success then
        text = reply.response
    else
        local result = mesh.exec("hyprctl", { "monitors", "all", "-j" })
        if not result.success then return nil end
        text = result.stdout
    end
    local ok, list = pcall(mesh.json.decode, text or "")
    if not ok or type(list) ~= "table" then return nil end
    local outputs, vrr = {}, false
    for _, m in ipairs(list) do
        local disabled = m.disabled == true
        local preset = tostring(m.colorManagementPreset or "")
        if not disabled then color_presets[tostring(m.name or "")] = preset:match("^%w+$") end
        local scale = tonumber(m.scale) or 1
        if scale <= 0 then scale = 1 end
        local width, height = math.floor(tonumber(m.width) or 0), math.floor(tonumber(m.height) or 0)
        -- Odd transforms are the quarter-turn ones: the logical box swaps axes.
        local transform = math.floor(tonumber(m.transform) or 0)
        local rotated = transform % 2 == 1
        local logical_width = math.floor((rotated and height or width) / scale + 0.5)
        local logical_height = math.floor((rotated and width or height) / scale + 0.5)
        local modes = {}
        for _, mode in ipairs(m.availableModes or {}) do modes[#modes + 1] = tostring(mode) end
        outputs[#outputs + 1] = {
            name = tostring(m.name or ""),
            description = tostring(m.description or m.name or ""),
            width = width,
            height = height,
            logical_width = logical_width,
            logical_height = logical_height,
            refresh = tonumber(m.refreshRate) or 0,
            scale = scale,
            transform = transform,
            x = math.floor(tonumber(m.x) or 0),
            y = math.floor(tonumber(m.y) or 0),
            focused = m.focused == true,
            vrr = m.vrr == true,
            hdr = is_hdr(preset),
            disabled = disabled,
            modes = modes,
        }
        if not disabled and m.vrr == true then vrr = true end
    end
    return outputs, vrr
end

-- Nothing announces a temperature set by another client, so a hyprsunset this
-- provider does not own is re-read at most this often unless something forces it.
local EXTERNAL_RECHECK_S = 300
local external_kelvin = nil
local external_read_at = nil

local function read_kelvin(force)
    if sunset and sunset_kelvin then return sunset_kelvin end
    local now = os.time()
    if not force and external_read_at and now - external_read_at < EXTERNAL_RECHECK_S then
        return external_kelvin
    end
    local result = mesh.exec("hyprctl", { "hyprsunset", "temperature" })
    external_read_at = now
    external_kelvin = result.success and tonumber((result.stdout or ""):match("%d+")) or nil
    return external_kelvin
end

-- Saved display profiles live in provider storage as `profiles`, a list of
-- { name, auto, adaptive_sync, primary, outputs = { { name, description, mode,
-- x, y, scale, transform, hdr, disabled } } }. A profile output is matched to a
-- connected one by its description (make, model and serial), which survives a
-- changed connector name; the connector name only breaks ties between identical
-- panels. `primary` is the primary output's description. Outputs a profile does
-- not name keep their current settings.
local MAX_PROFILES = 32
local MAX_NAME = 48
local store = nil
-- The connected monitors' identities at the last read: a change is a hotplug.
local known_key = nil
local pending = nil
local changing = false
local serial = 0
local restore_preview
local PREVIEW_MS = 15000

local function stored_profiles()
    local list = store and store.profiles
    if type(list) ~= "table" then return {} end
    return list
end

local function has_auto_profiles()
    for _, profile in ipairs(stored_profiles()) do
        if profile.auto == true then return true end
    end
    return false
end

local function mode_of(output)
    return string.format("%dx%d@%d", output.width, output.height, math.floor(output.refresh + 0.5))
end

-- Headless and virtual outputs can all have the empty description.
local function output_key(outputs)
    local sorted = {}
    for _, output in ipairs(outputs) do
        local description = tostring(output.description or "")
        sorted[#sorted + 1] = description ~= "" and ("d:" .. description) or ("n:" .. output.name)
    end
    table.sort(sorted)
    return table.concat(sorted, "\n")
end

-- Pairs each entry (by index) with the connected output it describes.
local function resolve_entries(entries, outputs)
    local used, paired = {}, {}
    for i, entry in ipairs(entries) do
        for _, output in ipairs(outputs) do
            if output.name == entry.name and output.description == entry.description and not used[output.name] then
                paired[i], used[output.name] = output, true
                break
            end
        end
    end
    for i, entry in ipairs(entries) do
        if not paired[i] and type(entry.description) == "string" and entry.description ~= "" then
            local match, candidates, remaining = nil, 0, 0
            for j, other in ipairs(entries) do
                if not paired[j] and other.description == entry.description then remaining += 1 end
            end
            for _, output in ipairs(outputs) do
                if output.description == entry.description and not used[output.name] then
                    match, candidates = output, candidates + 1
                end
            end
            if candidates == 1 and remaining == 1 then
                paired[i], used[match.name] = match, true
            end
        end
    end
    return paired
end

local function entry_matches(entry, output)
    local entry_disabled = entry.disabled == true
    local output_disabled = output.disabled == true
    if entry_disabled ~= output_disabled then return false end
    if entry_disabled then return true end
    return entry.mode == mode_of(output)
        and entry.x == output.x and entry.y == output.y
        and math.abs((tonumber(entry.scale) or 1) - output.scale) < 0.001
        and (tonumber(entry.transform) or 0) == (output.transform or 0)
        and (entry.hdr == true) == (output.hdr == true)
end

local function primary_output(profile, paired)
    local match = nil
    for i, entry in ipairs(profile.outputs or {}) do
        local connector = profile.primary_name
        local selected = connector and connector == entry.name
            or (connector == nil and profile.primary and profile.primary ~= "" and entry.description == profile.primary)
        if selected and entry.disabled ~= true then
            if match then return "" end
            match = i
        end
    end
    return match and paired[match] and paired[match].name or ""
end

local function profile_views(outputs, vrr)
    local views, active = {}, ""
    for _, profile in ipairs(stored_profiles()) do
        local entries = profile.outputs or {}
        local paired = resolve_entries(entries, outputs)
        local resolved, equal = 0, true
        for i, entry in ipairs(entries) do
            if paired[i] then
                resolved += 1
                if not entry_matches(entry, paired[i]) then equal = false end
            end
        end
        local complete = resolved == #entries and #entries == #outputs
        local primary = primary_output(profile, paired)
        views[#views + 1] = {
            name = profile.name,
            auto = profile.auto == true,
            outputs = entries,
            adaptive_sync = profile.adaptive_sync == true,
            primary = primary,
            matches_connected = complete,
        }
        if active == "" and complete and equal and (profile.adaptive_sync == true) == (vrr == true) then
            active = profile.name
        end
    end
    return views, active
end

local apply_config

-- A changed set of monitors applies the first automatic profile saved for
-- exactly that set, unless it is already in effect.
local function auto_apply(self)
    if changing or pending then return end
    local key = output_key(state.outputs)
    if key == "" or state.active_profile ~= "" then return end
    for _, profile in ipairs(stored_profiles()) do
        if profile.auto == true and output_key(profile.outputs or {}) == key then
            local paired = resolve_entries(profile.outputs, state.outputs)
            local complete = true
            for index in ipairs(profile.outputs) do
                if not paired[index] then complete = false end
            end
            if complete then
                apply_config(self, profile.outputs, profile.adaptive_sync == true)
                return
            end
        end
    end
end

local hotplug_self = nil
local skip_first_poll = false

local function refresh(force)
    skip_first_poll = false
    local outputs, vrr = read_outputs()
    local kelvin = read_kelvin(force)
    local profiles, active = profile_views(outputs or {}, vrr)
    state = {
        supports_preview = true,
        preview = state.preview,
        available = outputs ~= nil and #outputs > 0,
        outputs = outputs or {},
        adaptive_sync = vrr or false,
        night_light = kelvin ~= nil and kelvin < IDENTITY_KELVIN,
        night_light_kelvin = kelvin or state.night_light_kelvin,
        profiles = profiles,
        active_profile = active,
    }
    if outputs then
        local key = output_key(outputs)
        local plugged = known_key ~= nil and key ~= known_key
        known_key = key
        if plugged and hotplug_self then auto_apply(hotplug_self) end
    end
end

local function find_output(name)
    for _, output in ipairs(state.outputs) do
        if output.name == name then return output end
    end
    return nil
end

-- Hyprland retains a previous disabled flag unless explicitly cleared,
-- but resets an omitted transform and colour preset to normal and auto.
local function monitor_code(output, scale, hdr, mode, x, y, transform)
    return string.format(
        'hl.monitor({ output = "%s", mode = "%s", position = "%dx%d", scale = %s, transform = %d, cm = "%s", disabled = false })',
        output.name, mode or string.format("%dx%d@%d", output.width, output.height, math.floor(output.refresh + 0.5)),
        x or output.x, y or output.y, tostring(scale), transform or output.transform or 0, color_preset(output.name, hdr))
end

local function monitor_disabled_code(name)
    return string.format('hl.monitor({ output = "%s", disabled = true })', name)
end

-- Odd transforms are quarter turns: the logical box swaps axes.
local function logical_size(output, transform)
    local rotated = transform % 2 == 1
    return math.floor((rotated and output.height or output.width) / output.scale + 0.5),
        math.floor((rotated and output.width or output.height) / output.scale + 0.5)
end

local function boxes_overlap(a, b)
    return a.x < b.x + b.w and b.x < a.x + a.w and a.y < b.y + b.h and b.y < a.y + a.h
end

local function apply_vrr(enabled)
    return eval_ok(string.format("hl.config({ misc = { vrr = %d } })", enabled and 1 or 0))
end

local function apply_night(enabled, kelvin)
    local result
    if enabled then
        result = mesh.exec("hyprctl", { "hyprsunset", "temperature", tostring(kelvin) })
    else
        result = mesh.exec("hyprctl", { "hyprsunset", "identity" })
    end
    external_read_at = nil
    if result.success then
        if sunset then sunset_kelvin = enabled and kelvin or IDENTITY_KELVIN end
        return true
    end
    if not enabled then
        -- Nothing tints the screen without a running hyprsunset.
        if sunset then
            mesh.close_stream(sunset)
            sunset = nil
            sunset_kelvin = nil
        end
        return true
    end
    if sunset then
        -- Started moments ago and not answering yet: restart it at the new temperature.
        mesh.close_stream(sunset)
    end
    sunset = mesh.exec_stream("hyprsunset", { "-t", tostring(kelvin) }) or nil
    sunset_kelvin = sunset and kelvin or nil
    if not sunset then
        log_warn("could not start hyprsunset for night light")
    end
    return sunset ~= nil
end

local function needs_events()
    return session ~= nil and (mesh.service.has_consumers() or has_auto_profiles())
end

local function cancel_hotplug_timer()
    if hotplug_timer then
        task.cancel(hotplug_timer)
        hotplug_timer = nil
    end
end

local function schedule_hotplug_refresh()
    cancel_hotplug_timer()
    hotplug_timer = task.delay(EVENT_DELAY_MS, function()
        hotplug_timer = nil
        if not session or mesh.service.has_consumers() or not has_auto_profiles() then return end
        refresh(false)
    end)
end

local function subscribe()
    if not needs_events() or event_stream then return end
    local gen = event_gen
    local stream = subscribe_events()
    -- Looking up the socket yields. Demand or auto profiles can change during the lookup.
    if stream and (gen ~= event_gen or not needs_events() or event_stream ~= nil) then
        mesh.close_stream(stream)
        return
    end
    event_stream = stream
    mesh.service.set_poll_interval(settled_poll_ms())
end

local function sync_event_stream()
    if needs_events() then
        if not event_stream then subscribe() end
    else
        event_gen += 1
        cancel_hotplug_timer()
        if event_stream then mesh.close_stream(event_stream) end
        event_stream = nil
        dirty = false
        mesh.service.set_poll_interval(settled_poll_ms())
    end
end

function on_stream_batch(self, program, lines, id)
    if event_stream == nil or id ~= event_stream.id then return end
    if not mesh.service.has_consumers() then
        if not has_auto_profiles() then return end
        for _, line in lines do
            if HOTPLUG_EVENTS[line:match("^(%w+)>>") or ""] then
                schedule_hotplug_refresh()
                return
            end
        end
        return
    end
    if dirty then return end
    for _, line in lines do
        if WATCHED_EVENTS[line:match("^(%w+)>>") or ""] then
            dirty = true
            mesh.service.set_poll_interval(EVENT_DELAY_MS)
            return
        end
    end
end

function on_stream_closed(self, program, _success, id)
    if sunset ~= nil and id == sunset.id then
        sunset = nil
        sunset_kelvin = nil
        return
    end
    if event_stream ~= nil and id == event_stream.id then
        event_stream = nil
        dirty = false
        cancel_hotplug_timer()
        mesh.service.set_poll_interval(settled_poll_ms())
        -- Nothing polls without consumers, and automatic profiles still need
        -- hotplug events.
        if not mesh.service.has_consumers() then task.delay(POLL_MS, sync_event_stream) end
    end
end

function on_demand(self, active)
    if active then
        cancel_hotplug_timer()
    else
        skip_first_poll = false
        local was_dirty = dirty
        dirty = false
        if was_dirty and has_auto_profiles() and session then
            schedule_hotplug_refresh()
        end
    end
    sync_event_stream()
end

local function restore_outputs(saved)
    local would_enable = 0
    for _, output in ipairs(state.outputs) do
        local saved_disabled = saved["disabled:" .. output.name]
        local want_disabled = saved_disabled == true or (saved_disabled == nil and output.disabled)
        if not want_disabled then would_enable += 1 end
    end
    local restore_enable, restore_disable, keep_positions = {}, {}, {}
    for _, output in ipairs(state.outputs) do
        local saved_disabled = saved["disabled:" .. output.name]
        if not safe_name(output.name) then continue end
        if saved_disabled == true then
            if would_enable > 0 and not output.disabled then
                restore_disable[#restore_disable + 1] = monitor_disabled_code(output.name)
            end
        elseif not output.disabled or saved_disabled == false then
            local scale = tonumber(saved["scale:" .. output.name])
            if scale and (scale < 0.5 or scale > 4) then scale = nil end
            local hdr = saved["hdr:" .. output.name]
            if hdr == nil then hdr = output.hdr end
            local mode = saved["mode:" .. output.name]
            if type(mode) ~= "string" or not mode:match("^%d+x%d+@%d+$") then mode = nil end
            local px, py = tostring(saved["pos:" .. output.name] or ""):match("^(%-?%d+)x(%-?%d+)$")
            px, py = tonumber(px), tonumber(py)
            local transform = tonumber(saved["transform:" .. output.name])
            if transform and (transform % 1 ~= 0 or transform < 0 or transform > 7) then transform = nil end
            local turned = transform ~= nil and transform ~= output.transform
            local moved = px ~= nil and (px ~= output.x or py ~= output.y)
            local reenable = saved_disabled == false and output.disabled
            local resized = (scale and math.abs(scale - output.scale) > 0.001) or (mode and mode ~= mode_of(output))
            if reenable or resized or hdr ~= output.hdr or moved or turned then
                restore_enable[#restore_enable + 1] = monitor_code(output, scale or output.scale, hdr == true, mode, px, py, transform)
            elseif px then
                keep_positions[#keep_positions + 1] = monitor_code(output, output.scale, output.hdr)
            end
        end
    end
    if #restore_enable + #restore_disable == 0 then return false end
    -- Pin the saved anchors in the same eval. Changing even one monitor
    -- lets Hyprland auto-place every other output it still considers free.
    local restore = keep_positions
    for _, code in ipairs(restore_enable) do restore[#restore + 1] = code end
    for _, code in ipairs(restore_disable) do restore[#restore + 1] = code end
    -- One eval, so the compositor sees the whole saved arrangement at once.
    eval_ok(table.concat(restore, "\n"))
    return true
end

function start(self)
    store = self.storage
    hotplug_self = self
    if type(mesh.env) == "function" and mesh.service.has_capability("env.read:HYPRLAND_INSTANCE_SIGNATURE") then
        local sig = mesh.env("HYPRLAND_INSTANCE_SIGNATURE")
        session = (sig and sig ~= "") and sig or nil
    else
        session = shell_value("printf '%s' \"$HYPRLAND_INSTANCE_SIGNATURE\"")
    end
    if not session then
        mesh.service.set_poll_interval(0)
        return
    end
    sync_event_stream()
    local saved = self.storage
    local unfinished = saved.preview_restore
    if type(unfinished) == "table" then
        if unfinished.session == session then
            changing = true
            restore_preview(self, unfinished)
            changing = false
        else
            saved.preview_restore = nil
        end
    end
    if saved.restored_session == session then
        if mesh.service.has_consumers() then
            refresh(true)
            skip_first_poll = event_stream ~= nil
        elseif has_auto_profiles() then
            local outputs = read_outputs()
            if outputs then known_key = output_key(outputs) end
        end
        return
    end
    refresh(true)
    saved.restored_session = session
    local applied = false
    if saved.adaptive_sync ~= nil and saved.adaptive_sync ~= state.adaptive_sync then
        apply_vrr(saved.adaptive_sync == true)
        applied = true
    end
    if saved.night_light ~= nil then
        apply_night(saved.night_light == true, tonumber(saved.night_light_kelvin) or DEFAULT_NIGHT_KELVIN)
        applied = true
    end
    if restore_outputs(saved) then
        applied = true
        -- Loading a compositor plugin can reload Hyprland's config just
        -- after the initial eval. Verify once after startup has settled.
        local initial_outputs = known_key
        task.delay(1500, function()
            if changing or pending or known_key ~= initial_outputs then return end
            refresh(false)
            if changing or pending or known_key ~= initial_outputs then return end
            if restore_outputs(saved) then refresh(true) end
        end)
    end
    if mesh.service.has_consumers() then
        if applied then refresh(true) end
        skip_first_poll = event_stream ~= nil
    end
end

function on_poll(self)
    if not session or not mesh.service.has_consumers() then return end
    if skip_first_poll then
        skip_first_poll = false
        if event_stream ~= nil and not dirty then return end
    end
    -- Hyprland drops a subscriber that falls behind while it keeps running.
    subscribe()
    refresh(dirty)
    if dirty then
        dirty = false
        mesh.service.set_poll_interval(settled_poll_ms())
    end
end

local function busy()
    return { ok = false, error = "confirm or revert the pending display change first" }
end

local function set_scale(self, payload)
    local output = find_output(payload.name)
    local scale = tonumber(payload.scale)
    if not output or not safe_name(output.name) or not scale or scale < 0.5 or scale > 4 then
        return { ok = false, error = "invalid output or scale" }
    end
    if output.disabled then return { ok = false, error = "output is disabled" } end
    local ok = eval_ok(monitor_code(output, scale, output.hdr))
    if ok then self.storage["scale:" .. output.name] = scale end
    refresh(true)
    return { ok = ok }
end

function on_command_set_scale(self)
    if pending or changing then return busy() end
    return set_scale(self, mesh.service.payload())
end

local function set_hdr(self, payload)
    local output = find_output(payload.name)
    if not output or not safe_name(output.name) then
        return { ok = false, error = "unknown output" }
    end
    if output.disabled then return { ok = false, error = "output is disabled" } end
    local enabled = payload.enabled == true
    local ok = eval_ok(monitor_code(output, output.scale, enabled))
    if ok then self.storage["hdr:" .. output.name] = enabled end
    refresh(true)
    return { ok = ok }
end

function on_command_set_hdr(self)
    if pending or changing then return busy() end
    return set_hdr(self, mesh.service.payload())
end

function on_command_set_adaptive_sync(self)
    if pending or changing then return busy() end
    local enabled = mesh.service.payload().enabled == true
    local ok = apply_vrr(enabled)
    if ok then self.storage.adaptive_sync = enabled end
    refresh(true)
    return { ok = ok }
end

function on_command_set_night_light(self)
    local payload = mesh.service.payload()
    local enabled = payload.enabled == true
    local kelvin = math.max(1000, math.min(6000, math.floor(tonumber(payload.kelvin) or DEFAULT_NIGHT_KELVIN)))
    local ok = apply_night(enabled, kelvin)
    if ok then
        self.storage.night_light = enabled
        self.storage.night_light_kelvin = kelvin
    end
    refresh(true)
    return { ok = ok }
end

local function set_mode(self, payload)
    local output = find_output(payload.name)
    local width, height, hz = tostring(payload.mode or ""):match("^(%d+)x(%d+)@([%d%.]+)")
    if not output or not safe_name(output.name) or not width or not tonumber(hz) then
        return { ok = false, error = "invalid output or mode" }
    end
    if output.disabled then return { ok = false, error = "output is disabled" } end
    local mode = string.format("%sx%s@%d", width, height, math.floor(tonumber(hz) + 0.5))
    local ok = eval_ok(monitor_code(output, output.scale, output.hdr, mode))
    if ok then self.storage["mode:" .. output.name] = mode end
    refresh(true)
    return { ok = ok }
end

function on_command_set_mode(self)
    if pending or changing then return busy() end
    return set_mode(self, mesh.service.payload())
end

local function valid_transform(value)
    local n = tonumber(value)
    if n == nil or n ~= math.floor(n) or n < 0 or n > 7 then return nil end
    return n
end

-- Moves every output that overlaps an already placed one away from it along the
-- axis of least penetration, repeating so a pushed output can push the next.
-- `placed` names the outputs that stay put. Returns false if no arrangement
-- without overlap is found.
local function push_apart(boxes, placed)
    for _ = 1, #boxes + 1 do
        local moved = false
        for _, a in ipairs(boxes) do
            if placed[a.name] then
                for _, b in ipairs(boxes) do
                    if b ~= a and boxes_overlap(a, b) and not placed[b.name] then
                        local options = {
                            { cost = a.x + a.w - b.x, dx = a.x + a.w - b.x, dy = 0 },
                            { cost = b.x + b.w - a.x, dx = a.x - b.x - b.w, dy = 0 },
                            { cost = a.y + a.h - b.y, dx = 0, dy = a.y + a.h - b.y },
                            { cost = b.y + b.h - a.y, dx = 0, dy = a.y - b.y - b.h },
                        }
                        local best = options[1]
                        for _, option in ipairs(options) do
                            if option.cost < best.cost then best = option end
                        end
                        b.x, b.y = b.x + best.dx, b.y + best.dy
                        b.pushed = true
                        moved = true
                    end
                end
            end
        end
        -- An output nudged this pass anchors the next one.
        for _, b in ipairs(boxes) do if b.pushed then placed[b.name] = true end end
        if not moved then break end
    end
    for i = 1, #boxes do
        for j = i + 1, #boxes do
            if boxes_overlap(boxes[i], boxes[j]) then return false end
        end
    end
    return true
end

-- Applies positions (logical px) and transforms for the named outputs; unnamed
-- outputs and omitted fields keep their values. The merged arrangement must not
-- overlap unless `push` is set, which instead moves the outputs a turned output
-- now overlaps (see push_apart). All rules go to the compositor in one eval so
-- it never sees an intermediate arrangement.
local function apply_layout(self, entries, push)
    if type(entries) ~= "table" or #entries == 0 then
        return { ok = false, error = "no positions" }
    end
    local target = {}
    for _, output in ipairs(state.outputs) do
        target[output.name] = { x = output.x, y = output.y, transform = output.transform or 0 }
    end
    local anchors = {}
    for _, entry in ipairs(entries) do
        local output = type(entry) == "table" and find_output(entry.name) or nil
        if not output or output.disabled or not safe_name(output.name) then
            return { ok = false, error = "invalid output or position" }
        end
        local has_x, has_y = entry.x ~= nil, entry.y ~= nil
        local x, y = tonumber(entry.x), tonumber(entry.y)
        if has_x ~= has_y or (has_x and (not x or not y)) then
            return { ok = false, error = "invalid output or position" }
        end
        if has_x then target[output.name].x, target[output.name].y = math.floor(x + 0.5), math.floor(y + 0.5) end
        if entry.transform ~= nil then
            local transform = valid_transform(entry.transform)
            if not transform then return { ok = false, error = "invalid transform" } end
            target[output.name].transform = transform
        end
        anchors[output.name] = true
    end
    local boxes = {}
    for _, output in ipairs(state.outputs) do
        if not output.disabled then
            local at = target[output.name]
            local w, h = logical_size(output, at.transform)
            boxes[#boxes + 1] = { name = output.name, x = at.x, y = at.y, w = w, h = h }
        end
    end
    if push then
        if not push_apart(boxes, anchors) then return { ok = false, error = "outputs would overlap" } end
        for _, box in ipairs(boxes) do
            target[box.name].x, target[box.name].y = box.x, box.y
        end
    else
        for i = 1, #boxes do
            for j = i + 1, #boxes do
                if boxes_overlap(boxes[i], boxes[j]) then
                    return { ok = false, error = "outputs would overlap" }
                end
            end
        end
    end
    local codes, changed = {}, {}
    for _, output in ipairs(state.outputs) do
        if not output.disabled then
            local at = target[output.name]
            if at.x ~= output.x or at.y ~= output.y or at.transform ~= (output.transform or 0) then
                codes[#codes + 1] = monitor_code(output, output.scale, output.hdr, nil, at.x, at.y, at.transform)
                changed[#changed + 1] = output.name
            end
        end
    end
    if #codes == 0 then return { ok = true } end
    local ok = eval_ok(table.concat(codes, "\n"))
    if ok then
        for _, name in ipairs(changed) do
            self.storage["pos:" .. name] = string.format("%dx%d", target[name].x, target[name].y)
            self.storage["transform:" .. name] = target[name].transform
        end
    end
    refresh(true)
    return { ok = ok }
end

function on_command_set_layout(self)
    if pending or changing then return busy() end
    return apply_layout(self, mesh.service.payload().positions, false)
end

function on_command_set_position(self)
    if pending or changing then return busy() end
    local payload = mesh.service.payload()
    return apply_layout(self, { { name = payload.name, x = payload.x, y = payload.y } }, false)
end

-- The output keeps its top-left corner; outputs its new logical box overlaps
-- are pushed aside, so one command never fails for geometry alone.
local function set_transform(self, payload)
    if valid_transform(payload.transform) == nil then return { ok = false, error = "invalid transform" } end
    return apply_layout(self, { { name = payload.name, transform = payload.transform } }, true)
end

function on_command_set_transform(self)
    if pending or changing then return busy() end
    return set_transform(self, mesh.service.payload())
end

local function mode_available(output, mode)
    if #output.modes == 0 then return true end
    local w, h, hz = mode:match("^(%d+)x(%d+)@(%d+)$")
    for _, available in ipairs(output.modes) do
        local aw, ah, ahz = available:match("^(%d+)x(%d+)@([%d%.]+)")
        if aw == w and ah == h and math.floor(tonumber(ahz) + 0.5) == tonumber(hz) then return true end
    end
    return false
end

local function fallback_mode(output)
    if output.width > 0 and output.height > 0 then
        return mode_of(output)
    end
    if #output.modes > 0 then
        local mw, mh, mhz = output.modes[1]:match("^(%d+)x(%d+)@([%d%.]+)")
        if mw then
            return string.format("%sx%s@%d", mw, mh, math.floor(tonumber(mhz) + 0.5))
        end
    end
    return "preferred"
end

local function set_enabled(self, payload)
    local output = find_output(payload.name)
    if not output or not safe_name(output.name) then
        return { ok = false, error = "unknown output" }
    end
    local enabled = payload.enabled == true
    if not enabled then
        if output.disabled then return { ok = true } end
        local remaining = 0
        for _, other in ipairs(state.outputs) do
            if other.name ~= output.name and not other.disabled then
                remaining += 1
            end
        end
        if remaining == 0 then
            return { ok = false, error = "cannot disable every output" }
        end
        local ok = eval_ok(monitor_disabled_code(output.name))
        if ok then self.storage["disabled:" .. output.name] = true end
        refresh(true)
        return { ok = ok }
    end
    if not output.disabled then return { ok = true } end
    local saved = self.storage
    local scale = tonumber(saved["scale:" .. output.name]) or output.scale
    local hdr = saved["hdr:" .. output.name]
    if hdr == nil then hdr = output.hdr end
    local mode = saved["mode:" .. output.name]
    if type(mode) ~= "string" or not mode:match("^%d+x%d+@%d+$") or not mode_available(output, mode) then
        mode = fallback_mode(output)
    end
    local px, py = tostring(saved["pos:" .. output.name] or ""):match("^(%-?%d+)x(%-?%d+)$")
    local x, y = tonumber(px) or output.x, tonumber(py) or output.y
    local transform = valid_transform(saved["transform:" .. output.name]) or output.transform or 0
    local ok = eval_ok(monitor_code(output, scale, hdr == true, mode, x, y, transform))
    if ok then self.storage["disabled:" .. output.name] = false end
    refresh(true)
    return { ok = ok }
end

function on_command_set_enabled(self)
    if pending or changing then return busy() end
    return set_enabled(self, mesh.service.payload())
end

-- Applies full output settings (mode, position, scale, transform, HDR, disabled)
-- and the global adaptive-sync setting to the connected outputs the entries
-- describe, in one eval, and refuses a result that overlaps or disables every
-- output. Entries with no connected output are ignored and outputs without an
-- entry stay as they are.
apply_config = function(self, entries, adaptive_sync)
    if type(entries) ~= "table" or #entries == 0 then return { ok = false, error = "no outputs" } end
    local paired = resolve_entries(entries, state.outputs)
    local target, changed = {}, {}
    for _, output in ipairs(state.outputs) do
        target[output.name] = {
            mode = mode_of(output), x = output.x, y = output.y, scale = output.scale,
            transform = output.transform or 0, hdr = output.hdr == true,
            disabled = output.disabled == true,
        }
    end
    local matched = 0
    for i, entry in ipairs(entries) do
        local output = paired[i]
        if output then
            if not safe_name(output.name) then return { ok = false, error = "invalid output" } end
            local at = target[output.name]
            if entry.disabled == true then
                at.disabled = true
            else
                local x, y, scale = tonumber(entry.x), tonumber(entry.y), tonumber(entry.scale)
                local transform = valid_transform(entry.transform)
                if not x or not y or not scale or scale < 0.5 or scale > 4 or not transform
                    or type(entry.mode) ~= "string" or not entry.mode:match("^%d+x%d+@%d+$") then
                    return { ok = false, error = "invalid profile output" }
                end
                at.disabled = false
                at.x, at.y, at.scale, at.transform, at.hdr = math.floor(x + 0.5), math.floor(y + 0.5), scale, transform, entry.hdr == true
                -- A mode this panel no longer offers keeps the one in use.
                if mode_available(output, entry.mode) then
                    at.mode = entry.mode
                elseif output.disabled then
                    at.mode = fallback_mode(output)
                end
            end
            matched += 1
            changed[#changed + 1] = output
        end
    end
    if matched == 0 then return { ok = false, error = "no connected output matches" } end
    local enabled_count = 0
    for _, output in ipairs(state.outputs) do
        if not target[output.name].disabled then enabled_count += 1 end
    end
    if enabled_count == 0 then return { ok = false, error = "cannot disable every output" } end
    local boxes = {}
    for _, output in ipairs(state.outputs) do
        local at = target[output.name]
        if not at.disabled then
            local w, h = at.mode:match("^(%d+)x(%d+)@")
            if w and h then
                local rotated = at.transform % 2 == 1
                local pw, ph = tonumber(rotated and h or w), tonumber(rotated and w or h)
                boxes[#boxes + 1] = {
                    name = output.name, x = at.x, y = at.y,
                    w = math.floor(pw / at.scale + 0.5), h = math.floor(ph / at.scale + 0.5),
                }
            end
        end
    end
    for i = 1, #boxes do
        for j = i + 1, #boxes do
            if boxes_overlap(boxes[i], boxes[j]) then return { ok = false, error = "outputs would overlap" } end
        end
    end
    -- Enable/configure rules run before disable rules so the compositor never
    -- passes through zero active outputs while swapping screens in one eval.
    local enable_codes, disable_codes, touched = {}, {}, {}
    for _, output in ipairs(changed) do
        local at = target[output.name]
        touched[#touched + 1] = output.name
        if at.disabled then
            if not output.disabled then
                disable_codes[#disable_codes + 1] = monitor_disabled_code(output.name)
            end
        elseif output.disabled
            or at.mode ~= mode_of(output) or at.x ~= output.x or at.y ~= output.y
            or math.abs(at.scale - output.scale) > 0.001 or at.transform ~= (output.transform or 0)
            or at.hdr ~= (output.hdr == true) then
            enable_codes[#enable_codes + 1] = monitor_code(output, at.scale, at.hdr, at.mode, at.x, at.y, at.transform)
        end
    end
    local codes = {}
    for _, code in ipairs(enable_codes) do codes[#codes + 1] = code end
    for _, code in ipairs(disable_codes) do codes[#codes + 1] = code end
    local vrr_changed = type(adaptive_sync) == "boolean" and adaptive_sync ~= state.adaptive_sync
    if vrr_changed then
        codes[#codes + 1] = string.format("hl.config({ misc = { vrr = %d } })", adaptive_sync and 1 or 0)
    end
    local ok = true
    if #codes > 0 then ok = eval_ok(table.concat(codes, "\n")) end
    if ok then
        for _, name in ipairs(touched) do
            local at = target[name]
            self.storage["disabled:" .. name] = at.disabled
            if not at.disabled then
                self.storage["pos:" .. name] = string.format("%dx%d", at.x, at.y)
                self.storage["transform:" .. name] = at.transform
                self.storage["scale:" .. name] = at.scale
                self.storage["mode:" .. name] = at.mode
                self.storage["hdr:" .. name] = at.hdr
            end
        end
        if vrr_changed then self.storage.adaptive_sync = adaptive_sync end
    end
    refresh(true)
    return { ok = ok }
end

local function clean_name(value)
    if type(value) ~= "string" then return nil end
    local name = value:gsub("^%s+", ""):gsub("%s+$", "")
    if name == "" or #name > MAX_NAME or name:find("%c") then return nil end
    return name
end

local function profile_index(list, name)
    for i, profile in ipairs(list) do
        if profile.name == name then return i end
    end
    return nil
end

local function capture_config()
    local entries = {}
    for _, output in ipairs(state.outputs) do
        entries[#entries + 1] = {
            name = output.name, description = output.description, mode = mode_of(output),
            x = output.x, y = output.y, scale = output.scale, transform = output.transform or 0,
            hdr = output.hdr == true, disabled = output.disabled == true,
        }
    end
    return { outputs = entries, adaptive_sync = state.adaptive_sync, session = session }
end

-- Only Keep copies the tentative writes into the durable configuration.
-- The recovery record is scoped to the current compositor instance.
restore_preview = function(self, original)
    refresh(true)
    local result = apply_config({ storage = {} }, original.outputs, original.adaptive_sync)
    if result.ok then
        self.storage.preview_restore = nil
    else
        log_warn("could not restore the previous display configuration")
    end
    return result
end

local function finish_preview(self, current, keep, automatic)
    changing = true
    if not automatic then task.cancel(current.timer) end
    pending = nil
    local result = { ok = true }
    if keep then
        for key, value in pairs(current.writes) do self.storage[key] = value end
        self.storage.preview_restore = nil
    else
        result = restore_preview(self, current.original)
    end
    state.preview.status = not result.ok and "failed" or keep and "kept" or automatic and "expired" or "reverted"
    changing = false
    return result
end

local function apply_change(self, change, view)
    if change.kind == "profile" then
        for _, profile in ipairs(stored_profiles()) do
            if profile.name == change.name then
                view.primary = primary_output(profile, resolve_entries(profile.outputs, state.outputs))
                return apply_config(self, profile.outputs, profile.adaptive_sync == true)
            end
        end
        return { ok = false, error = "unknown profile" }
    elseif change.kind == "transform" then
        view.transform = valid_transform(change.transform) or 0
        return set_transform(self, change)
    elseif change.kind == "scale" then
        return set_scale(self, change)
    elseif change.kind == "mode" then
        return set_mode(self, change)
    elseif change.kind == "enabled" and type(change.enabled) == "boolean" then
        return set_enabled(self, change)
    elseif change.kind == "hdr" and type(change.enabled) == "boolean" then
        return set_hdr(self, change)
    end
    return { ok = false, error = "invalid display change" }
end

function on_command_preview_change(self)
    local change = mesh.service.payload().change
    if not session or type(change) ~= "table" or type(change.name) ~= "string" then
        return { ok = false, error = "invalid display change" }
    end
    if changing or (pending and (change.kind ~= state.preview.kind or change.name ~= state.preview.name)) then
        return busy()
    end
    changing = true
    local previous = pending
    if previous then task.cancel(previous.timer) end
    refresh(false)
    if #state.outputs == 0 then
        if previous then
            pending = nil
            state.preview.status = "failed"
        end
        changing = false
        return { ok = false, error = "no outputs" }
    end
    local original = previous and previous.original or capture_config()
    self.storage.preview_restore = original
    local writes = setmetatable({}, { __index = function(_, key) return self.storage[key] end })
    if previous then
        for key, value in pairs(previous.writes) do writes[key] = value end
    end
    local view = empty_preview()
    view.kind, view.name = change.kind, change.name
    local result = apply_change({ storage = writes }, change, view)
    if not result.ok then
        pending = nil
        local reverted = restore_preview(self, original)
        state.preview.status = reverted.ok and "reverted" or "failed"
        changing = false
        return result
    end
    serial += 1
    local now = task.now()
    view.id = string.format("%.6f/%d", now, serial)
    view.expires, view.status = now + PREVIEW_MS / 1000, "pending"
    state.preview = view
    local current = { original = original, writes = writes }
    pending = current
    current.timer = task.delay(PREVIEW_MS, function()
        if pending == current and not changing then finish_preview(self, current, false, true) end
    end)
    changing = false
    return result
end

function on_command_finish_preview(self)
    local payload = mesh.service.payload()
    if changing or not pending or payload.id ~= state.preview.id then
        return { ok = false, error = "the display preview is no longer active" }
    end
    return finish_preview(self, pending, payload.keep == true, false)
end

local function write_profiles(self, list)
    self.storage.profiles = list
    refresh(false)
    return { ok = true }
end

-- Captures every connected output's mode, position, scale, transform and HDR
-- plus the global adaptive-sync setting. `primary` names the primary output
-- (it may be empty); a profile saved under an existing name replaces it and
-- keeps its automatic flag.
function on_command_save_profile(self)
    if pending or changing then return busy() end
    local payload = mesh.service.payload()
    local name = clean_name(payload.name)
    if not name then return { ok = false, error = "invalid name" } end
    if #state.outputs == 0 then return { ok = false, error = "no outputs" } end
    local list = stored_profiles()
    local index = profile_index(list, name)
    if not index and #list >= MAX_PROFILES then return { ok = false, error = "too many profiles" } end
    local record = capture_config()
    record.session = nil
    record.name, record.auto = name, index ~= nil and list[index].auto == true or false
    local primary = find_output(payload.primary)
    record.primary = primary and not primary.disabled and primary.description or ""
    record.primary_name = primary and not primary.disabled and primary.name or ""
    if index then list[index] = record else list[#list + 1] = record end
    return write_profiles(self, list)
end

function on_command_apply_profile(self)
    if pending or changing then return busy() end
    local name = mesh.service.payload().name
    for _, profile in ipairs(stored_profiles()) do
        if profile.name == name then
            return apply_config(self, profile.outputs, profile.adaptive_sync == true)
        end
    end
    return { ok = false, error = "unknown profile" }
end

function on_command_apply_config(self)
    if pending or changing then return busy() end
    local payload = mesh.service.payload()
    return apply_config(self, payload.outputs, payload.adaptive_sync)
end

function on_command_delete_profile(self)
    if pending or changing then return busy() end
    local list = stored_profiles()
    local index = profile_index(list, mesh.service.payload().name)
    if not index then return { ok = false, error = "unknown profile" } end
    table.remove(list, index)
    local result = write_profiles(self, list)
    sync_event_stream()
    return result
end

function on_command_rename_profile(self)
    if pending or changing then return busy() end
    local payload = mesh.service.payload()
    local new_name = clean_name(payload.new_name)
    local list = stored_profiles()
    local index = profile_index(list, payload.name)
    if not index then return { ok = false, error = "unknown profile" } end
    if not new_name then return { ok = false, error = "invalid name" } end
    if new_name ~= payload.name and profile_index(list, new_name) then return { ok = false, error = "name in use" } end
    list[index].name = new_name
    return write_profiles(self, list)
end

function on_command_set_profile_auto(self)
    if pending or changing then return busy() end
    local payload = mesh.service.payload()
    local list = stored_profiles()
    local index = profile_index(list, payload.name)
    if not index then return { ok = false, error = "unknown profile" } end
    list[index].auto = payload.enabled == true
    local result = write_profiles(self, list)
    sync_event_stream()
    return result
end
