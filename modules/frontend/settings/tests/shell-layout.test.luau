local test = require("mesh.test")

-- `mesh.packages` is the shell's own, so the cards show the test's profile.

local function mount(h, options)
    options.width, options.output = 1200, { width = 1320, height = 900 }
    local ui = h.mount(options)
    h.advance(200)
    ui:find({ role = "tab", name = "Shell Layout" }):click()
    h.advance(300)
    return ui
end

test("a profile card draws a strip on the edge a visible surface takes", function(h)
    local ui = mount(h, {
        settings = { ["@mesh/settings#test"] = { surface = { role = "layer", layer = "top", anchor = "left", visible_on_start = true } } },
    })
    h.expect(#ui:all({ class = "profile-choice" })).equals(1)
    h.expect(#ui:all({ class = "profile-preview-bar", hidden = true })).equals(1)
    local card = ui:find({ class = "profile-preview", hidden = true }).rect
    local bar = ui:find({ class = "profile-preview-bar-left", hidden = true }).rect
    h.expect(bar.height).above(bar.width)
    h.expect(bar.x - card.x).below(card.width / 4)
end)

test("a profile card names a pinned theme", function(h)
    h.expect(mount(h, { settings = { shell = { theme = { active = "@mesh/material" } } } }):text()).contains("Material theme")
end)

test("a profile that pins nothing says it uses the user's theme", function(h)
    h.expect(mount(h, {}):text()).contains("Uses your theme")
end)
