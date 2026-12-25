-- MPRIS media provider.
--
-- Follow metadata for prompt track changes; periodic samples also cover status
-- and external seeks on players that omit them from metadata notifications.
-- Art downloads run separately so they cannot delay playback publications.

local FORMAT = "{{status}}\t{{playerInstance}}\t{{mpris:length}}\t{{position}}\t{{mpris:artUrl}}\t{{xesam:artist}}\t{{xesam:album}}\t{{xesam:title}}"
local POSITION_POLL_MS = 2000
local IDLE_POLL_MS = 10000
-- While both `--follow` streams run they report status changes and new
-- players, so an idle sample is only a safety net.
local STREAMED_IDLE_POLL_MS = 60000
local live_streams = 0
local prefer_spotify = false
-- The player the user picked; nil follows whichever player reports last.
local chosen = nil
local players = {}

local function idle_poll_ms()
    return live_streams >= 2 and STREAMED_IDLE_POLL_MS or IDLE_POLL_MS
end
local POSITION_TOLERANCE = 1.5
-- Players apply a seek some time after `playerctl position` returns, so a
-- sample taken straight after it still reads the old position.
local SEEK_SETTLE_MS = 300

local EMPTY = {
    available = false, playback_state = "stopped", player = "", players = {}, title = "", artist = "",
    album = "", art_path = "", position = 0, length = 0, updated_at = 0,
}

state = table.clone(EMPTY)

-- Repeated metadata updates for the current track reuse its downloaded art.
local art_url, art_path = "", ""
local requested_art = ""
local art_task

local function now()
    return os.time()
end

local function micros(value)
    local number = tonumber(value)
    if number == nil or number < 0 then
        return 0
    end
    return number / 1000000
end

local function url_decode(text)
    return (text:gsub("%%(%x%x)", function(hex)
        return string.char(tonumber(hex, 16))
    end))
end

-- Returns a local path, downloading once while this art URL remains current.
local function download_art(url)
    if art_url == url then return art_path end
    if not mesh.service.has_capability("net.http") then
        return ""
    end
    local result = mesh.http_request({ url = url, timeout_ms = 10000, cache = true })
    if not result.success then
        mesh.log.debug("[mpris-media] cover art download failed: " .. url)
        return ""
    end
    art_url, art_path = url, result.path
    return art_path
end

local function parse(line)
    local fields = string.split(line, "\t")
    if #fields < 8 then
        return nil
    end
    local status = string.lower(fields[1] or "")
    if status ~= "playing" and status ~= "paused" then
        status = "stopped"
    end
    -- A title may itself contain a tab; keep everything after the 7th field.
    local title = table.concat(fields, "\t", 8)
    return {
        available = true,
        playback_state = status,
        player = fields[2] or "",
        length = micros(fields[3]),
        position = micros(fields[4]),
        art_path = "",
        artist = fields[6] or "",
        album = fields[7] or "",
        title = title,
        updated_at = now(),
    }, fields[5] or ""
end

local poll_ms = 0

local function set_poll(interval)
    if poll_ms == interval then return end
    poll_ms = interval
    mesh.service.set_poll_interval(interval)
end

-- Consumers extrapolate the position from `updated_at`. A sample that agrees
-- with that extrapolation keeps the previous pair, so an uneventful poll
-- leaves the state identical and publishes nothing.
local function keep_extrapolated_position(next_state)
    for _, key in { "available", "playback_state", "player", "title", "artist", "album", "length" } do
        if next_state[key] ~= state[key] then return end
    end
    local expected = state.position
    if state.playback_state == "playing" then
        expected += next_state.updated_at - state.updated_at
    end
    if math.abs(next_state.position - expected) <= POSITION_TOLERANCE then
        next_state.position = state.position
        next_state.updated_at = state.updated_at
    end
end

local function read_players()
    local result = mesh.exec("playerctl", { "--list-all" })
    local found = {}
    for name in (result.success and result.stdout or ""):gmatch("[^\n]+") do
        table.insert(found, name)
    end
    players = found
    if chosen and not table.find(players, chosen) then chosen = nil end
end

