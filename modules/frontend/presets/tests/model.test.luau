local test = require("mesh.test")
local presets = require("@mesh/presets/model")

test("preset names preserve acronyms and support renamed profiles", function(h)
    h.expect(presets.name("windows-xp")).equals("Windows XP")
    h.expect(presets.name("custom_crt-kit")).equals("Custom CRT Kit")
    h.expect(presets.summary({ composition = "@sample/drawing-board", theme_label = "Porcelain" })).equals("Drawing Board · Porcelain")
    h.expect(presets.summary(nil)).equals("")
end)

test("only placed panels and docks contribute to a preset preview", function(h)
    local marks = presets.edges({ roots = {
        { role = "dock", anchor = "left", designed_anchor = "right" },
        { role = "dock", anchor = "left" },
        { role = "panel", anchor = "left" },
        { role = "panel", anchor = "bottom", active = false },
        { role = "panel", anchor = "outside" },
        { role = "dashboard", anchor = "top" },
        { role = "wallpaper", anchor = "right" },
        { role = "panel" },
    } })
    h.expect(marks).equals({
        { id = "dock-left", role = "dock", edge = "left" },
        { id = "panel-left", role = "panel", edge = "left" },
    })
    h.expect(presets.edges(nil)).count(0)
end)
