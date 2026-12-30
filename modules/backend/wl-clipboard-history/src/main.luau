-- Clipboard history provider over wl-clipboard.
--
-- `wl-paste --watch` runs a fixed script on every clipboard change with the
-- text on its stdin. The script prints the first bytes as one hex line, so a
-- copy with newlines stays one stream record. History lives in this table
-- only: nothing is written to disk, and it is gone when the provider stops.
--
-- wl-clipboard 2.2 and later set CLIPBOARD_STATE=sensitive for a copy a
-- password manager marked as secret; the script also checks the offered
-- types for the hint itself, which covers older releases.

local WATCH = "case \"${CLIPBOARD_STATE:-data}\" in sensitive|clear|nil) exit 0 ;; esac\nif wl-paste --list-types 2>/dev/null | grep -qx 'x-kde-passwordManagerHint'; then exit 0; fi\nhead -c 2049 | od -An -v -tx1 | tr -d ' \\n'\necho"
local COPY = { "--type", "text/plain" }
-- For installations that approved only this older grant: the text is readable
-- in the process list while it runs.
local PLAIN_COPY = "printf '%s' \"$1\" | wl-copy --type text/plain >/dev/null 2>&1"

local MAX_ENTRIES = 25
local MAX_BYTES = 2048
local RESTART_MS = 10000
-- A compositor without a data-control protocol ends every watch at once, so
-- the delay doubles up to this limit until one lasts.
local MAX_RESTART_MS = 300000
local MIN_LIFETIME_S = 10
local EXPIRY_CHECK_MS = 30000

state = { available = false, entries = {}, paused = false }

local source = nil
local started_at = 0
local restart_ms = RESTART_MS
local serial = 0

local function publish(entries, paused)
    state = { available = source ~= nil, entries = entries, paused = paused }
end

local function expire_seconds()
    local ok, config = pcall(mesh.config)
    local minutes = ok and type(config) == "table" and tonumber(config.expire_minutes) or 0
    return minutes > 0 and minutes * 60 or nil
end

-- The stream needs no polling, so the timer runs only while an entry can expire.
local function schedule()
    if not source then
        mesh.service.set_poll_interval(restart_ms)
    else
        mesh.service.set_poll_interval(expire_seconds() and #state.entries > 0 and EXPIRY_CHECK_MS or 0)
    end
end

local function drop_expired()
    local limit = expire_seconds()
    if not limit then return end
    local entries = {}
    for _, entry in state.entries do
        if os.time() - entry.time < limit then entries[#entries + 1] = entry end
    end
    if #entries ~= #state.entries then publish(entries, state.paused) end
end

local function decode(hex)
    if #hex == 0 or #hex % 2 ~= 0 or string.find(hex, "[^0-9a-f]") then return nil end
    local bytes = string.gsub(hex, "%x%x", function(pair)
        return string.char(tonumber(pair, 16))
    end)
    local truncated = #bytes > MAX_BYTES
    if truncated then
        bytes = string.sub(bytes, 1, MAX_BYTES)
        -- The cut can land inside a multi-byte character.
        for _ = 1, 3 do
            if utf8.len(bytes) then break end
            bytes = string.sub(bytes, 1, -2)
        end
    end
    if not utf8.len(bytes) or string.find(bytes, "\0", 1, true) then return nil end
    if not string.find(bytes, "%S") then return nil end
    return bytes, truncated
end

local function record(text, truncated)
    local entries = {}
    serial += 1
    entries[1] = { id = tostring(serial), text = text, time = os.time(), truncated = truncated }
    for _, entry in state.entries do
        if entry.text ~= text and #entries < MAX_ENTRIES then
            entries[#entries + 1] = entry
        end
    end
    publish(entries, state.paused)
end

local function launch()
    source = mesh.exec_stream("wl-paste", { "--type", "text", "--watch", "sh", "-c", WATCH }) or nil
    started_at = os.time()
    publish(state.entries, state.paused)
    return source ~= nil
end

function start(self)
    launch()
    schedule()
end

function on_poll(self)
    if not source then launch() end
    drop_expired()
    schedule()
end

function on_stream_event(self, event)
    if not source or event.stream.id ~= source.id then return end
    if event.type == "line" then
        if state.paused then return end
        local text, truncated = decode(event.line or "")
        if text then
            record(text, truncated)
            schedule()
        end
    elseif event.type == "exited" then
        source = nil
        local lived = os.time() - started_at >= MIN_LIFETIME_S
        restart_ms = lived and RESTART_MS or math.min(restart_ms * 2, MAX_RESTART_MS)
        publish(state.entries, state.paused)
        schedule()
    end
end

local function find(id)
    for _, entry in state.entries do
        if entry.id == id then return entry end
    end
    return nil
end

function on_command_copy(self)
    local entry = find(tostring(mesh.service.payload().id or ""))
    if not entry then
        return { ok = false, error = "no such clipboard entry" }
    end
    -- Through a pipe: every local user can read a process's arguments.
    local result
    if mesh.service.can_exec("wl-copy", COPY, { stdin = true }) then
        result = mesh.exec("wl-copy", COPY, { stdin = entry.text })
    elseif mesh.service.can_exec("sh", { "-c", PLAIN_COPY, "sh", entry.text }) then
        result = mesh.exec("sh", { "-c", PLAIN_COPY, "sh", entry.text })
    else
        return { ok = false, error = "copying back is not permitted; review this module's permissions" }
    end
    return { ok = result.success, error = result.success and "" or "wl-copy failed" }
end

function on_command_remove(self)
    local id = tostring(mesh.service.payload().id or "")
    local entries = {}
    for _, entry in state.entries do
        if entry.id ~= id then entries[#entries + 1] = entry end
    end
    if #entries == #state.entries then
        return { ok = false, error = "no such clipboard entry" }
    end
    publish(entries, state.paused)
    return { ok = true, error = "" }
end

function on_command_clear(self)
    publish({}, state.paused)
    return { ok = true, error = "" }
end

function on_command_set_paused(self)
    publish(state.entries, mesh.service.payload().paused == true)
    return { ok = true, error = "" }
end
