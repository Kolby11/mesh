-- Hyprland applications provider.
--
-- Pinned apps are XDG desktop entries; running state comes from Hyprland
-- clients matched by window class. Window open/close/focus events on the
-- socket2 stream trigger a client re-read, so the idle path spawns nothing.
-- Every launchable entry is indexed in start, for launcher grids: the snapshot
-- that makes the provider ready already lists them, so a launcher opened right
-- after a profile switch is not empty. The directories are listed again when an
-- unindexed application opens a window and every REINDEX_SECONDS, and read
-- again only when that listing changed. They are not watched: package managers
-- such as Nix replace the directory behind a symlink, which inotify misses.

local DEFAULT_PINNED = { "kitty", "firefox", "zen", "vesktop", "spotify", "code", "steam", "blender" }
local FALLBACK_POLL_MS = 2000
local SAFETY_POLL_MS = 30000
-- A failed window query (Hyprland busy, a timeout under load) is retried
-- soon; until then the dock keeps its last list instead of emptying. Only
-- repeated failures report Hyprland unavailable.
local RETRY_MS = 1000
local FAILURES_BEFORE_UNAVAILABLE = 3
local REINDEX_SECONDS = 300
local query_failures = 0

state = { available = false, apps = {}, installed = {} }

local data_dirs = nil
-- Desktop id -> parsed entry (or false when no entry exists).
local entries = {}
-- Lowercased window class -> desktop id.
local class_index = {}
local listing = nil
local listed_at = 0
-- A window's application was looked up outside the index since the last listing.
local unindexed = false
local socket_dir = nil
-- Where the sockets are, kept while the event stream is closed.
local session_dir = nil
-- The Hyprland instance signature. hyprctl needs one to reach a compositor,
-- so without it no query is attempted and nothing polls.
local session = nil
-- Matches the published snapshot while a refresh is waiting for Hyprland.
-- Each app's addresses are ordered by most recently focused window.
local windows_by_app = {}
-- Address of the focused window in that snapshot, without `0x`; "" when no
-- window is focused, nil before the first successful read.
local focused_address = nil

local function shell_value(script)
    local result = mesh.exec("sh", { "-c", script })
    local value = result.success and (result.stdout or "") or ""
    return value ~= "" and value or nil
end

