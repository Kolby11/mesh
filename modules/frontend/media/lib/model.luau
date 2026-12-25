-- Presentation model for `mesh.media`. It is evaluated once per consuming
-- component, with that component's interface declaration and grants, so it
-- holds no state of its own: every function reads the service when called.
-- A view makes the reader reactive by assigning it to a global:
--     track = computed(media.now_playing)
-- The service publishes the position only when it changes, so a view that
-- shows a running position keeps its own ticker while `playing`:
--     task.every(1000, function() elapsed = media.position() end)
local model = {}

local found, media = pcall(require, "mesh.media@>=1.0")
if not found then
    media = nil
end

local function ready()
    return media ~= nil and media.available == true
end

-- "3:07", or "1:02:45" from an hour up, for a number of seconds.
function model.duration(seconds)
    local total = math.max(0, math.floor(tonumber(seconds) or 0))
    local hours = total // 3600
    local minutes = (total % 3600) // 60
    if hours > 0 then
        return string.format("%d:%02d:%02d", hours, minutes, total % 60)
    end
    return string.format("%d:%02d", minutes, total % 60)
end

-- The playback position in seconds at `now` (an `os.time()` value; the
-- current time when omitted): the published position, advanced by the time
-- since it was sampled while the track plays, and never past a known length.
-- 0 while the service is unavailable.
function model.position(now)
    if not ready() then
        return 0
    end
    local position = media.position
    local sampled_at = media.updated_at
    if media.playback_state == "playing" and sampled_at > 0 then
        position += math.max(0, (now or os.time()) - sampled_at)
    end
    local length = media.length
    return length > 0 and math.min(position, length) or position
end

-- The controlled player's current track at `now` (the current time when
-- omitted).
--   available  whether a media service is serving a player
--   has_track  whether that player has a titled track
--   playing    whether that track is playing
--   state      "unavailable", "playing", "paused" or "stopped"
--   title      track title; "" when unknown
--   artist     track artist; "" when unknown
--   album      track album; "" when unknown
--   art        absolute local path of the cover art; "" when none
--   player     identity of the controlled player; "" when none
--   player_name  `player` without the instance suffix MPRIS adds, to show
--   player_count  how many players `switch_player` steps through
--   position   `position(now)`, in seconds
--   length     track length in seconds; 0 when unknown
--   progress   `position` as a fraction of `length`, 0..1; 0 when the length
--              is unknown
--   icon       semantic icon of the play/pause control: what pressing it does
function model.now_playing(now)
    if not ready() then
        return {
            available = false,
            has_track = false,
            playing = false,
            state = "unavailable",
            title = "",
            artist = "",
            album = "",
            art = "",
            player = "",
            player_name = "",
            player_count = 0,
            position = 0,
            length = 0,
            progress = 0,
            icon = "media-playback-start",
        }
    end
    local has_track = media.title ~= ""
    local playing = has_track and media.playback_state == "playing"
    local position = model.position(now)
    local length = media.length
    return {
        available = true,
        has_track = has_track,
        playing = playing,
        state = media.playback_state,
        title = media.title,
        artist = media.artist,
        album = media.album,
        art = media.art_path,
        player = media.player,
        player_name = (string.gsub(media.player, "%.instance.*$", "")),
        player_count = type(media.players) == "table" and #media.players or 0,
        position = position,
        length = length,
        progress = length > 0 and math.clamp(position / length, 0, 1) or 0,
        icon = playing and "media-playback-pause" or "media-playback-start",
    }
end

-- Actions do nothing while the service is unavailable, and return whether
-- they reached it.

function model.toggle()
    if not ready() then
        return false
    end
    media.play_pause()
    return true
end

function model.next()
    if not ready() then
        return false
    end
    media.next()
    return true
end

