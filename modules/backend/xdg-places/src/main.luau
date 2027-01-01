-- The user's places: the home directory, the XDG user directories that exist
-- (read from `user-dirs.dirs`, never written) and the user's own shortcuts,
-- kept in `self.storage`.
--
-- Paths reach a shell only as whole positional arguments of fixed scripts, and
-- `open` takes an id, so a consumer can open nothing the provider did not
-- publish. Opening runs `xdg-open` detached; without that grant the list
-- still works and `open` reports `open_not_permitted`.

local READ = [=[if [ "$1" = dirs ]; then
    printf '%s\n' "$HOME"
    f="${XDG_CONFIG_HOME:-$HOME/.config}/user-dirs.dirs"
    [ -r "$f" ] && head -c 16384 -- "$f"
    exit 0
fi
set -f
IFS='
'
for p in $2; do
    if [ -d "$p" ]; then printf 'd\n'
    elif [ -f "$p" ]; then printf 'f\n'
    else printf 'x\n'
    fi
done]=]

local OPEN = [=[command -v xdg-open >/dev/null 2>&1 || exit 4
if command -v setsid >/dev/null 2>&1; then
    setsid -f xdg-open "$1" </dev/null >/dev/null 2>&1
else
    xdg-open "$1" </dev/null >/dev/null 2>&1 &
fi]=]
local NO_OPENER = 4

local MAX_CUSTOM = 48
local MAX_PATH_LENGTH = 1024
local MAX_LABEL_LENGTH = 80

-- The order shortcuts are published in; `key` is the name between `XDG_` and
-- `_DIR` in user-dirs.dirs.
local ROLES = {
    { key = "DESKTOP", role = "desktop" },
    { key = "DOCUMENTS", role = "documents" },
    { key = "DOWNLOAD", role = "download" },
    { key = "MUSIC", role = "music" },
    { key = "PICTURES", role = "pictures" },
    { key = "VIDEOS", role = "videos" },
    { key = "PUBLICSHARE", role = "publicshare" },
    { key = "TEMPLATES", role = "templates" },
}

state = { available = false, can_open = true, places = {} }

local home = ""
local standard = {}
local custom = {}
local next_id = 1
local open_error = nil

local function basename(path)
    return path:match("([^/]+)$") or path
end

