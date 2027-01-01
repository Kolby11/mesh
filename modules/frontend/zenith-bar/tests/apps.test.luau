local test = require("mesh.test")

local function app(id, name)
    return { id = id, name = name, icon = "", running = false, pinned = false, windows = 0, focused = false }
end

local function services()
    return {
        ["mesh.wm"] = { active_workspace = 1, workspaces = { { id = 1, name = "", windows = 0 } } },
        ["mesh.network"] = { kind = "ethernet", connectivity = "full" },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.apps"] = { installed = { app("files", "Files"), app("terminal", "Terminal"), app("text", "Text Editor") } },
    }
end

local function mount(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    return ui
end

local function drawers(ui)
    local open = {}
    for _, popup in ui:popups() do
        if not popup.closing and popup.kind ~= "tooltip" then open[#open + 1] = popup end
    end
    return open
end

test("clicking the applications button toggles the bottom launcher surface", function(h)
    local ui = mount(h)
    ui:find({ ref = "zenithApps" }):click()
    h.advance(100)
    h.expect(ui:surface_requests("toggle")[1].surface).equals("@zenith/launcher")
    h.expect(ui:diagnostics()).count(0)
end)

test("hovering the switcher lists the desktops and choosing the active one closes it", function(h)
    local ui = mount(h)
    local control = ui:find({ ref = "zenithSwitcher" })
    h.expect(control.name).equals("Switch desktop")
    control:hover()
    h.advance(200)
    h.expect(drawers(ui)).count(1)
    local row = ui:find({ role = "menuitemradio" })
    h.expect(row.surface).exists()
    h.expect(row.checked).equals(true)
    row:click()
    h.advance(100)
    h.expect(drawers(ui)).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("the switcher drawer closes when the pointer leaves", function(h)
    local ui = mount(h)
    ui:find({ ref = "zenithSwitcher" }):hover()
    h.advance(200)
    h.expect(drawers(ui)).count(1)
    ui:leave()
    h.advance(250)
    h.expect(drawers(ui)).count(0)
end)

test("both controls read in Slovak", function(h)
    local ui = h.mount({ services = services(), settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:find({ ref = "zenithApps" }).name).equals("Aplikácie")
    h.expect(ui:find({ ref = "zenithSwitcher" }).name).equals("Prepnúť plochu")
end)
