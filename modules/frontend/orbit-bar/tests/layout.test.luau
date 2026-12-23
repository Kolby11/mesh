local test = require("mesh.test")

for _, width in { 640, 1024, 1366, 1920 } do
    test("workspace, player and status controls fit at " .. tostring(width), function(h)
        local ui = h.mount({
            width = width,
            output = { width = width, height = 720 },
            services = { ["mesh.notifications"] = { available = true, notifications = {} } },
        })
        h.advance(500)
        local strips = ui:all({ class = "strip" })
        local left, right = strips[1].rect, strips[2].rect
        local player = ui:find({ class = "island" }).rect
        h.expect(left.x >= 0 and right.x + right.width <= width).equals(true)
        h.expect(player.x >= 0 and player.x + player.width <= width).equals(true)
        if width <= 1180 then
            h.expect(player.y >= right.y + right.height).equals(true)
        else
            h.expect(player.x >= left.x + left.width).equals(true)
            h.expect(player.x + player.width <= right.x).equals(true)
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end
