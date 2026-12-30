local test = require("mesh.test")

local function mount(h, services, theme)
    return h.mount({ theme = theme or "@mesh/frutiger-aero", services = services })
end

local function slider(ui, name)
    return ui:find({ role = "slider", name = name })
end

local function row_value(ui, name)
    local values = ui:all({ class = "qs-row-value" })
    return if name == "Volume" then values[1].text else values[2].text
end

test("shows volume and brightness levels on named sliders", function(h)
    local ui = mount(h, {
        ["mesh.audio"] = { percent = 30, muted = false },
        ["mesh.brightness"] = { level = 70 },
    })
    h.expect(tonumber(slider(ui, "Volume").value)).equals(30)
    h.expect(tonumber(slider(ui, "Brightness").value)).equals(70)
    h.expect(row_value(ui, "Volume")).equals("30%")
    h.expect(row_value(ui, "Brightness")).equals("70%")
    h.expect(slider(ui, "Volume").disabled).falsy()
    h.expect(slider(ui, "Brightness").disabled).falsy()
end)

test("slider keys set the volume and the backlight", function(h)
    local ui = mount(h, {
        ["mesh.audio"] = { percent = 30, muted = false },
        ["mesh.brightness"] = { level = 70 },
    })
    slider(ui, "Volume"):press("ArrowUp")
    slider(ui, "Brightness"):press("ArrowDown")
    local audio = ui:calls("mesh.audio")
    h.expect(audio).count(1)
    h.expect(audio[1].method).equals("set_volume")
    h.expect(audio[1].args.device_id).equals("default")
    h.expect(audio[1].args.percent).equals(35)
    local backlight = ui:calls("mesh.brightness")
    h.expect(backlight).count(1)
    h.expect(backlight[1].method).equals("set")
    h.expect(backlight[1].args.level).equals(65)
    h.expect(ui:diagnostics()).count(0)
end)

test("a desktop without a backlight or sound server disables both sliders", function(h)
    local ui = mount(h, {})
    h.expect(slider(ui, "Volume").disabled).truthy()
    h.expect(slider(ui, "Brightness").disabled).truthy()
    h.expect(ui:text()).lacks("0%")
    slider(ui, "Volume"):press("ArrowUp")
    slider(ui, "Brightness"):press("ArrowUp")
    h.expect(ui:calls()).count(0)
end)

test("losing the audio provider drops the stale level", function(h)
    local ui = mount(h, { ["mesh.audio"] = { percent = 55, muted = false } })
    h.expect(row_value(ui, "Volume")).equals("55%")
    h.service("mesh.audio", { available = false })
    h.expect(slider(ui, "Volume").disabled).truthy()
    h.expect(row_value(ui, "Volume")).differs("55%")
end)

-- The theme snapshot is too large to carry `modes` inline, so the module
-- reads them from the snapshot's details over a few frames.
local DETAILS_MS = 1500

test("Dark and Light switch the active theme's mode and show which is on", function(h)
    local ui = mount(h, {})
    h.advance(DETAILS_MS)
    local dark = ui:find({ role = "button", name = "Dark" })
    local light = ui:find({ role = "button", name = "Light" })
    h.expect(dark.disabled).falsy()
    h.expect(light.disabled).falsy()
    h.expect(light.pressed).truthy()
    h.expect(dark.pressed).falsy()
    dark:click()
    h.advance(DETAILS_MS)
    h.expect(ui:find({ role = "button", name = "Dark" }).pressed).truthy()
    h.expect(ui:find({ role = "button", name = "Light" }).pressed).falsy()
    h.expect(ui:find({ role = "button", name = "Light" }).disabled).falsy()
    h.expect(ui:diagnostics()).count(0)
end)

test("a theme with only a dark mode leaves Light disabled", function(h)
    local ui = mount(h, {}, "@mesh/nord")
    h.advance(DETAILS_MS)
    h.expect(ui:find({ role = "button", name = "Dark" }).disabled).falsy()
    h.expect(ui:find({ role = "button", name = "Light" }).disabled).truthy()
end)

test("Slovak switches the shell locale", function(h)
    local ui = mount(h, {})
    h.expect(ui:find({ role = "button", name = "English" }).pressed).truthy()
    ui:find({ role = "button", name = "Slovak" }):click()
    h.expect(ui:text()).contains("Rýchle nastavenia")
    h.expect(ui:find({ role = "button", name = "Slovenčina" }).pressed).truthy()
    h.expect(ui:find({ role = "button", name = "Angličtina" }).pressed).falsy()
end)

test("a slider without its service is dimmed", function(h)
    local ui = mount(h, {})
    local volume, backlight = slider(ui, "Volume"), slider(ui, "Brightness")
    h.service("mesh.audio", { percent = 30, muted = false })
    h.service("mesh.brightness", { level = 70 })
    h.advance(100)
    h.expect(slider(ui, "Volume").disabled).falsy()
    h.expect(volume.opacity).below(slider(ui, "Volume").opacity)
    h.expect(backlight.opacity).below(slider(ui, "Brightness").opacity)
end)
