local test = require("mesh.test")
local LONG = "Najneobhospodarovávateľnejšia aplikácia s veľmi dlhým názvom pre testovanie"

test("a long track title stays inside the radio", function(h)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = {
        ["mesh.media"] = { title = LONG, artist = LONG, player = "mpv", playback_state = "playing", position = 60, length = 240 },
    } })
    h.advance(1000)
    local case = ui:find({ class = "radio-body" }).rect
    for _, class in { "radio-dial", "radio-title", "radio-artist" } do
        local rect = ui:find({ class = class }).rect
        h.expect(rect.x + rect.width).below(case.x + case.width)
    end
end)
