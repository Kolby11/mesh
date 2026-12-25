-- Hyprland compositor backend.
--
-- Workspace records come from the compositor's ext-workspace protocol.
-- Hyprland's request socket (.socket.sock) adds window counts and monitor
-- names and the window list with each window's rectangle, and its event
-- socket (.socket2.sock) reports focus and window changes, so the idle path
-- spawns no processes. Without
-- `net.socket` the active window falls back to hyprctl and the event stream
-- to socat/nc; window counts and the window list are then unavailable. A
-- safety-net poll covers events the streams miss.

state = {
    available = false,
    active_workspace = 1,
    active_window = nil,
    workspaces = {},
    windows = nil,
}

local stream_active = false
-- Program label of the active event stream (native socket, socat, or nc).
local stream_program = nil
-- Directory holding Hyprland's sockets once located.
local socket_dir = nil
-- That directory, kept while a natively opened event stream is closed.
local closed_dir = nil
-- The Hyprland instance signature. hyprctl needs one to reach a compositor,
-- so without it the provider spawns no helpers and polls nothing.
local instance = nil
-- Program label of the ext-workspace stream, and whether its first batch
-- has arrived.
local ext_program = nil
local ext_ready = false
-- ext-workspace handles by connection-local id: name, coordinates, state.
local ext_handles = {}
-- Per Hyprland workspace id: window count and monitor from the request socket.
local details = {}

-- Hyprland has no minimized state: a minimized window waits on this special
-- workspace, where the mesh-titlebars plugin's button puts it too.
local MINIMIZED = "special:minimized"

local EXT_ACTIVE = 1
local EXT_URGENT = 2
local EXT_HIDDEN = 4

-- Poll intervals: a fast fallback when no event stream is attached, and a
-- slow safety net once events arrive on their own.
local FALLBACK_POLL_MS = 500
local SAFETY_POLL_MS = 30000
-- One window query answers every open, close, move and focus event of a burst.
local WINDOW_BURST_MS = 50
-- Terminals and browsers can retitle many times a second; a change of titles
-- alone publishes at most this often.
local TITLE_INTERVAL_MS = 500

-- Open windows, most recently focused first; nil while they cannot be read.
-- Kept outside `state` because stream callbacks replace that table after
-- suspending on a query.
local window_list = nil
local focused_window = nil
-- Titles from windowtitlev2 events, by window ID, that no publication has
-- applied yet.
local pending_titles = {}
local window_refresh_pending = false
local title_flush_pending = false
local window_reads = 0
local applied_window_read = 0

local function log_info(msg)
    mesh.log.info("[hyprland-wm] " .. msg)
end

local function log_debug(msg)
    mesh.log.debug("[hyprland-wm] " .. msg)
end

local function log_warn(msg)
    mesh.log.warn("[hyprland-wm] " .. msg)
end

local function trim(s)
    return (s or ""):match("^%s*(.-)%s*$")
end

local function decode_record(source)
    local ok, value = pcall(mesh.json.decode, source)
    if ok and type(value) == "table" then
        return value
    end
    return nil
end

local function parse_active_workspace(stdout)
    local workspace = decode_record(stdout)
    local id = workspace and workspace.id
    if type(id) == "number" and id ~= 0 and id % 1 == 0 then
        return id
    end
    return nil
end

local function clean_title(title)
    return type(title) == "string" and (title:gsub("[\r\n]", " ")) or ""
end

-- Event payloads carry addresses without the 0x prefix that queries use.
local function window_id(address)
    local digits = type(address) == "string" and address:gsub("^0x", ""):match("^%x+$")
    if digits and digits:find("[^0]") then
        return "0x" .. digits:lower()
    end
    return nil
end

local function parse_active_window(stdout)
    local window = decode_record(stdout)
    if window == nil then
        return nil
    end
    local class = type(window.class) == "string" and window.class or ""
    local title = clean_title(window.title)
    if class == "" and title == "" then
        return nil
    end
    return { title = title, class = class }
end

local function is_special(name)
    return name == "special" or name:match("^special:") ~= nil
end

