local test = require("mesh.test")

local GIB = 1073741824

test("memory figures use the locale's decimal separator on the shelf and in the panel", function(h)
    local ui = h.mount({
        settings = { shell = { i18n = { locale = "sk" } } },
        services = {
            ["mesh.system"] = {
                available = true, cpu = 12, cpu_history = {}, memory_used = 12.5 * GIB, memory_total = 32 * GIB,
                disk_used = 0, disk_total = 0, net_rx = 0, net_tx = 0, uptime = 1,
            },
        },
    })
    h.advance(1000)
    h.expect(ui:text()).contains("RAM  12,5/32G")
    ui:find({ ref = "prismControls" }):tap()
    h.expect(ui:all({ class = "amount" })[2].text).equals("12,5/32G")
end)
