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
