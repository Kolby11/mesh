local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.media@>=1.0" then
            if not service then error("service unavailable") end
            return service
        end
        return real_require(name)
    end
    local ok, model = pcall(real_require, "@mesh/media/model")
    require = real_require
    assert(ok, model)
    return model
end

local function playback()
    local calls = {}
    local service = {
        available = true, playback_state = "playing", player = "player.instance42",
        players = { "player.instance42", "radio", "video" },
        title = "Song", artist = "Band", album = "Live", art_path = "",
        position = 12.25, updated_at = 100.75, length = 200,
        seek = function(value) table.insert(calls, value) end,
        select_player = function(id) table.insert(calls, id) end,
        next = function() table.insert(calls, "next") end,
        previous = function() table.insert(calls, "previous") end,
        play_pause = function() table.insert(calls, "toggle") end,
    }
    return load_with(service), service, calls
end

test("an absent player has no active controls", function(h)
    local media = load_with(nil)
    local track = media.now_playing()
    h.expect(track.available).equals(false)
    h.expect(track.progress).equals(0)
    h.expect(track.icon).equals("media-playback-start")
    for _, action in { media.next, media.previous, media.toggle, media.switch_player, media.seek } do
        h.expect(action(1)).equals(false)
    end
    local seeker = media.seeker()
    h.expect(seeker.commit(42, 100)).equals(false)
    h.expect(seeker.position(101)).equals(0)
end)

test("the position advances in fractional seconds through a second boundary", function(h)
    local media, player = playback()
    local track = media.now_playing(101)
    h.expect(track.position).equals(12.5)
    h.expect(track.progress).equals(0.0625)
    h.expect(track.player_name).equals("player")
    h.expect(track.player_count).equals(3)
    h.expect(track.icon).equals("media-playback-pause")
    h.expect(media.position(100)).equals(12.25)
    h.expect(media.position(500)).equals(200)
    player.playback_state = "paused"
    h.expect(media.position(110)).equals(12.25)
    player.length = 0
    h.expect(media.now_playing(110).progress).equals(0)
    h.expect(media.duration(-1)).equals("0:00")
    h.expect(media.duration(187.99)).equals("3:07")
    h.expect(media.duration(3765)).equals("1:02:45")
end)

test("transport forwards one action and wraps the player list", function(h)
    local media, player, calls = playback()
    media.toggle()
    media.next()
    media.previous()
    media.switch_player(-1)
    player.player = "video"
    media.switch_player(1)
    h.expect(media.seek("bad")).equals(false)
    h.expect(media.seek("18.25")).equals(true)
    h.expect(calls).equals({ "toggle", "next", "previous", "video", "player.instance42", 18.25 })
end)

test("successive seeks filter stale samples without rounding up too early", function(h)
    local media, player, calls = playback()
    local seek = media.seeker()
    seek.commit(165, 100.75)
    seek.commit(99.25, 100.875)
    h.expect(seek.position(101)).equals(99.375)
    player.position, player.updated_at = 165.5, 101.125
    h.expect(seek.position(101.125)).equals(99.5)
    player.position, player.updated_at = 99.25, 101.25
    h.expect(math.floor(seek.position(101.25))).equals(99)
    h.expect(calls).equals({ 165, 99.25 })
    player.position, player.updated_at = 170, 105.875
    h.expect(seek.position(105.875)).equals(170)
end)

test("a paused seek stays put and track changes discard a drag", function(h)
    local media, player, calls = playback()
    player.playback_state = "paused"
    local seek = media.seeker()
    seek.commit(45.75, 100.875)
    h.expect(seek.position(102)).equals(45.75)
    h.expect(seek.position(106)).equals(12.25)
    task = { now = h.now }
    seek.begin()
    h.expect(seek.preview(250)).equals(200)
    h.expect(seek.preview(-10)).equals(0)
    player.title = "Song two"
    h.expect(seek.commit(102, 106.5)).equals(false)
    h.expect(calls).equals({ 45.75 })
end)

test("the next update follows playback seconds and stops while paused", function(h)
    local media, player = playback()
    local seek = media.seeker()
    h.expect(seek.next_sample_ms(seek.position(101), 101)).equals(500)
    seek.commit(91.25, 101.875)
    h.expect(seek.next_sample_ms(seek.position(102), 102)).equals(625)
    player.playback_state = "paused"
    h.expect(seek.next_sample_ms(seek.position(106.75), 106.75)).equals(125)
    h.expect(seek.next_sample_ms(seek.position(107), 107)).equals(nil)
end)