local function resolve_data_dirs()
    if data_dirs then
        return data_dirs
    end
    data_dirs = {}
    local joined = shell_value("printf '%s' \"${XDG_DATA_HOME:-$HOME/.local/share}:$HOME/.nix-profile/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}\"") or "/usr/share"
    for dir in joined:gmatch("[^:]+") do
        if dir:sub(1, 1) == "/" then
            data_dirs[#data_dirs + 1] = dir .. "/applications"
        end
    end
    return data_dirs
end

-- Icon theme lookup order mirrors a typical XDG desktop: the Papirus family,
-- Adwaita, then hicolor and pixmaps. Results are cached per icon name. One
-- shell resolves every name in its newline-separated argument and prints
-- `name<TAB>path` lines. It lists the theme directories that exist once, so a
-- name that matches nothing costs a few stats instead of a walk over every
-- data directory, and indexing stays well inside the command deadline.
local ICON_LOOKUP = [==[set -f; nl=$(printf '\nx'); nl=${nl%x}; dirs=''; for b in "${XDG_DATA_HOME:-$HOME/.local/share}" "$HOME/.nix-profile/share" $(printf %s "${XDG_DATA_DIRS:-/usr/local/share:/usr/share}" | tr : " "); do for t in Papirus-Light Papirus Papirus-Dark Adwaita hicolor; do for s in scalable 256x256 128x128 96x96 64x64 48x48; do for c in apps categories; do [ -d "$b/icons/$t/$s/$c" ] && dirs="$dirs$b/icons/$t/$s/$c$nl"; done; done; done; [ -d "$b/pixmaps" ] && dirs="$dirs$b/pixmaps$nl"; done; IFS=$nl; for n in $1; do p=''; for d in $dirs; do if [ -f "$d/$n.svg" ]; then p="$d/$n.svg"; break; elif [ -f "$d/$n.png" ]; then p="$d/$n.png"; break; fi; done; printf '%s\t%s\n' "$n" "$p"; done]==]
local icon_paths = {}

local function resolve_icons(names)
    local pending, seen = {}, {}
    for _, name in names do
        if name ~= "" and name:sub(1, 1) ~= "/" and icon_paths[name] == nil and not seen[name] then
            seen[name] = true
            pending[#pending + 1] = name
        end
    end
    if #pending == 0 then
        return
    end
    for _, name in pending do
        icon_paths[name] = ""
    end
    local result = mesh.exec("sh", { "-c", ICON_LOOKUP, "sh", table.concat(pending, "\n") })
    for line in (result.stdout or ""):gmatch("[^\n]+") do
        local name, path = line:match("^(.-)\t(.*)$")
        if name then
            icon_paths[name] = path
        end
    end
end

-- Resolve an Icon= value to an absolute file. Docks show full-colour app art,
-- so they need the file itself rather than a semantic (tintable) icon name.
local function icon_path(icon)
    if icon == nil or icon == "" then
        return ""
    end
    if icon:sub(1, 1) == "/" then
        return icon
    end
    if icon_paths[icon] == nil then
        resolve_icons({ icon })
    end
    return icon_paths[icon]
end

local function parse_desktop(contents)
    local entry, in_main = {}, false
    for line in contents:gmatch("[^\n]+") do
        local section = line:match("^%[(.+)%]$")
        if section then
            in_main = section == "Desktop Entry"
        elseif in_main then
            local key, value = line:match("^([%w%-]+)%s*=%s*(.*)$")
            if key and entry[key] == nil then
                entry[key] = value
            end
        end
    end
    return entry
end

local function read_entry(id, into, classes)
    into[id] = false
    for _, dir in resolve_data_dirs() do
        local reply = mesh.read_file(dir .. "/" .. id .. ".desktop")
        if reply.success then
            local raw = parse_desktop(reply.contents)
            local entry = {
                id = id,
                name = raw.Name or id,
                icon = raw.Icon or id,
                class = string.lower(raw.StartupWMClass or id),
                listed = raw.NoDisplay ~= "true" and raw.Hidden ~= "true"
                    and (raw.Type or "Application") == "Application" and (raw.Exec or "") ~= "",
            }
            into[id] = entry
            classes[entry.class] = id
            classes[string.lower(id)] = id
            return entry
        end
    end
    return nil
end

local function load_entry(id)
    if entries[id] ~= nil then
        return entries[id] or nil
    end
    return read_entry(id, entries, class_index)
end

local function pinned_ids()
    local ok, config = pcall(mesh.config)
    local list = ok and type(config) == "table" and config.pinned
    return type(list) == "table" and list or DEFAULT_PINNED
end

local function query(name)
    if socket_dir then
        local reply = mesh.socket_request(socket_dir .. "/.socket.sock", "j/" .. name)
        if reply.success then
            return { success = true, stdout = reply.response }
        end
    end
    return mesh.exec("hyprctl", { name, "-j" })
end

local function decode(result)
    if not result.success then
        return nil
    end
    local ok, value = pcall(mesh.json.decode, result.stdout or "")
    return ok and type(value) == "table" and value or nil
end

local function app_id_for_class(class)
    local lowered = string.lower(class or "")
    if lowered == "" then
        return nil
    end
    if class_index[lowered] then
        return class_index[lowered]
    end
    if entries[lowered] == nil then
        unindexed = true
    end
    -- Reverse-DNS classes (org.telegram.desktop) often name their entry.
    if load_entry(class) then
        return class
    end
    if load_entry(lowered) then
        return lowered
    end
    return lowered
end

local LIST_ENTRIES = "for d in \"${XDG_DATA_HOME:-$HOME/.local/share}\" \"$HOME/.nix-profile/share\" $(printf %s \"${XDG_DATA_DIRS:-/usr/local/share:/usr/share}\" | tr : \" \"); do [ -d \"$d/applications\" ] && ls \"$d/applications\"; done; exit 0"
-- Installed entries without running/focus state; refresh() overlays that.
local installed_index = {}

-- Returns whether the installed applications were read again.
local function index_installed()
    listed_at = os.time()
    unindexed = false
    local result = mesh.exec("sh", { "-c", LIST_ENTRIES })
    if not result.success or result.stdout == listing then
        return false
    end
    listing = result.stdout
    -- Refreshes keep using the previous tables while this one waits.
    local next_entries, next_classes = {}, {}
    local seen, listed, icons = {}, {}, {}
    for file in (result.stdout or ""):gmatch("[^\n]+") do
        local id = file:match("^(.+)%.desktop$")
        if id and not seen[id] then
            seen[id] = true
            local entry = read_entry(id, next_entries, next_classes)
            if entry and entry.listed then
                listed[#listed + 1] = entry
                icons[#icons + 1] = entry.icon
            end
        end
    end
    for name, path in icon_paths do
        if path == "" then icon_paths[name] = nil end
    end
    resolve_icons(icons)
    local list = {}
    for _, entry in listed do
        list[#list + 1] = { id = entry.id, name = entry.name, icon = icon_path(entry.icon) }
    end
    table.sort(list, function(a, b)
        return string.lower(a.name) < string.lower(b.name)
    end)
    entries, class_index, installed_index = next_entries, next_classes, list
    return true
end

local function installed_with(running, pins)
    local pinned = {}
    for _, id in pins do
        pinned[id] = true
    end
    local list = {}
    for _, app in installed_index do
        local run = running[app.id]
        list[#list + 1] = {
            id = app.id,
            name = app.name,
            icon = app.icon,
            pinned = pinned[app.id] == true,
            running = run ~= nil,
            focused = run ~= nil and run.focused,
            windows = run and run.windows or 0,
        }
    end
    return list
end

local function steady_interval()
    if not session then return 0 end
    return socket_dir and SAFETY_POLL_MS or FALLBACK_POLL_MS
end

-- `start` leaves the pins it published here, and the host's immediate first
-- poll then has nothing new to read.
local started_with = nil

local function pin_key(pins)
    local ids = {}
    for _, id in pins do ids[#ids + 1] = tostring(id) end
    return table.concat(ids, "\n")
end

local function refresh()
    local pins = pinned_ids()
    if not session then
        windows_by_app = {}
        state = { available = false, apps = {}, installed = installed_with({}, pins) }
        return
    end
    local clients = decode(query("clients"))
    if clients == nil then
        query_failures += 1
        -- Outside Hyprland every query fails; slow down instead of spawning
        -- hyprctl every retry interval forever.
        mesh.service.set_poll_interval(math.min(RETRY_MS * query_failures, SAFETY_POLL_MS))
        if state.available and query_failures < FAILURES_BEFORE_UNAVAILABLE then
            return
        end
        windows_by_app = {}
        state = { available = false, apps = {}, installed = installed_with({}, pins) }
        return
    end
    query_failures = 0
    mesh.service.set_poll_interval(steady_interval())
    local active_window = decode(query("activewindow"))
    local active = active_window or {}

    local running = {}
    local next_windows = {}
    local order = {}
    table.sort(clients, function(a, b)
        return (a.focusHistoryID or 1e9) < (b.focusHistoryID or 1e9)
    end)
    for _, client in clients do
        local id = app_id_for_class(client.class)
        if id and client.mapped ~= false then
            local record = running[id]
            if not record then
                record = { windows = 0, focused = false }
                running[id] = record
                order[#order + 1] = id
            end
            record.windows += 1
            record.focused = record.focused or client.address == active.address
            local addresses = next_windows[id] or {}
            addresses[#addresses + 1] = client.address
            next_windows[id] = addresses
        end
    end

    local apps, listed = {}, {}
    local function push(id, pinned)
        if listed[id] then
            return
        end
        listed[id] = true
        local entry = load_entry(id)
        local run = running[id]
        if not entry and not run then
            return
        end
        apps[#apps + 1] = {
            id = id,
            name = entry and entry.name or id,
            icon = icon_path(entry and entry.icon or id),
            pinned = pinned,
            running = run ~= nil,
            focused = run ~= nil and run.focused,
            windows = run and run.windows or 0,
        }
    end
    for _, id in pins do
        push(tostring(id), true)
    end
    table.sort(order)
    for _, id in order do
        push(id, false)
    end
    windows_by_app = next_windows
    focused_address = active_window and string.gsub(active.address or "", "^0x", "") or nil
    state = { available = true, apps = apps, installed = installed_with(running, pins) }
end

-- Hyprland drops a subscriber that falls behind, so a closed stream is
-- opened again from the poll.
local function connect()
    if session_dir and mesh.socket_stream(session_dir .. "/.socket2.sock") then
        socket_dir = session_dir
    end
end

local function locate_session()
    session = shell_value("printf '%s' \"$HYPRLAND_INSTANCE_SIGNATURE\"")
    local runtime = shell_value("printf '%s' \"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}\"")
    session_dir = session and runtime and runtime .. "/hypr/" .. session or nil
end

function start(self)
    locate_session()
    connect()
    mesh.service.set_poll_interval(steady_interval())
    index_installed()
    local pins = pin_key(pinned_ids())
    refresh()
    if state.available then started_with = pins end
end

local CLIENT_EVENTS = { openwindow = true, closewindow = true, activewindowv2 = true }

local function refresh_and_index()
    refresh()
    if session and (unindexed or os.time() - listed_at >= REINDEX_SECONDS) and index_installed() then
        refresh()
    end
end

function on_stream_batch(self, _program, lines)
    for _, line in lines do
        local event, payload = line:match("^([%a%d]+)>>(.*)$")
        -- Hyprland repeats the focus event whenever the focused window's title
        -- changes, which a terminal spinner does ten times a second.
        local repeated = event == "activewindowv2" and payload == focused_address
        if CLIENT_EVENTS[event or ""] and not repeated then
            refresh_and_index()
            return
        end
    end
    return false
end

function on_stream_closed(self, _program, _success)
    socket_dir = nil
    mesh.service.set_poll_interval(steady_interval())
end

function on_poll(self)
    local pins = started_with
    started_with = nil
    if socket_dir and pins == pin_key(pinned_ids()) then return end
    if not socket_dir then connect() end
    refresh_and_index()
end

local function dispatch(expression)
    local result = mesh.exec("hyprctl", { "dispatch", expression })
    return { ok = result.success, error = result.stderr }
end

-- Focus the app's most recent window; when it already has focus, cycle to its
-- least recent one. Launch it when no window is open.
function on_command_activate(self)
    local id = tostring(mesh.service.payload().id or "")
    if id == "" then
        return { ok = false, error = "missing app id" }
    end
    local addresses = windows_by_app[id]
    if addresses and #addresses > 0 then
        local focused = false
        for _, app in state.apps do
            if app.id == id then
                focused = app.focused
            end
        end
        local target = focused and addresses[#addresses] or addresses[1]
        return dispatch('hl.dsp.focus({ window = "address:' .. target .. '" })')
    end
    return mesh.launch_app(id)
end