local function commit(self, next_state, url, exact)
    next_state.players = players
    local track_changed = next_state.title ~= state.title or next_state.artist ~= state.artist
    if not exact then keep_extrapolated_position(next_state) end
    set_poll(next_state.playback_state == "playing" and POSITION_POLL_MS or idle_poll_ms())
    url = url or ""
    local file = url:match("^file://(.+)$")
    next_state.art_path = file and url_decode(file) or (url == art_url and art_path or "")
    state = next_state
    if url ~= requested_art then
        requested_art = url
        if art_task then task.cancel(art_task) end
        art_task = nil
        if url:match("^https?://") then
            art_task = task.delay(0, function()
                local path = download_art(url)
                if requested_art == url then
                    local current = table.clone(state)
                    current.art_path = path
                    state = current
                    if path == "" then requested_art = "" end
                end
            end)
        end
    end
    if track_changed and state.available and state.title ~= "" then
        self.TrackChanged:fire({ title = state.title, artist = state.artist })
    end
end

local function player_args(args)
    if state.player == "" then return args end
    local selected = { "--player", state.player }
    for _, arg in args do selected[#selected + 1] = arg end
    return selected
end

-- `exact` publishes the position read even when it is within the tolerance.
local function sample(self, exact)
    local args = { "metadata", "--format", FORMAT }
    local selected = chosen and { "--player", chosen, "metadata", "--format", FORMAT }
        or prefer_spotify and { "--player", "spotify,%any", "metadata", "--format", FORMAT } or player_args(args)
    local result = mesh.exec("playerctl", selected)
    if not result.success and state.player ~= "" then
        result = mesh.exec("playerctl", args)
    end
    local line = result.success and (result.stdout or ""):gsub("\n+$", "") or ""
    local parsed, url = parse(line)
    commit(self, parsed or table.clone(EMPTY), url, exact)
end

function start(self)
    prefer_spotify = (mesh.config() or {}).prefer_spotify == true
    set_poll(POSITION_POLL_MS)
    if mesh.exec_stream("playerctl", { "--follow", "metadata", "--format", FORMAT }) then
        live_streams += 1
    else
        mesh.log.warn("[mpris-media] metadata stream unavailable; polling")
    end
    if mesh.exec_stream("playerctl", { "--follow", "status" }) then
        live_streams += 1
    else
        mesh.log.warn("[mpris-media] status stream unavailable; polling")
    end
    read_players()
    sample(self)
end

function on_stream_batch(self, program, lines)
    if program ~= "playerctl" or #lines == 0 then return end
    local line = lines[#lines]
    read_players()
    if chosen or prefer_spotify or line == "" or line == "Playing" or line == "Paused" or line == "Stopped" then
        sample(self)
    else
        local parsed, url = parse(line)
        if parsed then commit(self, parsed, url) end
    end
end

function on_stream_closed(self, program, _success)
    if program ~= "playerctl" then
        return
    end
    live_streams = math.max(0, live_streams - 1)
    read_players()
    sample(self)
end

function on_poll(self)
    sample(self)
end

local function control(self, args)
    local result = mesh.exec("playerctl", player_args(args))
    sample(self)
    return { ok = result.success, error = result.stderr }
end

function on_command_play_pause(self)
    return control(self, { "play-pause" })
end

function on_command_next(self)
    return control(self, { "next" })
end

function on_command_previous(self)
    return control(self, { "previous" })
end

function on_command_select_player(self)
    local player = tostring(mesh.service.payload().player or "")
    read_players()
    if not table.find(players, player) then
        return { ok = false, error = "unknown player" }
    end
    chosen = player
    sample(self, true)
    return { ok = true, error = "" }
end

local seek_task

function on_command_seek(self)
    local position = tonumber(mesh.service.payload().position)
    if position == nil or position < 0 then
        return { ok = false, error = "invalid position" }
    end
    local result = mesh.exec("playerctl", player_args({ "position", string.format("%.3f", position) }))
    if result.success then
        if seek_task then task.cancel(seek_task) end
        seek_task = task.delay(SEEK_SETTLE_MS, function()
            seek_task = nil
            sample(self, true)
        end)
    end
    return { ok = result.success, error = result.stderr }
end