local function parse_workspaces(stdout)
    local records = decode_record(stdout)
    local list = {}
    for _, entry in records or {} do
        if type(entry) ~= "table" then
            continue
        end
        local id = entry.id
        local name = type(entry.name) == "string" and entry.name or tostring(id)
        local windows = type(entry.windows) == "number" and entry.windows or 0
        if type(id) == "number" and id ~= 0 and id % 1 == 0 and not is_special(name) then
            list[#list + 1] = {
                id = id, name = name, windows = math.max(0, math.floor(windows)),
                index = id > 0 and id or nil,
                output = type(entry.monitor) == "string" and entry.monitor or nil,
            }
        end
    end
    table.sort(list, function(a, b) return a.id < b.id end)
    return list
end

-- Run one JSON query on the request socket, without a process spawn.
-- Returns the reply text, or nil without `net.socket` or a located socket.
local function socket_query(name)
    if not socket_dir then
        return nil
    end
    local reply = mesh.socket_request(socket_dir .. "/.socket.sock", "j/" .. name)
    if reply.success then
        return reply.response
    end
    return nil
end

local function query_active_window()
    local reply = socket_query("activewindow")
    if reply then
        return { success = true, stdout = reply }
    end
    if not instance then
        return { success = false }
    end
    return mesh.exec("hyprctl", { "activewindow", "-j" })
end

local function query_active_workspace()
    local reply = socket_query("activeworkspace")
    return reply and parse_active_workspace(reply)
end

-- Reads Hyprland's workspace list and refreshes the per-workspace details.
-- Returns the list, or nil when the request socket is unavailable.
local function query_workspaces()
    local reply = socket_query("workspaces")
    if not reply then
        return nil
    end
    local list = parse_workspaces(reply)
    details = {}
    for _, workspace in list do
        details[workspace.id] = { windows = workspace.windows, output = workspace.output }
    end
    return list
end

local function whole(value)
    if type(value) == "number" and value == value and math.abs(value) ~= math.huge then
        return math.floor(value + 0.5)
    end
    return nil
end

-- A client's `at` and `size`, in the layout coordinates monitors are placed
-- in; nothing for a client that reports no area.
local function window_rect(client)
    local at = type(client.at) == "table" and client.at or {}
    local size = type(client.size) == "table" and client.size or {}
    local x, y, width, height = whole(at[1]), whole(at[2]), whole(size[1]), whole(size[2])
    if x and y and width and height and width > 0 and height > 0 then
        return x, y, width, height
    end
    return nil
end

local function parse_windows(stdout)
    local records = decode_record(stdout)
    if records == nil then
        return nil
    end
    local list = {}
    for _, client in records do
        local id = type(client) == "table" and window_id(client.address)
        if id and client.mapped ~= false then
            local app = type(client.class) == "string" and client.class or ""
            local title = clean_title(client.title)
            local workspace = type(client.workspace) == "table" and client.workspace.id
            local history = client.focusHistoryID
            if app ~= "" or title ~= "" then
                local x, y, width, height = window_rect(client)
                list[#list + 1] = {
                    id = id, title = title, app = app,
                    workspace = type(workspace) == "number" and workspace % 1 == 0 and workspace or nil,
                    -- A window that never had focus reports a negative position.
                    focus_order = type(history) == "number" and history >= 0 and history or math.huge,
                    focused = id == focused_window,
                    x = x, y = y, width = width, height = height,
                    floating = if type(client.floating) == "boolean" then client.floating else nil,
                    minimized = type(client.workspace) == "table" and client.workspace.name == MINIMIZED,
                }
            end
        end
    end
    table.sort(list, function(a, b)
        if a.focus_order ~= b.focus_order then
            return a.focus_order < b.focus_order
        end
        return a.id < b.id
    end)
    for index, window in list do
        window.focus_order = index - 1
    end
    return list
end

local function window_lists_equal(a, b)
    if a == nil or b == nil or #a ~= #b then
        return a == b
    end
    for index, left in a do
        local right = b[index]
        if left.id ~= right.id or left.title ~= right.title or left.app ~= right.app
            or left.workspace ~= right.workspace or left.focused ~= right.focused
            or left.x ~= right.x or left.y ~= right.y or left.width ~= right.width
            or left.height ~= right.height or left.floating ~= right.floating
            or left.minimized ~= right.minimized then
            return false
        end
    end
    return true