-- Hands control to the player `step` places after the current one, wrapping;
-- does nothing with fewer than two players.
function model.switch_player(step)
    local players = ready() and media.players or {}
    if type(players) ~= "table" or #players < 2 then
        return false
    end
    local at = table.find(players, media.player) or 1
    media.select_player(players[(at - 1 + step) % #players + 1])
    return true
end

function model.previous()
    if not ready() then
        return false
    end
    media.previous()
    return true
end

-- Move to `position` seconds into the track; ignores a non-number.
function model.seek(position)
    position = tonumber(position)
    if position == nil or not ready() then
        return false
    end
    media.seek(position)
    return true
end

-- Seconds a requested position is shown without the service reporting it.
-- Providers sample a playing player every two seconds.
local SEEK_TIMEOUT = 5
-- Seconds within which a reported position counts as the expected one.
local SEEK_TOLERANCE = 2

local function track_key()
    return table.concat({ media.player, media.title, media.artist, media.album }, "\t")
end

local function seek_target(value)
    local target = tonumber(value)
    if target == nil or target ~= target or not ready() then
        return nil
    end
    local length = media.length
    return math.clamp(target, 0, length > 0 and length or math.huge)
end

-- The state of one seek control. `mesh.media` does not acknowledge a seek, and
-- a player applies one late or lands near the requested position, so a control
-- bound to `position()` alone jumps back to the old position and forward
-- again. A seeker holds what the control must show meanwhile; it belongs to
-- the view that creates it.
--   seek.begin()         a pointer drag starts
--   seek.preview(value)  the drag is at `value` seconds; returns it clamped
--                        to the track, or nil while no drag is running
--   seek.commit(value)   the drag ended, or a key stepped, at `value`: sends
--                        the seek and returns whether it reached the service.
--                        A drag whose track changed under it sends nothing.
--   seek.position(now)   the position to show at `now` (the current time when
--                        omitted): the drag's, then the requested one (which
--                        advances while playing) until the service reports the
--                        player there or somewhere else it jumped to, the
--                        track changes, or five seconds pass; `position(now)`
--                        otherwise
function model.seeker()
    local seeker = {}
    local drag_track = nil
    local drag_position = nil
    local pending = nil

    function seeker.begin()
        pending = nil
        drag_position = nil
        drag_track = ready() and track_key() or nil
    end

    function seeker.preview(value)
        if drag_track == nil or not ready() or drag_track ~= track_key() then
            return nil
        end
        drag_position = seek_target(value)
        return drag_position
    end

    function seeker.commit(value, now)
        local dragged_track = drag_track
        drag_track, drag_position = nil, nil
        local target = seek_target(value)
        if target == nil or (dragged_track ~= nil and dragged_track ~= track_key()) then
            return false
        end
        pending = {
            target = target,
            at = now or os.time(),
            track = track_key(),
            sample_position = media.position,
            sample_at = media.updated_at,
            sample_playing = media.playback_state == "playing",
        }
        media.seek(target)
        return true
    end

    function seeker.position(now)
        now = now or os.time()
        local reported = model.position(now)
        if not ready() then
            drag_track, drag_position, pending = nil, nil, nil
            return reported
        end
        if drag_track ~= nil then
            if drag_track == track_key() then
                return drag_position or reported
            end
            drag_track, drag_position = nil, nil
        end
        if pending == nil then
            return reported
        end
        if pending.track ~= track_key() or now - pending.at >= SEEK_TIMEOUT then
            pending = nil
            return reported
        end
        local playing = media.playback_state == "playing"
        local expected = pending.target + (playing and math.max(0, now - pending.at) or 0)
        if media.position ~= pending.sample_position or media.updated_at ~= pending.sample_at then
            local heading = pending.sample_position
            if pending.sample_playing then
                heading += math.max(0, media.updated_at - pending.sample_at)
            end
            if math.abs(reported - expected) <= SEEK_TOLERANCE
                or math.abs(media.position - heading) > SEEK_TOLERANCE then
                pending = nil
                return reported
            end
            -- A sample taken before the player applied the seek.
            pending.sample_position = media.position
            pending.sample_at = media.updated_at
            pending.sample_playing = playing
        end
        local length = media.length
        return length > 0 and math.min(expected, length) or expected
    end

    return seeker
end

return model
