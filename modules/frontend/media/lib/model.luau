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

return model