end

local function publish_windows(list)
    if window_lists_equal(window_list, list) then
        return
    end
    window_list = list
    state.windows = state.available and list or nil
end

-- A failed query keeps the last list. Refreshes can overlap while Hyprland is
-- slow, so an older reply never replaces a newer one.
local function refresh_windows()
    window_reads += 1
    local read = window_reads
    -- The reply includes these titles; ones that arrive during the query may
    -- be newer than it.
    pending_titles = {}
    local reply = socket_query("clients")
    local list = reply and parse_windows(reply)
    if list and socket_dir and read > applied_window_read then
        applied_window_read = read
        publish_windows(list)
    end
end

local function schedule_window_refresh()
    if window_refresh_pending or not socket_dir then
        return
    end
    window_refresh_pending = true
    task.delay(WINDOW_BURST_MS, function()
        window_refresh_pending = false
        refresh_windows()
    end)
end

local function apply_pending_titles()
    local titles = pending_titles
    pending_titles = {}
    if window_list == nil or next(titles) == nil then
        return
    end
    local list = {}
    for index, window in window_list do
        local copy = table.clone(window)
        copy.title = titles[window.id] or window.title
        list[index] = copy
    end
    publish_windows(list)
end

-- The focused window under its newest title, waiting for the title timer, and
-- the `self` that publishes it.
local retitled_window = nil
local retitled_self = nil
local publish_retitled_window

local function note_title(id, title)
    if not socket_dir then
        return
    end
    pending_titles[id] = clean_title(title)
    if title_flush_pending then
        return
    end
    title_flush_pending = true
    task.delay(TITLE_INTERVAL_MS, function()
        title_flush_pending = false
        apply_pending_titles()
        publish_retitled_window()
    end)
end

-- Hyprland reports each workspace's ID as its only ext-workspace coordinate,
-- as an unsigned value; named workspaces have negative IDs.
local function hyprland_id(handle)
    local coordinate = handle.coordinates and handle.coordinates[1]
    if type(coordinate) == "number" then
        return coordinate >= 2 ^ 31 and coordinate - 2 ^ 32 or coordinate
    end
    return tonumber(handle.name)
end

-- Builds the workspace list from ext-workspace records. Each output has its
-- own active workspace, so the focused one is the only workspace activated in
-- the latest batch, else the current one if it is still active, else the
-- lowest active ID.
local function ext_snapshot()
    local list = {}
    local activated = nil
    local activated_count = 0
    local current_active = false
    local lowest_active = nil
    for _, handle in ext_handles do
        local id = hyprland_id(handle)
        local name = handle.name
        local flags = handle.state or 0
        if id and id ~= 0 and id % 1 == 0 and name and not is_special(name)
            and bit32.band(flags, EXT_HIDDEN) == 0 then
            local active = bit32.band(flags, EXT_ACTIVE) ~= 0
            local detail = details[id] or {}
            list[#list + 1] = {
                id = id, name = name, windows = detail.windows or 0,
                index = id > 0 and id or nil, output = detail.output,
                visible = active, urgent = bit32.band(flags, EXT_URGENT) ~= 0,
            }
            if active then
                if handle.activated then
                    activated = id
                    activated_count += 1
                end
                current_active = current_active or id == state.active_workspace
                if lowest_active == nil or id < lowest_active then
                    lowest_active = id
                end
            end
        end
        handle.activated = nil
    end
    table.sort(list, function(a, b) return a.id < b.id end)
    if activated_count ~= 1 then
        activated = nil
    end
    local active = activated or (current_active and state.active_workspace) or lowest_active
    return list, active
end

local function read_state()
    local hyprland_list = query_workspaces()
    local active_workspace = query_active_workspace()

    local workspaces = hyprland_list
    if ext_ready then
        local ext_active
        workspaces, ext_active = ext_snapshot()
        active_workspace = active_workspace or ext_active
    end
    if not workspaces or not active_workspace then
        return nil
    end

    local active_window = nil
    local win_result = query_active_window()
    if win_result.success then
        active_window = parse_active_window(win_result.stdout or "")
        local record = decode_record(win_result.stdout or "")
        focused_window = record and window_id(record.address)
    end

    return {
        available = true,
        active_workspace = active_workspace,
        active_window = active_window,
        workspaces = workspaces,
    }
