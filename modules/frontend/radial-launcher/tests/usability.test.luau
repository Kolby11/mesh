local test = require("mesh.test")
local function app(id, name, running)
    return { id = id, name = name, icon = "", pinned = false, running = running == true, focused = false, windows = 0 }
end

test("search ignores case outside ASCII", function(h)
    local ui = h.mount({ services = { ["mesh.apps"] = { apps = {}, installed = { app("reader", "Čítačka"), app("files", "Files") } } } })
    h.advance(600)
    ui:find({ role = "text-input", name = "Search applications" }):type("čít")
    h.advance(300)
    h.expect(ui:query({ role = "button", name = "Čítačka" })).exists()
end)

test("the media wedges rest while nothing can play", function(h)
    local bare = h.mount({})
    h.expect(bare:find({ role = "button", name = "Play" }).disabled).equals(true)
    local ui = h.mount({ services = { ["mesh.media"] = { title = "Song", artist = "Band", player = "mpv", playback_state = "paused", position = 1, length = 9 } } })
    h.expect(ui:find({ role = "button", name = "Play" }).disabled).equals(false)
end)
