local test = require("mesh.test")

local PROVIDER = "@mesh/pipewire-audio"

local function open(h, tab, settings)
    local ui = h.mount({ width = 1200, settings = settings, output = { width = 1320, height = 900 } })
    h.advance(200)
    ui:find({ role = "tab", name = tab }):click()
    h.advance(300)
    return ui
end

test("the diagnostics page shows an unavailable module with its reason and fix", function(h)
    local ui = open(h, "Diagnostics")
    h.expect(ui:text()).lacks("PipeWire did not answer wpctl")

    h.health(PROVIDER, {
        state = "unavailable",
        reason = "PipeWire did not answer wpctl",
        fix_suggestion = "Start PipeWire and WirePlumber",
    })
    h.advance(100)
    local text = ui:text()
    h.expect(text).contains("Module health")
    h.expect(text).contains("Pipewire audio")
    h.expect(text).contains("UNAVAILABLE")
    h.expect(text).contains("PipeWire did not answer wpctl")
    h.expect(text).contains("How to fix it")
    h.expect(text).contains("Start PipeWire and WirePlumber")
    h.expect(text).contains(PROVIDER)

    h.health(PROVIDER, {
        state = "degraded",
        reason = "No live PipeWire monitor",
        degraded_features = { "live-updates" },
    })
    h.advance(100)
    text = ui:text()
    h.expect(text).contains("LIMITED")
    h.expect(text).contains("No live PipeWire monitor")
    h.expect(text).contains("Not working: live-updates")
    h.expect(text).lacks("Start PipeWire and WirePlumber")
    h.expect(text).lacks("How to fix it")

    h.health(PROVIDER, { state = "healthy" })
    h.advance(100)
    h.expect(ui:text()).lacks("No live PipeWire monitor")
    h.expect(ui:diagnostics()).count(0)
end)

test("module health is labelled in Slovak", function(h)
    local ui = open(h, "Diagnostika", { shell = { i18n = { locale = "sk" } } })
    h.health(PROVIDER, {
        state = "unavailable",
        reason = "PipeWire did not answer wpctl",
        fix_suggestion = "Start PipeWire and WirePlumber",
    })
    h.advance(100)
    local text = ui:text()
    h.expect(text).contains("Stav modulov")
    h.expect(text).contains("NEDOSTUPNÝ")
    h.expect(text).contains("Ako to opraviť")
    h.expect(text).contains("PipeWire did not answer wpctl")
    h.expect(ui:diagnostics()).count(0)
end)
