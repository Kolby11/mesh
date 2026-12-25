-- Pointer, touchpad and cursor options for Hyprland, and its keyboard layout.
--
-- Changes go through `hyprctl eval` and are runtime-only, so the last values
-- are kept in `self.storage` and re-applied at start.

state = {
    available = false,
    pointer_speed = 0,
    natural_scroll = false,
    tap_to_click = true,
    disable_while_typing = true,
    left_handed = false,
    cursor_size = 24,
    keyboard_layout = "",
    keyboard_layouts = 0,
}

local POLL_MS = 5000

-- Hyprland's event socket (.socket2.sock) announces the changes this provider
-- shows, so it re-reads shortly after one of those events and otherwise polls
-- slowly. Without the socket it keeps the original poll.
local WATCHED_EVENTS = { configreloaded = true }
local IDLE_POLL_MS = 60000
local EVENT_DELAY_MS = 300
local event_stream = nil
local reopen = false
-- Hyprland's request socket beside the event socket; option reads go there
-- instead of starting `hyprctl` once per option.
local request_socket = nil
local dirty = false
-- The Hyprland instance signature, looked up once (false when absent).
-- hyprctl cannot reach a compositor without it, so outside Hyprland the
-- provider neither polls nor spawns helpers.
local session = nil
local runtime_dir = nil

local function shell_value(script)
    local result = mesh.exec("sh", { "-c", script })
    local value = result.success and (result.stdout or ""):gsub("%s+$", "") or ""
    return value ~= "" and value or nil
end

local function hyprland_session()
    if session == nil then
        session = shell_value("printf '%s' \"$HYPRLAND_INSTANCE_SIGNATURE\"") or false
    end
    return session or nil
end

