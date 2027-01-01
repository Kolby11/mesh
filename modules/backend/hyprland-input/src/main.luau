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
    keyboard_sources = {},
    keyboard_index = -1,
    keyboard_toggle = "",
    keyboard_managed = false,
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
local keyboard_managed = false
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
        if type(mesh.env) == "function" and mesh.service.has_capability("env.read:HYPRLAND_INSTANCE_SIGNATURE") then
            local sig = mesh.env("HYPRLAND_INSTANCE_SIGNATURE")
            session = (sig and sig ~= "") and sig or false
        else
            session = shell_value("printf '%s' \"$HYPRLAND_INSTANCE_SIGNATURE\"") or false
        end
    end
    return session or nil
end

local function socket_directories()
    local sig = hyprland_session()
    if not sig then return {} end
    local dirs = {}
    runtime_dir = runtime_dir or (mesh.paths and mesh.paths.runtime) or shell_value("printf '%s' \"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}\"")
    if runtime_dir then dirs[#dirs + 1] = runtime_dir .. "/hypr/" .. sig end
    dirs[#dirs + 1] = "/tmp/hypr/" .. sig
    return dirs
end

local function subscribe_events()
    for _, dir in socket_directories() do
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
local publish_keyboard

function on_stream_batch(self, program, lines, id)
    if event_stream == nil or id ~= event_stream.id then return end
    local active
    for _, line in lines do
        -- A layout name may itself contain commas; a device name has none.
        local keyboard, layout = line:match("^activelayout>>([^,]*),(.*)$")
        if keyboard and keyboard == main_keyboard then active = layout end
    end
    if active and active ~= state.keyboard_layout then publish_keyboard(active) end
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
    if type(value.str) == "string" then return value.str == "[[EMPTY]]" and "" or value.str end
    return nil
end

local function read_keyboard()
    if not request_socket then return nil end
    local reply = mesh.socket_request(request_socket, "j/devices")
    if not reply.success then return nil end
    local ok, devices = pcall(mesh.json.decode, reply.response or "")
    if not ok or type(devices) ~= "table" then return nil end
    for _, keyboard in devices.keyboards or {} do
        if keyboard.main then
            main_keyboard = keyboard.name
            return keyboard
        end
    end
    main_keyboard = nil
    return nil
end

local function sources(layout, variant)
    local list = mesh.json.decode("[]")
    if not layout or layout == "" then return list end
    -- Empty slots matter. The second layout in "us,sk" takes the variant in
    -- ",qwerty", including when other layouts have no explicit variant.
    local variants = string.split(variant or "", ",")
    for index, code in ipairs(string.split(layout, ",")) do
        list[index] = { layout = code, variant = variants[index] or "" }
    end
    return list
end

local function option_groups(options, groups)
    local result = {}
    for token in string.gmatch(options or "", "[^,%s]+") do
        if (token:sub(1, 4) == "grp:") == groups then result[#result + 1] = token end
    end
    return table.concat(result, ",")
end

local function keyboard_fields(snapshot, keyboard)
    local device = keyboard or {}
    snapshot.keyboard_sources = sources(device.layout, device.variant)
    snapshot.keyboard_layouts = #snapshot.keyboard_sources
    snapshot.keyboard_layout = device.active_keymap or ""
    snapshot.keyboard_index = tonumber(device.active_layout_index) or -1
    snapshot.keyboard_toggle = option_groups(device.options, true)
    snapshot.keyboard_managed = keyboard_managed
    return snapshot
end

publish_keyboard = function(active)
    local device = read_keyboard()
    if not device and active then
        state = table.clone(state)
        state.keyboard_layout, state.keyboard_index = active, -1
        return
    end
    state = keyboard_fields(table.clone(state), device)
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
        state = keyboard_fields({
            available = false, pointer_speed = 0, natural_scroll = false, tap_to_click = true,
            disable_while_typing = true, left_handed = false, cursor_size = cursor_size,
        }, nil)
        return
    end
    local natural = option("input:natural_scroll")
    local touchpad_natural = option("input:touchpad:natural_scroll")
    local keyboard = read_keyboard()
    state = keyboard_fields({
        available = true,
        pointer_speed = math.round(sensitivity * 10),
        natural_scroll = natural == true or touchpad_natural == true,
        tap_to_click = option("input:touchpad:tap-to-click") == true,
        disable_while_typing = option("input:touchpad:disable_while_typing") == true,
        left_handed = option("input:left_handed") == true,
        cursor_size = cursor_size,
    }, keyboard)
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

local XKB_RULES = {
    "/usr/share/X11/xkb/rules/evdev.lst",
    "/run/current-system/sw/share/X11/xkb/rules/evdev.lst",
}

-- Only Settings needs the catalog. Keep hundreds of XKB display names out
-- of the snapshots sent to bars and out of the idle provider.
local function layout_catalog()
    local choices, known = mesh.json.decode("[]"), {}
    local function add(layout, variant, name)
        local id = layout .. ":" .. variant
        if known[id] then return end
        known[id] = true
        choices[#choices + 1] = { layout = layout, variant = variant, name = name }
    end
    for _, path in ipairs(XKB_RULES) do
        local reply = mesh.read_file(path)
        if not reply.success then continue end
        local section
        for line in string.gmatch(reply.contents or "", "[^\r\n]+") do
            if line:sub(1, 1) == "!" then
                section = line:match("^!%s*(%w+)")
            elseif section == "layout" then
                local code, name = line:match("^%s*([%w_%-]+)%s+(.+)$")
                if code then add(code, "", name) end
            elseif section == "variant" then
                local variant, code, name = line:match("^%s*([%w_%-]+)%s+([%w_%-]+):%s*(.+)$")
                if code and known[code .. ":"] then add(code, variant, name) end
            end
        end
        if #choices > 0 then break end
    end
    return choices, known
end

local function valid_layouts(list, known)
    if type(list) ~= "table" or #list < 1 or #list > 4 then return false end
    local seen = {}
    for index = 1, #list do
        local pair = list[index]
        if type(pair) ~= "table" or type(pair.layout) ~= "string" or type(pair.variant) ~= "string" then return false end
        local id = pair.layout .. ":" .. pair.variant
        if seen[id] or not known[id] then return false end
        seen[id] = true
    end
    return true
end

local function same_layouts(a, b)
    if #a ~= #b then return false end
    for i, pair in ipairs(a) do
        if pair.layout ~= b[i].layout or pair.variant ~= b[i].variant then return false end
    end
    return true
end

local function checked_keyboard(known)
    local device = read_keyboard()
    if not device then return nil, "keyboard_unavailable" end
    local file = option("input:kb_file")
    if file == nil then return nil, "keyboard_unavailable" end
    if file ~= "" then return nil, "custom_keymap" end
    local layout = option("input:kb_layout")
    local variant = option("input:kb_variant")
    local options = option("input:kb_options")
    if type(layout) ~= "string" or type(variant) ~= "string" or type(options) ~= "string" then
        return nil, "keyboard_unavailable"
    end
    local list = sources(layout, variant)
    -- Editing global input options must not overwrite a per-device keymap.
    if not same_layouts(list, sources(device.layout, device.variant)) or options ~= (device.options or "") then
        return nil, "device_override"
    end
    if not valid_layouts(list, known) or options:find("[^%w_,:+%.%-]") then return nil, "custom_keymap" end
    return {
        layouts = list, options = options, toggle = option_groups(options, true),
        index = tonumber(device.active_layout_index) or -1,
    }
end

function on_command_keyboard_layout_catalog(self)
    local layouts, known = layout_catalog()
    if #layouts == 0 then return { layouts = layouts, issue = "catalog_unavailable" } end
    local _, issue = checked_keyboard(known)
    return { layouts = layouts, issue = issue or "" }
end

local function switch_index(index)
    local reply = mesh.socket_request(request_socket, "switchxkblayout all " .. tostring(index))
    if not reply.success or not (reply.response or ""):match("^ok%s*$") then return false end
    local current = read_keyboard()
    return current and current.active_layout_index == index
end

function on_command_select_keyboard_layout(self)
    local index = mesh.service.payload().index
    local device = read_keyboard()
    if not device then return { ok = false, error = "keyboard_unavailable" } end
    if type(index) ~= "number" or index ~= math.floor(index) or index < 0
        or index >= #sources(device.layout, device.variant) then
        return { ok = false, error = "invalid_layout" }
    end
    local ok = device.active_layout_index == index or switch_index(index)
    publish_keyboard()
    if ok then return { ok = true } end
    return { ok = false, error = "switch_failed" }
end

local function write_keyboard(layouts, options)
    local fields = {}
    if layouts then
        local codes, variants = {}, {}
        for i, pair in ipairs(layouts) do codes[i], variants[i] = pair.layout, pair.variant end
        fields[#fields + 1] = string.format("kb_layout = %q", table.concat(codes, ","))
        fields[#fields + 1] = string.format("kb_variant = %q", (table.concat(variants, ","):gsub(",+$", "")))
    end
    if options then fields[#fields + 1] = string.format("kb_options = %q", options) end
    return eval_ok("hl.config({ input = { " .. table.concat(fields, ", ") .. " } })")
end

local function choose_active(before, after)
    local active = before.layouts[before.index + 1]
    if not active then return true end
    local target = 0
    for i, pair in ipairs(after.layouts) do
        if pair.layout == active.layout and pair.variant == active.variant then target = i - 1 end
    end
    return after.index == target or switch_index(target)
end

local function apply_keyboard(before, layouts, toggle, known)
    if layouts and not valid_layouts(layouts, known) then return "invalid_layout" end
    local options
    if toggle ~= nil and toggle ~= before.toggle then
        if type(toggle) ~= "string" or #toggle > 512 or option_groups(toggle, true) ~= toggle
            or toggle:find("[^%w_,:%-]") then return "invalid_shortcut" end
        options = option_groups(before.options, false)
        if toggle ~= "" then options ..= (options == "" and "" or ",") .. toggle end
    end
    if layouts and same_layouts(before.layouts, layouts) then layouts = nil end
    if not layouts and not options then return nil end
    local ok = write_keyboard(layouts, options)
    local after = checked_keyboard(known)
    if ok and after and same_layouts(after.layouts, layouts or before.layouts)
        and after.options == (options or before.options) and choose_active(before, after) then
        return nil
    end
    -- An eval can succeed while XKB falls back to another layout. Persist
    -- nothing until the compositor and the actual keyboard both agree.
    if not write_keyboard(layouts and before.layouts, options and before.options) then return "rollback_failed" end
    local restored = checked_keyboard(known)
    if not restored or not same_layouts(restored.layouts, before.layouts)
        or restored.options ~= before.options or not choose_active(before, restored) then return "rollback_failed" end
    return "apply_failed"
end

local TOGGLES = {
    [""] = true, ["grp:alt_shift_toggle"] = true, ["grp:ctrl_shift_toggle"] = true,
    ["grp:win_space_toggle"] = true, ["grp:ctrl_space_toggle"] = true,
}

local function edit_keyboard(self, kind, value)
    local saved = self.storage.keyboard
    local next_config = type(saved) == "table" and table.clone(saved) or {}
    local choices, known = layout_catalog()
    if #choices == 0 then return "catalog_unavailable" end
    local current, issue = checked_keyboard(known)
    if not current then return issue end
    local layouts, toggle
    if kind == "reset" then
        layouts, toggle = next_config.original_layouts, next_config.original_toggle
        next_config = nil
    elseif kind == "restore" then
        layouts, toggle = next_config.layouts, next_config.toggle
        if toggle ~= nil and not TOGGLES[toggle] then return "invalid_shortcut" end
    elseif kind == "layouts" then
        if not valid_layouts(value, known) then return "invalid_layout" end
        layouts = value
        next_config.layouts = layouts
    elseif kind == "toggle" then
        if not TOGGLES[value] then return "invalid_shortcut" end
        toggle = value
        next_config.toggle = toggle
    end
    if next_config then
        -- Keep a reset point for each independently managed field. A new
        -- compositor configuration replaces the previous reset point.
        if layouts and (not next_config.original_layouts
            or (kind == "restore" and valid_layouts(layouts, known) and not same_layouts(current.layouts, layouts))) then
            next_config.original_layouts = current.layouts
        end
        if toggle and (not next_config.original_toggle or (kind == "restore" and current.toggle ~= toggle)) then
            next_config.original_toggle = current.toggle
        end
    end
    local error = apply_keyboard(current, layouts, toggle, known)
    if error then return error end
    self.storage.keyboard = next_config
    keyboard_managed = next_config ~= nil
    return nil
end

local editing_keyboard = false
local function update_keyboard(self, kind, value)
    if editing_keyboard then return { ok = false, error = "busy" } end
    editing_keyboard = true
    local ok, issue = pcall(edit_keyboard, self, kind, value)
    editing_keyboard = false
    if not ok then
        log_warn("keyboard configuration failed: " .. tostring(issue))
        issue = "apply_failed"
    end
    if kind ~= "restore" then publish_keyboard() end
    return { ok = issue == nil, error = issue }
end

function on_command_set_keyboard_layouts(self)
    return update_keyboard(self, "layouts", mesh.service.payload().layouts)
end

function on_command_set_keyboard_toggle(self)
    return update_keyboard(self, "toggle", mesh.service.payload().toggle)
end

function on_command_reset_keyboard_layouts(self)
    return update_keyboard(self, "reset")
end

local function restore_keyboard(self)
    if not keyboard_managed then return end
    if not request_socket then
        for _, dir in ipairs(socket_directories()) do
            request_socket = dir .. "/.socket.sock"
            if read_keyboard() then break end
            request_socket = nil
        end
    end
    local result = update_keyboard(self, "restore")
    if not result.ok then log_warn("could not restore keyboard settings: " .. result.error) end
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
    skip_first_poll = false
end

local skip_first_poll = false
local RESTORED = { "pointer_speed", "natural_scroll", "tap_to_click", "disable_while_typing", "left_handed", "cursor_size" }

function start(self)
    if mesh.service.has_consumers() then subscribe() end
    local saved = self.storage
    keyboard_managed = type(saved.keyboard) == "table"
    if saved.cursor_size ~= nil then cursor_size = clamp(math.floor(tonumber(saved.cursor_size) or 24), 16, 96) end
    local restore = keyboard_managed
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
    restore_keyboard(self)
    if mesh.service.has_consumers() then
        refresh()
        skip_first_poll = event_stream ~= nil
    end
end

function on_poll(self)
    if not hyprland_session() then
        mesh.service.set_poll_interval(0)
        return
    end
    if skip_first_poll then
        skip_first_poll = false
        if event_stream ~= nil and not dirty and not reopen then return end
    end
    -- Hyprland drops a subscriber that falls behind while it keeps running.
    if reopen or not event_stream then
        reopen = false
        subscribe()
    end
    if not mesh.service.has_consumers() then return end
    if dirty then restore_keyboard(self) end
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
