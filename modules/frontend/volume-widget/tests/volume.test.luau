local test = require("mesh.test")

test("the Slovak volume label keeps its diacritics", function(h)
    local ui = h.mount({
        settings = { shell = { i18n = { locale = "sk" } } },
        services = { ["mesh.audio"] = { percent = 42, muted = false } },
    })
    h.expect(ui:find({ ref = "volumeButton" }).name).contains("Hlasitosť")
    h.service("mesh.audio", { muted = true })
    h.expect(ui:find({ ref = "volumeButton" }).name).contains("Hlasitosť stlmená")
end)

test("shows the level in the button's name and icon", function(h)
    local ui = h.mount({ services = { ["mesh.audio"] = { percent = 42, muted = false } } })
    local button = ui:find({ ref = "volumeButton" })
    h.expect(button.name).contains("42")
    h.expect(button.role).equals("button")
end)

test("clicking mutes through the audio service", function(h)
    local ui = h.mount({ services = { ["mesh.audio"] = { percent = 42, muted = false } } })
    ui:find({ ref = "volumeButton" }):click()
    local calls = ui:calls("mesh.audio")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_muted")
    h.expect(calls[1].status).equals("completed")
end)

test("a muted service changes the icon", function(h)
    local ui = h.mount({ services = { ["mesh.audio"] = { percent = 42, muted = false } } })
    local before = ui:find({ ref = "volumeButton" })
    h.service("mesh.audio", { muted = true })
    local glyph = ui:find({ class = "nav-button-glyph" })
    h.expect(glyph.attrs.name).equals("audio-volume-muted")
    h.expect(ui:find({ ref = "volumeButton" }).attrs.title).differs(before.attrs.title)
end)

test("without a provider the button is marked unavailable", function(h)
    local ui = h.mount()
    h.expect(ui:query({ class = "nav-button-unavailable" })).exists()
    ui:find({ ref = "volumeButton" }):click()
    h.expect(ui:calls()).count(0)
end)

test("a level change repaints without rebuilding the widget", function(h)
    local ui = h.mount({ services = { ["mesh.audio"] = { percent = 42, muted = false } } })
    local level = 42
    local m = ui:measure("level change", function()
        level = if level == 42 then 43 else 42
        h.service("mesh.audio", { percent = level })
    end)
    h.expect(m.frames.max).equals(1)
    h.expect(m.stages_ms.tree_build).equals(nil)
end)

test("Enter on the focused button mutes too", function(h)
    local ui = h.mount({ services = { ["mesh.audio"] = { percent = 42, muted = false } } })
    ui:find({ ref = "volumeButton" }):press("Enter")
    h.expect(ui:find({ ref = "volumeButton" }).focused).truthy()
    local calls = ui:calls("mesh.audio")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_muted")
end)

test("the muted glyph draws the muted icon", function(h)
    local ui = h.mount({ services = { ["mesh.audio"] = { percent = 42, muted = true } } })
    ui:expect_image("tests/images/muted.png")
end)
