local test = require("mesh.test")

local function trigger(ui)
    return ui:find({ ref = "themeButton" })
end

local function glyph(ui)
    return ui:find({ class = "theme-trigger-glyph" }).attrs.name
end

test("the trigger is a named button that opens a popup", function(h)
    local ui = h.mount({ theme = "@mesh/material" })
    local button = trigger(ui)
    h.expect(button.role).equals("button")
    h.expect(button.name).equals("Select theme")
    h.expect(button.attrs.title).equals("Select theme")
    h.expect(button.attrs["aria-haspopup"]).equals("true")
    h.expect(ui:diagnostics()).count(0)
end)

test("a dark theme shows the night glyph", function(h)
    local ui = h.mount({ theme = "@mesh/material" })
    h.expect(glyph(ui)).equals("weather-clear-night")
end)

test("a light theme shows the sun glyph", function(h)
    local ui = h.mount({ theme = "@mesh/paper" })
    h.expect(glyph(ui)).equals("weather-clear")
    local light = h.mount({ theme = "@mesh/material", settings = { shell = { theme = { mode = "light" } } } })
    h.expect(glyph(light)).equals("weather-clear")
end)

test("the label follows the shell locale", function(h)
    local ui = h.mount({ theme = "@mesh/material", settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(trigger(ui).name).equals("Vybrat temu")
end)

test("Enter opens the theme ring and Escape returns to the trigger", function(h)
    local ui = h.mount({ theme = "@mesh/material" })
    trigger(ui):press("Enter")
    h.advance(400)
    h.expect(trigger(ui).expanded).equals(true)
    h.expect(trigger(ui).focused).falsy()
    local options = ui:all({ role = "menuitemradio", hidden = true })
    h.expect(#options).equals(3)
    ui:press("Escape")
    h.advance(400)
    h.expect(trigger(ui).expanded).equals(false)
    h.expect(trigger(ui).focused).truthy()
    for _, call in ui:calls() do h.expect(call.method).equals("read_details") end
    h.expect(ui:diagnostics()).count(0)
end)

test("hovering the trigger opens the ring and leaving closes it", function(h)
    local ui = h.mount({ theme = "@mesh/material" })
    h.expect(trigger(ui).expanded).equals(false)
    trigger(ui):hover()
    h.advance(400)
    h.expect(trigger(ui).expanded).equals(true)
    ui:leave()
    h.advance(800)
    h.expect(trigger(ui).expanded).equals(false)
    h.expect(ui:diagnostics()).count(0)
end)