-- An absolute path without `.` or `..` segments, repeated or trailing
-- slashes, or control characters; `~` is the home directory.
local function clean_path(value)
    if type(value) ~= "string" then return nil end
    local path = value:gsub("^%s+", ""):gsub("%s+$", "")
    if path == "~" or path:sub(1, 2) == "~/" then
        if home == "" then return nil end
        path = home .. path:sub(2)
    end
    if path:sub(1, 1) ~= "/" or #path > MAX_PATH_LENGTH or path:find("%c") then return nil end
    local segments = {}
    for segment in path:gmatch("[^/]+") do
        if segment == ".." then return nil end
        if segment ~= "." then segments[#segments + 1] = segment end
    end
    return "/" .. table.concat(segments, "/")
end

-- Whole characters only: a cut inside one leaves text no snapshot can carry.
local function shorten(text, limit)
    if #text <= limit then return text end
    while limit > 0 do
        local next_byte = string.byte(text, limit + 1)
        if next_byte < 0x80 or next_byte >= 0xC0 then break end
        limit -= 1
    end
    return string.sub(text, 1, limit)
end

local function clean_label(value)
    if type(value) ~= "string" then return nil end
    local label = value:gsub("%c+", " "):gsub("^%s+", ""):gsub("%s+$", "")
    if label == "" or not utf8.len(label) then return nil end
    return shorten(label, MAX_LABEL_LENGTH)
end

-- The value of one `XDG_<KEY>_DIR="…"` line: double-quoted, with backslash
-- escapes, and either absolute or starting with `$HOME/`.
local function parse_user_dirs(text)
    local found = {}
    for line in text:gmatch("[^\n]+") do
        local key, quoted = line:match("^%s*XDG_([A-Z]+)_DIR%s*=%s*\"(.*)\"%s*$")
        if key then
            local value = quoted:gsub("\\(.)", "%1")
            local relative = value:match("^%$HOME(/.*)$") or (value == "$HOME" and "/")
            if relative then value = home .. relative end
            found[key] = clean_path(value)
        end
    end
    return found
end

local function probe(paths)
    if #paths == 0 then return {} end
    local result = mesh.exec("sh", { "-c", READ, "sh", "probe", table.concat(paths, "\n") })
    if not result.success then return nil end
    local kinds = {}
    for mark in (result.stdout or ""):gmatch("[^\n]+") do kinds[#kinds + 1] = mark end
    return #kinds == #paths and kinds or nil
end

local function publish()
    local places = {}
    for _, place in standard do
        places[#places + 1] = {
            id = "xdg:" .. place.role,
            label = basename(place.path),
            path = place.path,
            kind = "folder",
            role = place.role,
            custom = false,
            present = true,
        }
    end
    for _, entry in custom do
        places[#places + 1] = {
            id = entry.id,
            label = entry.label,
            path = entry.path,
            kind = entry.kind,
            role = "",
            custom = true,
            present = entry.present,
        }
    end
    state = { available = home ~= "", can_open = open_error == nil, places = places }
end

local function save(self)
    local entries = {}
    for index, entry in custom do
        entries[index] = { id = entry.id, label = entry.label, path = entry.path, kind = entry.kind }
    end
    self.storage.entries = entries
    self.storage.next_id = next_id
end

local function refresh()
    local listed = mesh.exec("sh", { "-c", READ, "sh", "dirs", "-" })
    local text = listed.success and listed.stdout or ""
    local first = text:match("^([^\n]*)") or ""
    if first:sub(1, 1) ~= "/" then
        home = ""
        publish()
        return
    end
    home = clean_path(first) or ""
    if home == "" then
        publish()
        return
    end

    local dirs = parse_user_dirs(text:sub(#first + 2))
    local candidates = { { role = "home", path = home } }
    local seen = { [home] = true }
    for _, entry in ROLES do
        local path = dirs[entry.key]
        if path and not seen[path] then
            seen[path] = true
            candidates[#candidates + 1] = { role = entry.role, path = path }
        end
    end

    local paths = {}
    for _, place in candidates do paths[#paths + 1] = place.path end
    for _, entry in custom do paths[#paths + 1] = entry.path end
    local kinds = probe(paths)
    if not kinds then
        publish()
        return
    end

    standard = {}
    for index, place in candidates do
        if kinds[index] == "d" then standard[#standard + 1] = place end
    end
    for index, entry in custom do
        local mark = kinds[#candidates + index]
        entry.present = mark ~= "x"
        if mark == "d" then entry.kind = "folder" elseif mark == "f" then entry.kind = "file" end
    end
    publish()
end

local function find(id)
    for _, place in state.places do
        if place.id == id then return place end
    end
    return nil
end

local function custom_index(id)
    for index, entry in custom do
        if entry.id == id then return index end
    end
    return nil
end

function start(self)
    mesh.service.set_poll_interval(0)
    local saved = self.storage
    if type(saved.entries) == "table" then
        for _, record in saved.entries do
            local path = type(record) == "table" and type(record.path) == "string" and record.path
            local label = type(record) == "table" and clean_label(record.label)
            if path and label and path:sub(1, 1) == "/" and #custom < MAX_CUSTOM then
                custom[#custom + 1] = {
                    id = tostring(record.id or ("user:" .. (#custom + 1))),
                    label = label,
                    path = path,
                    kind = record.kind == "file" and "file" or "folder",
                    present = false,
                }
            end
        end
    end
    next_id = math.max(math.floor(tonumber(saved.next_id) or 1), #custom + 1)
    refresh()
end

function on_command_refresh(self)
    refresh()
    return { ok = true }
end

function on_command_open(self)
    local place = find(mesh.service.payload().id)
    if not place then return { ok = false, error = "unknown_place" } end
    if open_error then return { ok = false, error = open_error } end
    local kinds = probe({ place.path })
    if not kinds or kinds[1] == "x" then
        refresh()
        return { ok = false, error = "missing" }
    end
    if type(mesh.open_path) == "function" then
        local result = mesh.open_path(place.path)
        if result.ok then return { ok = true } end
        return { ok = false, error = "open_failed" }
    end
    local result = mesh.exec("sh", { "-c", OPEN, "sh", place.path })
    if result.success then return { ok = true } end
    if (result.stderr or ""):find("^denied mesh%.exec") then
        open_error = "open_not_permitted"
    elseif result.code == NO_OPENER then
        open_error = "open_unavailable"
    else
        return { ok = false, error = "open_failed" }
    end
    publish()
    return { ok = false, error = open_error }
end

function on_command_add(self)
    local payload = mesh.service.payload()
    local path = clean_path(payload.path)
    if not path then return { ok = false, error = "invalid_path" } end
    if #custom >= MAX_CUSTOM then return { ok = false, error = "place_limit" } end
    for _, place in state.places do
        if place.path == path then return { ok = false, error = "duplicate" } end
    end
    local kinds = probe({ path })
    if not kinds or kinds[1] == "x" then return { ok = false, error = "not_found" } end
    custom[#custom + 1] = {
        id = "user:" .. next_id,
        label = clean_label(payload.label) or basename(path),
        path = path,
        kind = kinds[1] == "f" and "file" or "folder",
        present = true,
    }
    next_id += 1
    save(self)
    publish()
    return { ok = true }
end

function on_command_rename(self)
    local payload = mesh.service.payload()
    local index = custom_index(payload.id)
    if not index then return { ok = false, error = find(payload.id) and "not_custom" or "unknown_place" } end
    local label = clean_label(payload.label)
    if not label then return { ok = false, error = "empty_label" } end
    custom[index].label = label
    save(self)
    publish()
    return { ok = true }
end

function on_command_remove(self)
    local id = mesh.service.payload().id
    local index = custom_index(id)
    if not index then return { ok = false, error = find(id) and "not_custom" or "unknown_place" } end
    table.remove(custom, index)
    save(self)
    publish()
    return { ok = true }
end
