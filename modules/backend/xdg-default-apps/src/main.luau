-- Default applications through xdg-mime.
--
-- A category is a fixed set of MIME types or URL schemes. Its handlers are the
-- installed desktop entries that declare the first of them; `xdg-mime query
-- default` names the current one and `xdg-mime default` writes the choice to
-- the user's mimeapps.list for every type of the category the entry declares.
-- Nothing is polled: a consumer asks for a re-read with `refresh`.

-- No MIME type names a terminal. Terminal emulators are found by their
-- desktop category and the choice is stored as the `x-scheme-handler/terminal`
-- association, which launchers that follow that convention read.
local CATEGORIES = {
    { id = "browser", mimes = { "x-scheme-handler/http", "x-scheme-handler/https", "text/html" } },
    { id = "mail", mimes = { "x-scheme-handler/mailto" } },
    { id = "files", mimes = { "inode/directory" } },
    { id = "terminal", mimes = { "x-scheme-handler/terminal" }, desktop_category = "TerminalEmulator" },
    { id = "image", mimes = { "image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp" } },
    { id = "video", mimes = { "video/mp4", "video/x-matroska", "video/webm", "video/quicktime", "video/x-msvideo" } },
    { id = "audio", mimes = { "audio/mpeg", "audio/flac", "audio/ogg", "audio/x-wav", "audio/mp4" } },
    { id = "text", mimes = { "text/plain" } },
}

-- Every applications directory, in XDG precedence order, printed as
-- `path:Key=value` for the keys a handler list needs. A grant for a shell may
-- hold no `*`, so the files are found by `find -regex` rather than a glob.
local INDEX_ENTRIES = "for d in \"${XDG_DATA_HOME:-$HOME/.local/share}\" \"$HOME/.nix-profile/share\" $(printf %s \"${XDG_DATA_DIRS:-/usr/local/share:/usr/share}\" | tr : \" \"); do [ -d \"$d/applications\" ] && find -L \"$d/applications\" -maxdepth 1 -type f -regex '.+\\.desktop' -exec grep -sHE '^(Name|Icon|MimeType|Categories|NoDisplay|Hidden|Type|Exec)=' {} +; done; exit 0"

state = { available = false, categories = {} }

-- Desktop id -> { id, name, icon, mimes = set, categories = set, listed }.
local entries = {}
local indexed = false
local defaults = {}

local function log_warn(message)
    mesh.log.warn("[xdg-default-apps] " .. message)
end

local function set_of(list)
    local set = {}
    for item in (list or ""):gmatch("[^;]+") do set[item] = true end
    return set
end

local function index_entries()
    local result = mesh.exec("sh", { "-c", INDEX_ENTRIES })
    if not result.success then return false end
    local raw, order = {}, {}
    for line in (result.stdout or ""):gmatch("[^\n]+") do
        local dir, id, key, value = line:match("^(.-)/([^/]+)%.desktop:(%a+)=(.*)$")
        if id then
            if raw[id] == nil then
                raw[id] = { dir = dir }
                order[#order + 1] = id
            end
            -- An entry in an earlier directory hides the same id in a later
            -- one. The Desktop Entry group comes first in a file, so the
            -- first value of a key is its own and later ones are an action's.
            if raw[id].dir == dir and raw[id][key] == nil then raw[id][key] = value end
        end
    end
    entries = {}
    for _, id in order do
        local entry = raw[id]
        if (entry.Type or "Application") == "Application" and entry.Hidden ~= "true" and (entry.Exec or "") ~= "" then
            entries[id] = {
                id = id,
                name = entry.Name or id,
                icon = entry.Icon or "",
                mimes = set_of(entry.MimeType),
                categories = set_of(entry.Categories),
                listed = entry.NoDisplay ~= "true",
            }
        end
    end
    indexed = true
    return true
end

local function handles(entry, category)
    if category.desktop_category then
        return entry.listed and entry.categories[category.desktop_category] == true
    end
    return entry.mimes[category.mimes[1]] == true
end

local function query_default(category)
    local result = mesh.exec("xdg-mime", { "query", "default", category.mimes[1] })
    if not result.success then return nil end
    local id = (result.stdout or ""):match("^%s*(.-)%.desktop%s*$")
    return id or ""
end

local function publish()
    local list = {}
    for _, category in CATEGORIES do
        local current = defaults[category.id] or ""
        local candidates = {}
        for _, entry in entries do
            if handles(entry, category) or entry.id == current then
                candidates[#candidates + 1] = { id = entry.id, name = entry.name, icon = entry.icon }
            end
        end
        table.sort(candidates, function(a, b)
            local left, right = string.lower(a.name), string.lower(b.name)
            if left == right then return a.id < b.id end
            return left < right
        end)
        list[#list + 1] = { id = category.id, mime = category.mimes[1], current = current, candidates = candidates }
    end
    state = { available = true, categories = list }
end

local function load()
    if not index_entries() then
        state = { available = false, categories = {} }
        return false
    end
    for _, category in CATEGORIES do
        local current = query_default(category)
        if current == nil then
            log_warn("xdg-mime query failed for " .. category.mimes[1])
            state = { available = false, categories = {} }
            return false
        end
        defaults[category.id] = current
    end
    publish()
    return true
end

function start(self)
    mesh.service.set_poll_interval(0)
    if mesh.service.has_consumers() then load() end
end

function on_demand(self, active)
    if active and not state.available then load() end
end

function on_command_refresh(self)
    return { ok = load() }
end

function on_command_set_default(self)
    local payload = mesh.service.payload()
    local category_id, app = tostring(payload.category or ""), tostring(payload.app or "")
    local category = nil
    for _, candidate in CATEGORIES do
        if candidate.id == category_id then category = candidate end
    end
    if not category then return { ok = false, error = "unknown category" } end
    if not indexed and not index_entries() then return { ok = false, error = "desktop entries are unreadable" } end
    local entry = entries[app]
    if not entry or not handles(entry, category) then
        return { ok = false, error = "not a handler for this category" }
    end
    for index, mime in category.mimes do
        if index == 1 or category.desktop_category or entry.mimes[mime] then
            local result = mesh.exec("xdg-mime", { "default", app .. ".desktop", mime })
            if not result.success then
                log_warn("xdg-mime default failed: " .. (result.stderr or "unknown error"))
                return { ok = false, error = result.stderr }
            end
        end
    end
    defaults[category.id] = query_default(category) or app
    publish()
    return { ok = true }
end
