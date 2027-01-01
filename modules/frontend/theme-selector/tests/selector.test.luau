local test = require("mesh.test")

-- The popover opens from the theme widget's button, which this module does not
-- own; mounted alone its content renders in place.

local function bubbles(ui)
    local names = {}
    for _, el in ui:all({ role = "menuitemradio" }) do
        names[#names + 1] = el.name
    end
    return names
end

local function checked(ui)
    local names = {}
    for _, el in ui:all({ role = "menuitemradio" }) do
        if el.attrs["aria-checked"] == "true" then
            names[#names + 1] = el.name
        end
    end
    return names
end

test("the ring centres on and marks the active theme", function(h)
    local ui = h.mount({ theme = "@themes/nord" })
    h.expect(bubbles(ui)).equals({ "Gruvbox", "Nord", "Catppuccin Mocha" })
    h.expect(checked(ui)).equals({ "Nord" })
    h.expect(ui:text()).contains("Theme: Nord")
    h.expect(ui:find({ class = "bubble-options-stage" }).attrs["aria-label"]).equals("Select theme")
end)

test("clicking a bubble applies its theme and moves the mark", function(h)
    local ui = h.mount({ theme = "@themes/nord" })
    ui:find({ role = "menuitemradio", name = "Catppuccin Mocha" }):click()
    h.expect(checked(ui)).equals({ "Catppuccin Mocha" })
    h.advance(300)
    -- The shell applied it: the mark and label hold once the service reports it.
    h.expect(checked(ui)).equals({ "Catppuccin Mocha" })
    h.expect(ui:text()).contains("Theme: Catppuccin Mocha")
    -- The ring stays put while the popover is open.
    h.expect(bubbles(ui)).equals({ "Gruvbox", "Nord", "Catppuccin Mocha" })
    h.expect(ui:diagnostics()).count(0)
end)

test("Enter on a focused bubble applies its theme", function(h)
    local ui = h.mount({ theme = "@themes/nord" })
    ui:find({ role = "menuitemradio", name = "Gruvbox" }):press("Enter")
    h.advance(300)
    h.expect(checked(ui)).equals({ "Gruvbox" })
    h.expect(ui:text()).contains("Theme: Gruvbox")
end)

test("the pin button keeps the theme for this shell and back", function(h)
    local ui = h.mount({ theme = "@themes/nord" })
    h.expect(ui:text()).contains("Presets without a pinned theme share this theme")
    ui:find({ role = "button", name = "Keep for this preset" }):click()
    h.advance(300)
    h.expect(ui:text()).contains("This preset has its own theme")
    ui:find({ role = "button", name = "Make this the shared theme" }):click()
    h.advance(300)
    h.expect(ui:text()).contains("Presets without a pinned theme share this theme")
    h.expect(checked(ui)).equals({ "Nord" })
end)

test("labels follow the shell's language", function(h)
    local ui = h.mount({ theme = "@themes/nord", settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:text()).contains("Téma: Nord").contains("Predvoľby bez vlastnej témy zdieľajú túto tému")
    h.expect(ui:query({ role = "button", name = "Ponechať pre túto predvoľbu" })).exists()
    h.expect(ui:find({ class = "theme-float-shell", hidden = true }).attrs["aria-label"]).equals("Vybrať tému")
end)