end

local function windows_equal(a, b)
    if a == nil or b == nil then
        return a == b
    end
    return a.title == b.title and a.class == b.class
end

local function workspaces_equal(a, b)
    if #a ~= #b then
        return false
    end
    for index = 1, #a do
        local left = a[index]
        local right = b[index]
        if left.id ~= right.id or left.name ~= right.name or left.windows ~= right.windows
            or left.index ~= right.index or left.output ~= right.output or left.focused ~= right.focused
            or left.visible ~= right.visible or left.urgent ~= right.urgent then
            return false
        end
    end
    return true
end

local function commit_state(self, next_state)
    local workspaces = {}
    for _, workspace in next_state.workspaces do
        workspaces[#workspaces + 1] = {
            id = workspace.id, name = workspace.name, windows = workspace.windows,
            index = workspace.index, output = workspace.output,
            visible = workspace.visible, urgent = workspace.urgent,
            focused = workspace.id == next_state.active_workspace,
        }
    end
    next_state.workspaces = workspaces
    next_state.windows = next_state.available and window_list or nil
    local previous = state
    local availability_changed = previous.available ~= next_state.available
    local workspace_changed = previous.active_workspace ~= next_state.active_workspace
    local window_changed = not windows_equal(previous.active_window, next_state.active_window)
    local workspace_list_changed = not workspaces_equal(previous.workspaces, next_state.workspaces)

    state = next_state
    if not (availability_changed or workspace_changed or window_changed or workspace_list_changed) then
        return
    end

    local win_title = state.active_window and state.active_window.title or "(desktop)"
    local message = string.format(
        "state available=%s ws=%d window=%s",
        tostring(state.available),
        state.active_workspace,
        win_title
    )
    if window_changed and not (availability_changed or workspace_changed or workspace_list_changed) then
        -- Some applications animate their title at 10 Hz or faster. Keep the
        -- state reactive without turning cosmetic churn into an info-log storm.
        log_debug(message)
    else
        log_info(message)
    end

    if self and state.available then
        if availability_changed or workspace_changed then
            self.WorkspaceChanged:fire({
                id = state.active_workspace,
                name = tostring(state.active_workspace),
            })
        end
        if (availability_changed or window_changed) and state.active_window then
            self.WindowChanged:fire({
                title = state.active_window.title,
                class = state.active_window.class,
            })
        end
    end
end

function publish_retitled_window()
    local window, self = retitled_window, retitled_self
    retitled_window, retitled_self = nil, nil
    if window == nil then
        return
    end
    commit_state(self, {
        available = state.available,
        active_workspace = state.active_workspace,
        active_window = window,
        workspaces = state.workspaces,
    })
end

-- Whether an `activewindow` line only repeats the focused window under the
-- title its `windowtitlev2` line just announced.
local function is_retitle(window)
    local current = state.active_window
    return window ~= nil and current ~= nil and focused_window ~= nil
        and window.class == current.class
        and pending_titles[focused_window] == clean_title(window.title)
end

local function refresh_state(self)
    commit_state(self, read_state() or {
        available = false,
        active_workspace = 1,
        active_window = nil,
        workspaces = {},
    })
end

local function shell_value(script)
    local result = mesh.exec("sh", { "-c", script })
    if result.success then
        local value = trim(result.stdout or "")
        if value ~= "" then
            return value
        end
    end
    return nil
end

