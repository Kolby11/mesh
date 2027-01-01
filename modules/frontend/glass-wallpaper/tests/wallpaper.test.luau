local test = require("mesh.test")

local function mount(h, path)
    return h.mount({
        output = { width = 800, height = 450 },
        theme = "@glass/liquid-theme",
        settings = { shell = { render = { backdrop = { image = path } } } },
    })
end

test("the theme wallpaper covers the output without a selected image", function(h)
    local ui = mount(h, "")
    local base = ui:find({ class = "wallpaper", hidden = true })
    h.expect(base.rect.width).equals(800)
    h.expect(base.rect.height).equals(450)
    h.expect(ui:query({ class = "wallpaper-image", hidden = true })).missing()
    h.expect(ui:all({ class = "wallpaper-glow", hidden = true })).count(2)
    h.expect(ui:diagnostics()).count(0)
end)

test("a missing selected file restores both theme glows instead of a blank backdrop", function(h)
    local ui = mount(h, "/missing/mesh-test-backdrop.png")
    h.expect(ui:query({ class = "wallpaper-image", hidden = true })).missing()
    for _, glow in ipairs({ "wallpaper-glow-primary", "wallpaper-glow-secondary" }) do
        local box = ui:find({ class = glow, hidden = true }).rect
        h.expect(box.width).equals(800)
        h.expect(box.height).equals(450)
    end
    h.expect(ui:calls("mesh.theme")).count(0)
end)
