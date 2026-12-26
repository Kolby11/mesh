local test = require("mesh.test")

test("paper-margin mounts cleanly on both left and right edges", function(h)
    local left_ui = h.mount({
        output = { width = 1920, height = 1080 },
    })
    h.expect(left_ui:diagnostics()).count(0)

    local right_ui = h.mount({
        settings = {
            ["@mesh/paper-margin#test"] = { surface = { anchor = "right" } },
        },
        output = { width = 1920, height = 1080 },
    })
    h.expect(right_ui:diagnostics()).count(0)
end)

test("the margin and its nested launcher open into the output after mirroring", function(h)
    local ui = h.mount({
        settings = { ["@mesh/paper-margin#test"] = { surface = { anchor = "right" } } },
        output = { width = 1920, height = 1080 },
    })
    local drawer = ui:find({ class = "pm-popover", hidden = true })
    h.expect(drawer.attrs.anchor).equals("left")
    h.expect(drawer.attrs.gravity).equals("left")
    ui:find({ ref = "marginStrip" }):hover()
    h.advance(200)
    local launcher = ui:find({ class = "launcher-shell", hidden = true })
    h.expect(launcher.attrs.anchor).equals("left")
    h.expect(tonumber(launcher.attrs["offset-x"])).below(0)
end)
