local test = require("mesh.test")

local function shelf(h, services)
    local ui = h.mount({ props = { view = "shelf" }, services = services })
    h.advance(1000)
    return ui
end

local function content(ui, class)
    return ui:find({ class = class, hidden = true }).attrs.content
end

test("the volume slab shows the level and mutes", function(h)
    local ui = shelf(h, { ["mesh.audio"] = { percent = 42, muted = false } })
    h.expect(content(ui, "kiln-slab-figure")).contains("42")
    local slider = ui:find({ class = "kiln-slider", hidden = true })
    h.expect(tonumber(slider.value)).equals(42)
    h.expect(slider.disabled).falsy()
    h.service("mesh.audio", { percent = 70, muted = true })
    h.expect(tonumber(ui:find({ class = "kiln-slider", hidden = true }).value)).equals(70)
    h.expect(ui:all({ class = "kiln-chip-wide", hidden = true })[1].pressed).truthy()
end)

test("the media slab names the track and falls back when silent", function(h)
    local ui = shelf(h, { ["mesh.media"] = { title = "Glaze", artist = "Kaolin", playback_state = "playing", length = 200 } })
    local slab = ui:find({ class = "kiln-media-slab", hidden = true })
    h.expect(slab).exists()
    local titles = {}
    for _, node in ui:all({ class = "kiln-ellipsis", hidden = true }) do
        titles[#titles + 1] = node.attrs.content
    end
    h.expect(titles).contains("Glaze").contains("Kaolin")
    h.expect(ui:all({ class = "kiln-chip-fire", hidden = true })[1].attrs["aria-label"]).equals("Pause")
    h.service("mesh.media", { title = "", artist = "" })
    titles = {}
    for _, node in ui:all({ class = "kiln-ellipsis", hidden = true }) do
        titles[#titles + 1] = node.attrs.content
    end
    h.expect(titles).lacks("Glaze")
    h.expect(ui:all({ class = "kiln-chip-fire", hidden = true })[1].disabled).truthy()
end)

test("the notes slab lists notifications and the power slab follows the session service", function(h)
    local ui = shelf(h, {
        ["mesh.notifications"] = { notifications = { { id = 3, app_name = "", summary = "Bisque done", body = "" } } },
        ["mesh.session"] = {},
    })
    h.expect(ui:find({ class = "kiln-note-summary", hidden = true }).attrs.content).equals("Bisque done")
    h.expect(ui:find({ class = "kiln-note-app", hidden = true }).attrs.content).equals("Application")
    h.expect(ui:query({ class = "kiln-empty", hidden = true })).missing()
    local keys = ui:all({ class = "kiln-chip-wide", hidden = true })
    h.expect(keys[#keys].disabled).falsy()
    h.service("mesh.notifications", { notifications = {} })
    h.expect(ui:query({ class = "kiln-note-summary", hidden = true })).missing()
    h.expect(ui:find({ class = "kiln-empty", hidden = true })).exists()
end)

test("every slab opens without diagnostics", function(h)
    for _, trigger in { "kilnJar", "kilnMedia", "kilnVolume", "kilnNotes", "kilnPower" } do
        local ui = shelf(h, {
            ["mesh.audio"] = { percent = 42, muted = false },
            ["mesh.media"] = { title = "Glaze", artist = "Kaolin", playback_state = "playing", length = 200 },
            ["mesh.notifications"] = { notifications = {} },
            ["mesh.session"] = {},
        })
        local by_hover = trigger == "kilnMedia" or trigger == "kilnVolume"
        local control = ui:find({ ref = trigger })
        if by_hover then control:hover() else control:tap() end
        h.advance(400)
        h.expect(ui:popups()).count(1)
        h.expect(ui:diagnostics()).equals({})
    end
end)