-- Candidate socket directories for the running instance. Hyprland >=0.40
-- uses $XDG_RUNTIME_DIR/hypr/<sig>; older versions use /tmp/hypr/<sig>.
local function socket_dir_candidates()
    local candidates = {}
    local sig = shell_value("printf '%s' \"$HYPRLAND_INSTANCE_SIGNATURE\"")
    if not sig then
        local result = mesh.exec("hyprctl", { "instances", "-j" })
        if result.success then
            sig = (result.stdout or ""):match('"instance"%s*:%s*"([^"]+)"')
        end
    end
    if not sig or sig == "" then
        return candidates
    end
    instance = sig
    local xdg = shell_value("printf '%s' \"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}\"")
    if xdg then
        candidates[#candidates + 1] = xdg .. "/hypr/" .. sig
    end
    candidates[#candidates + 1] = "/tmp/hypr/" .. sig
    return candidates
end

local function socket_exists(path)
    local test = mesh.exec("sh", { "-c", 'test -S "$1" && echo ok', "sh", path })
    return test.success and trim(test.stdout or "") == "ok"
end

local function stream_label(started, fallback)
    return type(started) == "table" and started.program or fallback
end

-- Attach the event stream: the native socket first, then socat, then nc.
-- Returns the stream's program label, or nil.
local function try_start_stream(dir)
    local socket = dir .. "/.socket2.sock"
    local started = mesh.socket_stream(socket)
    if started then
        socket_dir = dir
        log_info("subscribed natively: " .. socket)
        return stream_label(started, "socket:" .. socket)
    end

    if not socket_exists(socket) then
        return nil
    end

    if mesh.service.can_exec("socat", { "-", "UNIX-CONNECT:" .. socket }) then
        started = mesh.exec_stream("socat", { "-", "UNIX-CONNECT:" .. socket })
        if started then
            log_info("subscribed via socat: " .. socket)
            return stream_label(started, "socat")
        end
        log_warn("socat spawn failed for: " .. socket)
    end

    if mesh.service.can_exec("nc", { "-U", socket }) then
        started = mesh.exec_stream("nc", { "-U", socket })
        if started then
            log_info("subscribed via nc: " .. socket)
            return stream_label(started, "nc")
        end
        log_warn("nc spawn failed for: " .. socket)
    end

    return nil
end

function start(self)
    mesh.service.set_poll_interval(FALLBACK_POLL_MS)

    local workspace_stream = mesh.wayland_subscribe("workspace")
    if workspace_stream then
        ext_program = stream_label(workspace_stream, "wayland:workspace")
    else
        log_debug("ext-workspace unavailable; reading workspaces from the request socket")
    end

    for _, dir in ipairs(socket_dir_candidates()) do
        stream_program = try_start_stream(dir)
        if stream_program then
            break
        end
    end

    if stream_program then
        stream_active = true
        mesh.service.set_poll_interval(SAFETY_POLL_MS)
    elseif not instance then
        -- Only ext-workspace records, if any, can change the state.
        mesh.service.set_poll_interval(0)
    else
        log_debug("no Hyprland event stream available; using 500 ms poll")
    end

    refresh_state(self)
    refresh_windows()
end

-- The event stream ended (compositor restart or socket error). Return to the
-- fast poll so state keeps flowing; the supervisor restarts the provider when
-- it fails outright. A closed ext-workspace stream, including a compositor
-- that does not advertise the protocol, leaves the request socket as the
-- workspace source.
function on_stream_closed(self, program, _success)
    if program == ext_program then
        log_warn("ext-workspace stream closed; reading workspaces from the request socket")
        ext_program = nil
        ext_ready = false
        ext_handles = {}
        refresh_state(self)
        schedule_window_refresh()
        return
    end
    if program ~= stream_program then
        return
    end
    log_warn("event stream closed; falling back to 500 ms poll")
    stream_active = false
    stream_program = nil
    closed_dir = socket_dir
    socket_dir = nil
    pending_titles = {}
    publish_windows(nil)
    mesh.service.set_poll_interval(FALLBACK_POLL_MS)
end

local unavailable_polls = 0

-- Hyprland drops a subscriber that falls behind while it keeps running.
local function reconnect()
    if stream_active or not closed_dir then return end
    local socket = closed_dir .. "/.socket2.sock"
    local started = mesh.socket_stream(socket)
    if not started then return end
    socket_dir, closed_dir = closed_dir, nil
    stream_program = stream_label(started, "socket:" .. socket)
    stream_active = true
    unavailable_polls = 0
    mesh.service.set_poll_interval(SAFETY_POLL_MS)
end

function on_poll(self)
    reconnect()
    refresh_state(self)
    refresh_windows()
    if stream_active or not instance then return end
    -- Without a compositor to answer, each poll only spawns failing helpers.
    unavailable_polls = state.available and 0 or unavailable_polls + 1
    mesh.service.set_poll_interval(
        math.min(FALLBACK_POLL_MS * (1 + unavailable_polls), SAFETY_POLL_MS)
    )
end

-- The last glass requests, reapplied after a compositor config reload: a reload
-- drops the values set through `hyprctl eval`.
local glass_strength = nil
local glass_enabled = nil

-- hyprglass is owned by `@mesh/hyprland-config` (its `glass` part), which
-- defines `MESH_GLASS_APPLY()` in Hyprland's Lua state. Strength and layer
-- glass are inputs to that definition, so these requests do nothing while
-- the part is off.
local function apply_glass(code)
    local result = mesh.exec("hyprctl", { "eval", code .. "\nif MESH_GLASS_APPLY then MESH_GLASS_APPLY() end" })
    if not result.success then
        log_warn("glass update failed: " .. trim(result.stderr))
    end
    return { ok = result.success, error = result.stderr }
end

-- `strength` holds blur and liquid, both 0-100; nil restores the base presets.
local function apply_glass_strength(strength)
    if not strength then
        return apply_glass("MESH_GLASS_STRENGTH = nil")
    end
    return apply_glass(string.format(
        "MESH_GLASS_STRENGTH = { blur = %.3f, liquid = %.3f }", strength.blur, strength.liquid
    ))
end

local function apply_glass_enabled(enabled)
    return apply_glass(string.format("MESH_GLASS_LAYERS = %s", tostring(enabled)))
end

local function reapply_glass()
    if glass_enabled ~= nil then
        apply_glass_enabled(glass_enabled)
    end
    if glass_strength ~= nil then
        apply_glass_strength(glass_strength or nil)
    end
end

-- Hyprland socket2 event lines: `eventname>>params`
local WORKSPACE_LIST_EVENTS = {
    createworkspace = true,
    createworkspacev2 = true,
    destroyworkspace = true,
    destroyworkspacev2 = true,
    openwindow = true,
    closewindow = true,
    movewindow = true,
    movewindowv2 = true,
    moveworkspace = true,
    moveworkspacev2 = true,
}

-- Hyprland reports no event for a window that is only moved or resized; its
-- new rectangle arrives with the next of these or with the safety-net poll.
local WINDOW_LIST_EVENTS = {
    openwindow = true,
    closewindow = true,
    movewindow = true,
    movewindowv2 = true,
    fullscreen = true,
    changefloatingmode = true,
}

local function on_window_event(event, payload)
    if WINDOW_LIST_EVENTS[event] then
        schedule_window_refresh()
    elseif event == "activewindowv2" then
        -- Hyprland repeats this event whenever the focused window's title
        -- changes; only a different window alters the focus order.
        local id = window_id(payload)
        if id ~= focused_window then
            focused_window = id
            schedule_window_refresh()
        end
    elseif event == "windowtitlev2" then
        local address, title = payload:match("^(%x+),(.*)$")
        local id = window_id(address)
        if id then
            note_title(id, title)
        end
    end
end

local function parse_active_window_event(payload)
    local class, title = payload:match("^(.-),(.*)$")
    if not class then
        return nil, false
    end
    if class == "" and title == "" then
        return nil, true
    end
    return { class = class, title = title }, true
end

local function parse_workspace_v2_event(payload)
    local id = tonumber(payload:match("^(%-?%d+),"))
    return id
end

local function on_ext_record(self, line)
    local record = decode_record(line)
    if record == nil then
        return
    end
    local event = record.event
    local id = record.id
    if event == "added" then
        ext_handles[id] = { state = 0 }
    elseif event == "removed" then
        ext_handles[id] = nil
    elseif event == "done" then
        ext_ready = true
        local workspaces, active = ext_snapshot()
        commit_state(self, {
            available = active ~= nil or state.available,
            active_workspace = active or state.active_workspace,
            active_window = state.active_window,
            workspaces = workspaces,
        })
    else
        local handle = ext_handles[id]
        if handle == nil then
            return
        end
        if event == "name" then
            handle.name = record.value
        elseif event == "coordinates" then
            handle.coordinates = record.value
        elseif event == "state" and type(record.value) == "number" then
            local was_active = bit32.band(handle.state, EXT_ACTIVE) ~= 0
            handle.state = record.value
            if not was_active and bit32.band(record.value, EXT_ACTIVE) ~= 0 then
                handle.activated = true
            end
        end
    end
end

-- Handle one socket2 line at a time. Workspace changes are ordered state
-- transitions, not just a final snapshot: keeping the callback line-oriented
-- lets the backend publish every hop in a rapid sequence. The shell can still
-- batch ordinary provider updates, while the WorkspaceChanged event emitted
-- for each hop remains an ordering barrier for this stream.
function on_stream_line(self, program, line)
    if program == ext_program then
        on_ext_record(self, line)
        return
    end
    if program ~= stream_program then
        return
    end

    local event, payload = line:match("^([%a%d]+)>>(.*)$")
    if not event then
        return
    end
    if event == "configreloaded" then
        reapply_glass()
        return
    end
    local repeated_focus = event == "activewindowv2" and window_id(payload) == focused_window
    on_window_event(event, payload)

    local active_window = nil
    local has_active_window_payload = false
    local active_workspace = nil
    local needs_active_window_query = false
    local needs_active_workspace_query = false
    local needs_workspace_list_query = false

    if event == "activewindow" then
        active_window, has_active_window_payload = parse_active_window_event(payload)
        if is_retitle(active_window) then
            retitled_window, retitled_self = active_window, self
            return
        end
        retitled_window, retitled_self = nil, nil
    elseif event == "activewindowv2" then
        -- The v2 event carries only the address. Query just this field when
        -- there is no richer activewindow line to use.
        needs_active_window_query = not repeated_focus
        if not repeated_focus then
            retitled_window, retitled_self = nil, nil
        end
    elseif event == "workspacev2" then
        active_workspace = parse_workspace_v2_event(payload)
        needs_active_workspace_query = active_workspace == nil
    elseif event == "workspace" then
        -- Legacy payloads carry a workspace name, commonly the numeric id.
        active_workspace = tonumber(payload)
        needs_active_workspace_query = active_workspace == nil
    elseif event == "focusedmon" then
        local workspace_name = payload:match("^[^,]*,(.*)$") or ""
        active_workspace = tonumber(workspace_name)
        needs_active_workspace_query = active_workspace == nil
    elseif WORKSPACE_LIST_EVENTS[event] then
        needs_workspace_list_query = true
    end

    if not (has_active_window_payload
        or active_workspace ~= nil
        or needs_active_window_query
        or needs_active_workspace_query
        or needs_workspace_list_query) then
        return
    end

    local next_state = {
        available = state.available,
        active_workspace = state.active_workspace,
        active_window = state.active_window,
        workspaces = state.workspaces,
    }

    if has_active_window_payload then
        next_state.active_window = active_window
        next_state.available = true
    elseif needs_active_window_query then
        local result = query_active_window()
        if result.success then
            next_state.active_window = parse_active_window(result.stdout or "")
            next_state.available = true
        end
    end

    if active_workspace ~= nil then
        next_state.active_workspace = active_workspace
        next_state.available = true
    elseif needs_active_workspace_query then
        local parsed = query_active_workspace()
        if parsed then
            next_state.active_workspace = parsed
            next_state.available = true
        end
    end

    if needs_workspace_list_query then
        local hyprland_list = query_workspaces()
        if ext_ready then
            next_state.workspaces = ext_snapshot()
        elseif hyprland_list then
            next_state.workspaces = hyprland_list
            next_state.available = true
        end
    end

    commit_state(self, next_state)
end

-- Named workspaces have non-positive IDs, which selectors do not accept.
local function workspace_selector(id)
    if id > 0 then
        return tostring(id)
    end
    for _, entry in state.workspaces do
        if entry.id == id then
            return "name:" .. entry.name
        end
    end
    return nil
end

function on_command_focus_workspace(self)
    local payload = mesh.service.payload()
    local id = tonumber(payload.id)
    if not id then
        return { ok = false, error = "missing workspace id" }
    end
    log_info("focus_workspace(" .. tostring(id) .. ")")
    local workspace = workspace_selector(id)
    if workspace == nil then
        return { ok = false, error = "unknown named workspace id" }
    end
    local dispatcher = 'hl.dsp.focus({ workspace = ' .. string.format("%q", workspace) .. ' })'
    local result = mesh.exec("hyprctl", { "dispatch", dispatcher })

    -- Hyprland 0.55 replaced the legacy dispatcher arguments with Lua
    -- dispatcher expressions. Retain the old form as a compatibility fallback
    -- for installations that have not moved to the Lua command API yet.
    if not result.success then
        result = mesh.exec("hyprctl", { "dispatch", "workspace", workspace })
    end

    if not result.success then
        log_warn("workspace dispatch failed: " .. trim(result.stderr))
    end

    -- Do not synchronously refresh here. The dispatch can return before
    -- Hyprland exposes the new active workspace, so an immediate query may
    -- publish the old workspace and make the UI switch back. The event stream
    -- (with the polling fallback) supplies the authoritative update.
    return { ok = result.success, error = result.stderr }
end

-- Only an ID from the published list reaches the dispatcher. That list needs
-- the request socket, so the dispatch goes there too and needs no hyprctl
-- grant.
local function listed_window()
    local id = window_id(mesh.service.payload().id)
    for _, window in window_list or {} do
        if window.id == id and socket_dir then
            return window
        end
    end
    return nil
end

-- Hyprland 0.55 replaced the legacy dispatcher arguments with Lua expressions;
-- older versions reject the first form.
local function dispatch_window(expression, legacy)
    local reply = nil
    for _, request in { expression, legacy } do
        reply = mesh.socket_request(socket_dir .. "/.socket.sock", "/dispatch " .. request)
        if reply.success and trim(reply.response) == "ok" then
            return { ok = true }
        end
        if not reply.success or not socket_dir then
            break
        end
    end
    local message = reply.success and trim(reply.response) or trim(reply.error)
    log_warn("window dispatch failed: " .. message)
    return { ok = false, error = message }
end

-- `workspace` is a Hyprland workspace selector.
local function move_window(id, workspace)
    return dispatch_window(
        'hl.dsp.window.move({ workspace = ' .. string.format("%q", workspace) .. ', follow = false, window = "address:' .. id .. '" })',
        "movetoworkspacesilent " .. workspace .. ",address:" .. id
    )
end

function on_command_focus_window(self)
    local window = listed_window()
    if not window then
        return { ok = false, error = "unknown window id" }
    end
    if window.minimized then
        local workspace = workspace_selector(state.active_workspace)
        if not workspace then
            return { ok = false, error = "unknown named workspace id" }
        end
        local restored = move_window(window.id, workspace)
        if not restored.ok or not socket_dir then
            return restored
        end
    end
    return dispatch_window('hl.dsp.focus({ window = "address:' .. window.id .. '" })', "focuswindow address:" .. window.id)
end

function on_command_minimize_window(self)
    local window = listed_window()
    if not window then
        return { ok = false, error = "unknown window id" }
    end
    return if window.minimized then { ok = true } else move_window(window.id, MINIMIZED)
end

function on_command_close_window(self)
    local window = listed_window()
    if not window then
        return { ok = false, error = "unknown window id" }
    end
    return dispatch_window('hl.dsp.window.close({ window = "address:' .. window.id .. '" })', "closewindow address:" .. window.id)
end

-- A negative value restores the presets in the Hyprland config.
function on_command_set_glass_strength(self)
    local payload = mesh.service.payload()
    local blur = tonumber(payload.blur)
    local liquid = tonumber(payload.liquid)
    if blur and liquid and blur >= 0 and liquid >= 0 then
        glass_strength = {
            blur = math.min(100, blur),
            liquid = math.min(100, liquid),
        }
    else
        glass_strength = false
    end
    return apply_glass_strength(glass_strength or nil)
end

-- Switch the compositor's glass for every MESH layer on or off. Themes that
-- are solid colours turn it off so their surfaces are not drawn as glass.
function on_command_set_glass_enabled(self)
    glass_enabled = mesh.service.payload().enabled == true
    return apply_glass_enabled(glass_enabled)
end