local function subscribe_events()
    local sig = hyprland_session()
    if not sig then return nil end
    local dirs = {}
    runtime_dir = runtime_dir or shell_value("printf '%s' \"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}\"")
    if runtime_dir then dirs[#dirs + 1] = runtime_dir .. "/hypr/" .. sig end
    dirs[#dirs + 1] = "/tmp/hypr/" .. sig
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
    if not hyprland_session() then return 0 end
    return event_stream and IDLE_POLL_MS or POLL_MS
end

-- The keyboard Hyprland calls main; other devices keep layouts of their own.
local main_keyboard = nil

function on_stream_batch(self, program, lines, id)
    if event_stream == nil or id ~= event_stream.id then return end
    for _, line in lines do
        -- A layout name may itself contain commas; a device name has none.
        local keyboard, layout = line:match("^activelayout>>([^,]*),(.*)$")
        if keyboard and keyboard == main_keyboard and layout ~= state.keyboard_layout then
            state = table.clone(state)
            state.keyboard_layout = layout
        end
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
    if event_stream ~= nil and id == event_stream.id then
        event_stream = nil
        dirty = false
        mesh.service.set_poll_interval(settled_poll_ms())
    end
end
local cursor_size = 24

local function log_warn(message)
    mesh.log.warn("[hyprland-input] " .. message)
end

local function option(name)
    local text
    local reply = request_socket and mesh.socket_request(request_socket, "j/getoption " .. name)
    if reply and reply.success then
        text = reply.response
    else
        local result = mesh.exec("hyprctl", { "getoption", name, "-j" })
        if not result.success then return nil end
        text = result.stdout
    end
    local ok, value = pcall(mesh.json.decode, text or "")
    if not ok or type(value) ~= "table" then return nil end
    if value.bool ~= nil then return value.bool end
    if value.float ~= nil then return tonumber(value.float) end
    if value.int ~= nil then return tonumber(value.int) end
    return nil
end

-- The main keyboard's layout and how many it cycles through. Only the request
-- socket is asked: without it there are no layout events either.
local function read_keyboard()
    if not request_socket then return "", 0 end
    local reply = mesh.socket_request(request_socket, "j/devices")
    if not reply.success then return "", 0 end
    local ok, devices = pcall(mesh.json.decode, reply.response or "")
    if not ok or type(devices) ~= "table" then return "", 0 end
    for _, keyboard in devices.keyboards or {} do
        if keyboard.main then
            main_keyboard = keyboard.name
            local _, commas = (keyboard.layout or ""):gsub(",", "")
            return keyboard.active_keymap or "", commas + 1
        end
    end
    return "", 0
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

local function refresh()
    local sensitivity = option("input:sensitivity")
    if sensitivity == nil then
        state = {
            available = false, pointer_speed = 0, natural_scroll = false, tap_to_click = true,
            disable_while_typing = true, left_handed = false, cursor_size = cursor_size,
            keyboard_layout = "", keyboard_layouts = 0,
        }
        return
    end
    local natural = option("input:natural_scroll")
    local touchpad_natural = option("input:touchpad:natural_scroll")
    local keyboard_layout, keyboard_layouts = read_keyboard()
    state = {
        available = true,
        pointer_speed = math.round(sensitivity * 10),
        natural_scroll = natural == true or touchpad_natural == true,
        tap_to_click = option("input:touchpad:tap-to-click") == true,
        disable_while_typing = option("input:touchpad:disable_while_typing") == true,
        left_handed = option("input:left_handed") == true,
        cursor_size = cursor_size,
        keyboard_layout = keyboard_layout,
        keyboard_layouts = keyboard_layouts,
    }
end

local function apply_speed(value)
    return eval_ok(string.format("hl.config({ input = { sensitivity = %.1f } })", value / 10))
end

local function apply_natural(enabled)
    local flag = enabled and "true" or "false"
    return eval_ok(string.format("hl.config({ input = { natural_scroll = %s, touchpad = { natural_scroll = %s } } })", flag, flag))
end

local function apply_tap(enabled)
    return eval_ok(string.format("hl.config({ input = { touchpad = { tap_to_click = %s } } })", enabled and "true" or "false"))
end

local function apply_dwt(enabled)
    return eval_ok(string.format("hl.config({ input = { touchpad = { disable_while_typing = %s } } })", enabled and "true" or "false"))
end

local function apply_left(enabled)
    return eval_ok(string.format("hl.config({ input = { left_handed = %s } })", enabled and "true" or "false"))
end

local function apply_cursor(size)
    local result = mesh.exec("sh", { "-c", 'hyprctl setcursor "${XCURSOR_THEME:-default}" "$1"', "sh", tostring(size) })
    if not result.success then
        log_warn("hyprctl setcursor failed: " .. (result.stderr or "unknown error"))
    end
    return result.success
end

local function clamp(value, lo, hi)
    return math.max(lo, math.min(hi, value))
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

local RESTORED = { "pointer_speed", "natural_scroll", "tap_to_click", "disable_while_typing", "left_handed", "cursor_size" }

function start(self)
    if mesh.service.has_consumers() then subscribe() end
    local saved = self.storage
    if saved.cursor_size ~= nil then cursor_size = clamp(math.floor(tonumber(saved.cursor_size) or 24), 16, 96) end
    local restore = false
    for _, key in RESTORED do
        restore = restore or saved[key] ~= nil
    end
    if not (restore or mesh.service.has_consumers()) or not hyprland_session() then return end
    if saved.pointer_speed ~= nil then apply_speed(clamp(math.floor(tonumber(saved.pointer_speed) or 0), -10, 10)) end
    if saved.natural_scroll ~= nil then apply_natural(saved.natural_scroll == true) end
    if saved.tap_to_click ~= nil then apply_tap(saved.tap_to_click == true) end
    if saved.disable_while_typing ~= nil then apply_dwt(saved.disable_while_typing == true) end
    if saved.left_handed ~= nil then apply_left(saved.left_handed == true) end
    if saved.cursor_size ~= nil then apply_cursor(cursor_size) end
    if mesh.service.has_consumers() then refresh() end
end

function on_poll(self)
    if not hyprland_session() then
        mesh.service.set_poll_interval(0)
        return
    end
    -- Hyprland drops a subscriber that falls behind while it keeps running.
    if reopen or not event_stream then
        reopen = false
        subscribe()
    end
    if not mesh.service.has_consumers() then return end
    refresh()
    if dirty then
        dirty = false
        mesh.service.set_poll_interval(settled_poll_ms())
    end
end

local function finish(self, ok, key, value)
    if ok then self.storage[key] = value end
    refresh()
    return { ok = ok }
end

function on_command_set_pointer_speed(self)
    local value = clamp(math.floor(tonumber(mesh.service.payload().value) or 0), -10, 10)
    return finish(self, apply_speed(value), "pointer_speed", value)
end

function on_command_set_natural_scroll(self)
    local enabled = mesh.service.payload().enabled == true
    return finish(self, apply_natural(enabled), "natural_scroll", enabled)
end

function on_command_set_tap_to_click(self)
    local enabled = mesh.service.payload().enabled == true
    return finish(self, apply_tap(enabled), "tap_to_click", enabled)
end

function on_command_set_disable_while_typing(self)
    local enabled = mesh.service.payload().enabled == true
    return finish(self, apply_dwt(enabled), "disable_while_typing", enabled)
end

function on_command_set_left_handed(self)
    local enabled = mesh.service.payload().enabled == true
    return finish(self, apply_left(enabled), "left_handed", enabled)
end

function on_command_set_cursor_size(self)
    local size = clamp(math.floor(tonumber(mesh.service.payload().size) or 24), 16, 96)
    local ok = apply_cursor(size)
    if ok then cursor_size = size end
    return finish(self, ok, "cursor_size", size)
end

function on_command_next_keyboard_layout(self)
    if not request_socket then return { ok = false } end
    local reply = mesh.socket_request(request_socket, "switchxkblayout all next")
    local ok = reply.success and (reply.response or ""):find("ok", 1, true) ~= nil
    if not ok then log_warn("switchxkblayout failed") end
    return { ok = ok }
end
