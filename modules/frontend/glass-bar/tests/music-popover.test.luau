local test = require("mesh.test")

local PLAYING = {
    title = "Teardrop",
    artist = "Massive Attack",
    album = "Mezzanine",
    playback_state = "playing",
    length = 330,
    player = "Test Player",
}

local function panel_button(ui, name)
    return ui:find({ role = "button", name = name })
end

test("the music popover opens from its pill and drives the player", function(h)
    local ui = h.mount({ width = 1600, services = { ["mesh.media"] = PLAYING } })
    -- The pill's layout animates in when the track arrives; a press during it
    -- lands on the old geometry.
    h.advance(1000)

    h.expect(ui:popups()).count(0)
    h.expect(ui:query({ class = "track-title" })).missing()

    ui:find({ class = "island-trigger" }):tap()
    local popups = ui:popups()
    h.expect(popups).count(1)
    h.expect(popups[1].kind).equals("popover")

    local title = ui:find({ class = "track-title" })
    h.expect(title.visible).equals(true)
    h.expect(title.surface).equals(popups[1].surface)
    h.expect(title.text).equals("Teardrop")
    h.expect(ui:text()).contains("Massive Attack")

    -- Pointer input reaches the popup surface at its own coordinates.
    panel_button(ui, "Next track"):tap()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("next")

    panel_button(ui, "Previous track"):click()
    h.expect(ui:calls("mesh.media")[2].method).equals("previous")
end)
