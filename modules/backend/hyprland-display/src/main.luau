-- Display outputs, adaptive sync, HDR and night light for Hyprland.
--
-- Hyprland's Lua config does not accept `hyprctl keyword`, so changes go
-- through `hyprctl eval`. They are runtime-only: they are persisted in
-- `self.storage` and re-applied on the first start in a Hyprland session.
-- A provider restarted within the same session (a profile switch, a crash
-- recovery) leaves the outputs alone: re-applying a monitor rule makes the
-- compositor re-configure the output, which blanks the screen.

state = {
    available = false,
    outputs = {},
    night_light = false,
    night_light_kelvin = 4500,
    adaptive_sync = false,
}

local POLL_MS = 3000

-- Hyprland's event socket (.socket2.sock) announces the changes this provider
-- shows, so it re-reads shortly after one of those events and otherwise polls
-- slowly. Without the socket it keeps the original poll.
local WATCHED_EVENTS = { monitoradded = true, monitoraddedv2 = true, monitorremoved = true, monitorremovedv2 = true, focusedmon = true, focusedmonv2 = true, configreloaded = true }
local IDLE_POLL_MS = 60000
local EVENT_DELAY_MS = 300
local event_stream = nil
local reopen = false
-- Hyprland's request socket beside the event socket; the monitor list is read
-- there instead of starting `hyprctl`.
local request_socket = nil
local dirty = false
-- The Hyprland instance signature. hyprctl cannot reach a compositor without
-- it, so outside Hyprland the provider neither polls nor spawns helpers.
local session = nil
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
    local xdg = shell_value("printf '%s' \"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}\"")
    if xdg then dirs[#dirs + 1] = xdg .. "/hypr/" .. session end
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

function on_stream_batch(self, program, lines, id)
    if event_stream == nil or id ~= event_stream.id or dirty then return end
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
        mesh.service.set_poll_interval(settled_poll_ms())
    end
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

local function read_outputs()
    local text
    local reply = request_socket and mesh.socket_request(request_socket, "j/monitors")
    if reply and reply.success then
        text = reply.response
    else
        local result = mesh.exec("hyprctl", { "monitors", "-j" })
        if not result.success then return nil end
        text = result.stdout
    end
    local ok, list = pcall(mesh.json.decode, text or "")
    if not ok or type(list) ~= "table" then return nil end
    local outputs, vrr = {}, false
    for _, m in ipairs(list) do
        local preset = tostring(m.colorManagementPreset or "")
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
            hdr = preset == "hdr" or preset == "hdredid",
            modes = modes,
        }
        if m.vrr == true then vrr = true end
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

local function refresh(force)
    local outputs, vrr = read_outputs()
    local kelvin = read_kelvin(force)
    state = {
        available = outputs ~= nil and #outputs > 0,
        outputs = outputs or {},
        adaptive_sync = vrr or false,
        night_light = kelvin ~= nil and kelvin < IDENTITY_KELVIN,
        night_light_kelvin = kelvin or state.night_light_kelvin,
    }
end

local function find_output(name)
    for _, output in ipairs(state.outputs) do
        if output.name == name then return output end
    end
    return nil
end

-- Every rule restates the output's transform: a rule that omitted it would
-- reset a rotated output to normal.
local function monitor_code(output, scale, hdr, mode, x, y, transform)
    return string.format(
        'hl.monitor({ output = "%s", mode = "%s", position = "%dx%d", scale = %s, transform = %d, cm = "%s" })',
        output.name, mode or string.format("%dx%d@%d", output.width, output.height, math.floor(output.refresh + 0.5)),
        x or output.x, y or output.y, tostring(scale), transform or output.transform or 0, hdr and "hdr" or "auto")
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

local function subscribe()
    local stream = subscribe_events()
    -- Looking up the socket yields. Demand can disappear during the lookup.
    if stream and (reopen or not mesh.service.has_consumers()) then
        mesh.close_stream(stream)
        return
    end
    event_stream = stream
    mesh.service.set_poll_interval(settled_poll_ms())
end

function on_demand(self, active)
    reopen = active
    if active then return end
    if event_stream then mesh.close_stream(event_stream) end
    event_stream = nil
    dirty = false
end

