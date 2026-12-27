local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = {
            available = true,
            active_workspace = 2,
            workspaces = { { id = 2, windows = 3 }, { id = 10, windows = 1 } },
            active_window = { class = "edit", title = "Résumé" },
        },
        ["mesh.audio"] = { available = true, percent = 64, muted = false },
        ["mesh.system"] = { available = true, cpu = 54 },
        ["mesh.power"] = { available = true, charging = false, level = 9 },
        ["mesh.network"] = { available = true, kind = "wifi", ssid = "Café", signal = 87 },
        ["mesh.notifications"] = { available = true, notifications = { { id = 42, summary = "Hello" } } },
    }
end

test("the tenth workspace uses the zero keycap while focusing workspace ten", function(h)
    local ui = h.mount({ services = services(), width = 1680 })
    h.expect(ui:find({ class = "st-ws-on" }).name).equals("Workspace 2")
    h.expect(ui:find({ class = "st-title" }).text).equals("» EDIT: Résumé")
    local last = ui:find({ role = "button", name = "Workspace 10" })
    h.expect(ui:all({ class = "st-ws-text", hidden = true })[10].attrs.content).equals("0")
    last:press("Enter")
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(10)
    h.expect(ui:diagnostics()).count(0)
end)

test("meter cells set the output level and follow mute state", function(h)
    local ui = h.mount({ services = services(), width = 1680 })
    h.expect(ui:all({ class = "st-cell-on" })).count(6)
    ui:find({ role = "button", name = "Set volume to 30%" }):tap()
    ui:find({ role = "button", name = "Mute" }):press("Enter")
    local calls = ui:calls("mesh.audio")
    h.expect(calls).count(2)
    h.expect(calls[1].method).equals("set_volume")
    h.expect(calls[1].args).equals({ device_id = "default", percent = 30 })
    h.expect(calls[2].method).equals("toggle_mute")
    h.service("mesh.audio", { muted = true })
    h.expect(ui:all({ class = "st-cell-on" })).count(0)
    h.expect(ui:find({ role = "button", name = "Unmute" }).pressed).equals(true)
    h.service("mesh.audio", { available = false })
    h.expect(ui:find({ class = "st-vol-label" }).disabled).equals(true)
    h.expect(ui:find({ class = "st-pct" }).text).equals("---%")
end)

test("Slovak status labels track charging, Wi-Fi and unread updates", function(h)
    local ui = h.mount({
        services = services(), width = 1680,
        settings = { shell = { i18n = { locale = "sk" } } },
    })
    h.expect(ui:find({ class = "st-alarm" }).name).equals("Batéria 9 %")
    h.expect(ui:find({ class = "st-message-count", hidden = true }).attrs.content).equals("MSG 01")
    h.expect(ui:query({ name = "Wi-Fi Café, 87 %" })).exists()
    h.expect(ui:find({ class = "st-link", hidden = true }).attrs.content).equals("NET ▂▄▆█ CAFÉ")
    h.service("mesh.network", { available = false })
    h.service("mesh.power", { charging = true })
    h.service("mesh.notifications", { notifications = {} })
    h.expect(ui:query({ class = "st-alarm" })).missing()
    h.expect(ui:query({ class = "st-msg-on" })).missing()
    h.expect(ui:query({ name = "Nabíja sa, 9 %" })).exists()
    h.expect(ui:find({ class = "st-net" }).name).equals("Offline")
    ui:find({ role = "button", name = "Otvoriť nastavenia" }):tap()
    h.expect(ui:surface_requests("toggle")[1].surface).equals("@mesh/settings")
end)

for _, width in ipairs({ 320, 390, 541, 768, 801, 961, 1221, 1521 }) do
    test("the clock and mute button remain on screen at " .. width .. " px", function(h)
        local ui = h.mount({ services = services(), width = width, scale = 1.25 })
        local clock = ui:find({ class = "st-clock" }).rect
        local mute = ui:find({ class = "st-vol-label" })
        h.expect(clock.x + clock.width).below(width + 1)
        h.expect(clock.width).above(40)
        h.expect(mute.rect.width).above(20)
        h.expect(mute.rect.x + mute.rect.width).below(clock.x)
        mute:tap()
        h.expect(ui:calls("mesh.audio")[1].method).equals("toggle_mute")
    end)
end

test("missing workspace or audio services leave the Settings action usable", function(h)
    local ui = h.mount({ width = 1280, services = {
        ["mesh.wm"] = { available = false },
        ["mesh.audio"] = { available = false },
    } })
    h.expect(ui:find({ role = "button", name = "Workspace 1" }).disabled).equals(true)
    h.expect(ui:find({ role = "button", name = "Set volume to 100%" }).disabled).equals(true)
    ui:find({ role = "button", name = "Open settings" }):press("Enter")
    h.expect(ui:surface_requests("toggle")[1].surface).equals("@mesh/settings")
    h.expect(ui:diagnostics()).count(0)
end)
