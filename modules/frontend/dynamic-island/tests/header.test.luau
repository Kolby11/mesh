local test = require("mesh.test")

local function open(h, tab, settings)
    local ui = h.mount({ width = 1440, scale = 2, output = { width = 1440, height = 900 },
        theme = "@themes/onyx", settings = settings })
    h.advance(600)
    ui:find({ class = "st-glyph-button", name = tab.tabs }):click()
    h.advance(500)
    ui:find({ class = "st-tab", name = tab.panel }):click()
    h.advance(900)
    return ui
end

local function icon_inside(ui, button)
    local box = button.rect
    for _, icon in ui:all({ tag = "icon", hidden = true }) do
        local rect = icon.rect
        local x, y = rect.x + rect.width / 2, rect.y + rect.height / 2
        if x > box.x and x < box.x + box.width and y > box.y and y < box.y + box.height then
            return icon
        end
    end
    error("no icon inside " .. button.name)
end

local function expect_centred(h, ui, name, glyph)
    local button = ui:find({ class = "is-nav-key", name = name })
    local icon = icon_inside(ui, button)
    local box, rect = button.rect, icon.rect
    h.expect(icon.attrs.name).equals(glyph)
    h.expect(box.width).equals(32)
    h.expect(box.height).equals(32)
    h.expect(rect.width).equals(18)
    h.expect(rect.height).equals(18)
    h.expect(rect.x - box.x).equals(7)
    h.expect(rect.y - box.y).equals(7)
end

test("panel header buttons hold their whole icon in the centre", function(h)
    local ui = open(h, { tabs = "Show all panels", panel = "Media" })
    expect_centred(h, ui, "Back", "go-previous")
    expect_centred(h, ui, "Home", "view-grid")
    expect_centred(h, ui, "Close the panel", "window-close")
    h.expect(ui:diagnostics()).count(0)
end)

test("panel header buttons are named in Slovak", function(h)
    local ui = open(h, { tabs = "Zobraziť všetky panely", panel = "Médiá" },
        { shell = { i18n = { locale = "sk" } } })
    expect_centred(h, ui, "Späť", "go-previous")
    expect_centred(h, ui, "Domov", "view-grid")
    expect_centred(h, ui, "Zavrieť panel", "window-close")
end)

test("the volume glyph names a missing sound service instead of a level", function(h)
    local ui = h.mount({ width = 1440, output = { width = 1440, height = 900 }, theme = "@themes/onyx" })
    h.advance(600)
    h.expect(ui:find({ class = "st-glyph-button", name = "Sound unavailable" }).attrs.title).equals("Sound unavailable")
    h.expect(ui:all({ name = "Volume 0%" })).count(0)
    h.service("mesh.audio", { percent = 0, muted = false })
    h.advance(100)
    h.expect(ui:find({ class = "st-glyph-button", name = "Volume 0%" })).exists()
end)