function start(self)
    session = shell_value("printf '%s' \"$HYPRLAND_INSTANCE_SIGNATURE\"")
    if not session then
        mesh.service.set_poll_interval(0)
        return
    end
    if mesh.service.has_consumers() then subscribe() end
    local saved = self.storage
    if saved.restored_session == session then
        if mesh.service.has_consumers() then refresh(true) end
        return
    end
    refresh(true)
    saved.restored_session = session
    if saved.adaptive_sync ~= nil and saved.adaptive_sync ~= state.adaptive_sync then
        apply_vrr(saved.adaptive_sync == true)
    end
    if saved.night_light ~= nil then
        apply_night(saved.night_light == true, tonumber(saved.night_light_kelvin) or DEFAULT_NIGHT_KELVIN)
    end
    local restore = {}
    for _, output in ipairs(state.outputs) do
        local scale = saved["scale:" .. output.name]
        local hdr = saved["hdr:" .. output.name]
        local mode = saved["mode:" .. output.name]
        local px, py = tostring(saved["pos:" .. output.name] or ""):match("^(%-?%d+)x(%-?%d+)$")
        px, py = tonumber(px), tonumber(py)
        local transform = tonumber(saved["transform:" .. output.name])
        local turned = transform ~= nil and transform ~= output.transform
        local moved = px ~= nil and (px ~= output.x or py ~= output.y)
        if (scale ~= nil and tonumber(scale) ~= output.scale) or (hdr ~= nil and hdr ~= output.hdr) or mode ~= nil or moved or turned then
            restore[#restore + 1] = monitor_code(output, tonumber(scale) or output.scale, hdr == true, mode, px, py, transform)
        end
    end
    -- One eval, so the compositor sees the whole saved arrangement at once.
    if #restore > 0 then eval_ok(table.concat(restore, "\n")) end
    if mesh.service.has_consumers() then refresh(true) end
end

function on_poll(self)
    if not session then return end
    if reopen then
        reopen = false
        subscribe()
    end
    if not mesh.service.has_consumers() then return end
    refresh(dirty)
    if dirty then
        dirty = false
        mesh.service.set_poll_interval(settled_poll_ms())
    end
end

function on_command_set_scale(self)
    local payload = mesh.service.payload()
    local output = find_output(payload.name)
    local scale = tonumber(payload.scale)
    if not output or not safe_name(output.name) or not scale or scale < 0.5 or scale > 4 then
        return { ok = false, error = "invalid output or scale" }
    end
    local ok = eval_ok(monitor_code(output, scale, output.hdr))
    if ok then self.storage["scale:" .. output.name] = scale end
    refresh(true)
    return { ok = ok }
end

function on_command_set_hdr(self)
    local payload = mesh.service.payload()
    local output = find_output(payload.name)
    if not output or not safe_name(output.name) then
        return { ok = false, error = "unknown output" }
    end
    local enabled = payload.enabled == true
    local ok = eval_ok(monitor_code(output, output.scale, enabled))
    if ok then self.storage["hdr:" .. output.name] = enabled end
    refresh(true)
    return { ok = ok }
end

function on_command_set_adaptive_sync(self)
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

function on_command_set_mode(self)
    local payload = mesh.service.payload()
    local output = find_output(payload.name)
    local width, height, hz = tostring(payload.mode or ""):match("^(%d+)x(%d+)@([%d%.]+)")
    if not output or not safe_name(output.name) or not width then
        return { ok = false, error = "invalid output or mode" }
    end
    local mode = string.format("%sx%s@%d", width, height, math.floor(tonumber(hz) + 0.5))
    local ok = eval_ok(monitor_code(output, output.scale, output.hdr, mode))
    if ok then self.storage["mode:" .. output.name] = mode end
    refresh(true)
    return { ok = ok }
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
        if not output or not safe_name(output.name) then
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
        local at = target[output.name]
        local w, h = logical_size(output, at.transform)
        boxes[#boxes + 1] = { name = output.name, x = at.x, y = at.y, w = w, h = h }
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
        local at = target[output.name]
        if at.x ~= output.x or at.y ~= output.y or at.transform ~= (output.transform or 0) then
            codes[#codes + 1] = monitor_code(output, output.scale, output.hdr, nil, at.x, at.y, at.transform)
            changed[#changed + 1] = output.name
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
    return apply_layout(self, mesh.service.payload().positions, false)
end

function on_command_set_position(self)
    local payload = mesh.service.payload()
    return apply_layout(self, { { name = payload.name, x = payload.x, y = payload.y } }, false)
end

-- The output keeps its top-left corner; outputs its new logical box overlaps
-- are pushed aside, so one command never fails for geometry alone.
function on_command_set_transform(self)
    local payload = mesh.service.payload()
    if valid_transform(payload.transform) == nil then return { ok = false, error = "invalid transform" } end
    return apply_layout(self, { { name = payload.name, transform = payload.transform } }, true)
end
