local test = require("mesh.test")

-- The accent swatches write color-primary; every selected fill on the page has
-- to derive from it, and wallpaper tiles keep one width however the rows wrap.

local IMAGE = "/nonexistent/thumbnail.png"

local function wallpapers(count)
    local rows = {}
    for index = 1, count do
        rows[index] = { path = "/w/" .. index .. ".jpg", name = "wall-" .. index, thumbnail = IMAGE, panorama = "", color = "#223344" }
    end
    return { ["mesh.wallpapers"] = { available = true, directory = "/w", wallpapers = rows } }
end

local function mount(h, theme, services)
    local ui = h.mount({
        services = services, theme = theme, width = 1200, output = { width = 1320, height = 900 },
        settings = { shell = { fonts = { ui_family = "DejaVu Sans" } } },
    })
    h.advance(200)
    ui:find({ role = "tab", name = "Appearance" }):click()
    h.advance(300)
    return ui
end

test("a lone last wallpaper tile is as wide as the others and keeps its aspect ratio", function(h)
    local ui = mount(h, "@glass/liquid-theme", wallpapers(7))
    local tiles = ui:all({ class = "wallpaper-choice" })
    h.expect(#tiles).equals(6)
    ui:find({ role = "button", name = "Show more" }):click()
    h.advance(200)
    tiles = ui:all({ class = "wallpaper-choice" })
    h.expect(#tiles).equals(7)
    local first, last = tiles[1], tiles[#tiles]
    h.expect(last.rect.y).above(first.rect.y)
    h.expect(math.abs(last.rect.width - first.rect.width)).below(1)
    h.expect(math.abs(last.rect.x - first.rect.x)).below(1)
    local frames = ui:all({ class = "wallpaper-frame" })
    local ratio = frames[#frames].rect.width / frames[#frames].rect.height
    h.expect(math.abs(ratio - 16 / 9)).below(0.05)
end)

for _, theme in { "@glass/liquid-theme", "@mesh/material" } do
    test("the " .. theme .. " selected nav item and theme tile follow the orange accent", function(h)
        local ui = mount(h, theme, {})
        ui:find({ role = "button", name = "Orange" }):click()
        h.advance(500)
        ui:expect_image("tests/images/accent-" .. theme:gsub("@mesh/", "") .. ".png", { tolerance = 3, max_diff_ratio = 0.002, require_reference = true })
    end)
end
