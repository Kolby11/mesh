local test = require("mesh.test")

local function expected(h, sk)
    local day = os.date("*t", h.now())
    local seasons = sk and { "ZIMA", "JAR", "LETO", "JESEŇ" } or { "WINTER", "SPRING", "SUMMER", "AUTUMN" }
    return (sk and "Č. " or "NO. ") .. tostring(day.yday) .. " · " .. seasons[1 + math.floor((day.month % 12) / 3)]
end

test("the wallpaper dates its running head and rolls the folio forward overnight", function(h)
    local ui = h.mount({ output = { width = 1280, height = 720 } })
    local folio = { class = "prose-page-head-folio", hidden = true }
    h.expect(ui:find({ class = "prose-page-head-title", hidden = true }).attrs.content).equals("A DESKTOP, IN PROSE")
    h.expect(ui:find(folio).attrs.content).equals(expected(h))
    local before = expected(h)
    h.advance(25 * 60 * 60 * 1000)
    h.expect(ui:find(folio).attrs.content).equals(expected(h))
    h.expect(before ~= expected(h)).truthy()
    h.expect(ui:all({ role = "button" })).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("a narrow Slovak page keeps the folio legible without announcing the decorative text", function(h)
    local ui = h.mount({ output = { width = 360, height = 740 }, settings = { shell = { i18n = { locale = "sk" } } } })
    local title = ui:find({ class = "prose-page-head-title", hidden = true })
    local folio = ui:find({ class = "prose-page-head-folio", hidden = true })
    h.expect(title.attrs.content).equals("PRACOVNÁ PLOCHA V PRÓZE")
    h.expect(folio.attrs.content).equals(expected(h, true))
    h.expect(title.rect.x >= 0 and title.rect.x + title.rect.width <= 360).truthy()
    h.expect(folio.rect.x >= 0 and folio.rect.x + folio.rect.width <= 360).truthy()
    h.expect(title.rect.x + title.rect.width <= folio.rect.x or title.rect.y + title.rect.height <= folio.rect.y).truthy()
    h.expect(ui:query({ class = "prose-page-head-title" })).equals(nil)
    h.expect(ui:accessibility_issues()).count(0)
    h.expect(ui:diagnostics()).count(0)
end)
