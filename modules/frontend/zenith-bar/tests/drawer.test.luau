local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = { active_workspace = 1, workspaces = { { id = 1, name = "", windows = 0 } } },
        ["mesh.notifications"] = { notifications = {
            { id = 7, app_name = "Mail", summary = "Lunch at noon", body = "" },
        } },
        ["mesh.audio"] = { available = true, percent = 40, muted = false },
        ["mesh.audio-devices"] = {
            available = true,
            sinks = { { id = 1, name = "Speakers", default = true }, { id = 2, name = "Headphones" } },
            streams = { { id = 11, name = "Player", playback = true, output_id = 1, volume = 60, muted = false } },
        },
    }
end

local function open(h, ui, ref)
    h.advance(600)
    ui:find({ ref = ref }):hover()
    h.advance(700)
end

local function panel_height(ui)
    return ui:find({ class = "panel" }).rect.height
end

test("a drawer stays until its slide out has finished", function(h)
    local ui = h.mount({ services = services() })
    open(h, ui, "zenithClock")
    ui:leave()
    h.advance(100)
    h.expect(ui:popups()[1].closing).falsy()
    h.advance(200)
    h.expect(ui:popups()[1].closing).truthy()
    h.advance(500)
    h.expect(ui:popups()).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("a pointer that returns to a closing drawer takes it back", function(h)
    local ui = h.mount({ services = services() })
    open(h, ui, "zenithClock")
    ui:leave()
    h.advance(300)
    local popup = ui:popups()[1]
    h.expect(popup.closing).truthy()
    ui:hover(120, 120, popup.surface)
    h.advance(700)
    h.expect(ui:popups()[1].closing).falsy()
    h.expect(ui:find({ class = "month-text" }).visible).truthy()
end)

test("touching a drawer that another replaced does not bring it back", function(h)
    local ui = h.mount({ services = services() })
    open(h, ui, "zenithClock")
    local leaving = ui:popups()[1].surface
    ui:find({ ref = "zenithInbox" }):hover()
    h.advance(150)
    h.expect(ui:popups()).count(2)
    ui:hover(120, 120, leaving)
    h.advance(700)
    h.expect(ui:popups()).count(1)
    h.expect(ui:query({ class = "month-text" })).missing()
end)

test("the calendar keeps its height from month to month", function(h)
    local ui = h.mount({ services = services() })
    open(h, ui, "zenithClock")
    local height = panel_height(ui)
    for _ = 1, 12 do
        ui:find({ role = "button", name = "Next month" }):click()
        h.advance(16)
        h.expect(ui:all({ class = "cell" })).count(49)
        h.expect(panel_height(ui)).equals(height)
    end
end)

test("the notifications stay listed while their drawer slides out", function(h)
    local ui = h.mount({ services = services() })
    open(h, ui, "zenithInbox")
    h.expect(ui:text()).contains("Lunch at noon")
    ui:leave()
    h.advance(300)
    h.expect(ui:popups()[1].closing).truthy()
    h.expect(ui:text()).contains("Lunch at noon")
    h.advance(600)
    h.expect(ui:popups()).count(0)
end)

test("the mixer opens and closes inside the levels drawer", function(h)
    local ui = h.mount({ services = services() })
    open(h, ui, "zenithLevels")
    local height = panel_height(ui)
    local more = ui:find({ role = "button", name = "Apps and outputs" })
    h.expect(more.attrs["aria-expanded"]).equals("false")
    more:click()
    h.advance(16)
    h.expect(ui:text()).contains("Player").contains("Headphones")
    local grown = panel_height(ui)
    h.expect(grown).above(height)
    h.advance(600)
    h.expect(panel_height(ui)).equals(grown)
    ui:find({ role = "button", name = "Apps and outputs" }):click()
    h.advance(16)
    h.expect(panel_height(ui)).equals(height)
    h.expect(ui:diagnostics()).count(0)
end)

test("the drawers mirror for a bar on the right edge", function(h)
    local ui = h.mount({ services = services(), settings = { ["@zenith/bar#test"] = { surface = { anchor = "right" } } } })
    open(h, ui, "zenithPower")
    h.expect(ui:find({ class = "drawer" }).classes).contains("rail-right")
    local panel = ui:find({ class = "panel" }).rect
    local shell = ui:find({ class = "shell" }).rect
    h.expect(panel.x + panel.width).equals(shell.x + shell.width)
    h.expect(ui:popups()).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

test("reduced motion closes a drawer without a slide", function(h)
    local ui = h.mount({ services = services(), settings = { shell = { motion = { reduced = true } } } })
    open(h, ui, "zenithClock")
    ui:leave()
    h.advance(250)
    h.expect(ui:popups()).count(0)
end)

test("a drawer pressed before the bar closed it still closes promptly next time", function(h)
    local ui = h.mount({ services = services() })
    open(h, ui, "zenithClock")
    ui:find({ role = "button", name = "Next month" }):tap()
    ui:find({ ref = "zenithClock" }):hover()
    ui:leave()
    h.advance(300)
    local popup = ui:popups()[1]
    h.expect(popup.closing).truthy()
    ui:hover(120, 120, popup.surface)
    h.advance(700)
    h.expect(ui:popups()[1].closing).falsy()
    ui:leave(popup.surface)
    h.advance(300)
    h.expect(ui:popups()[1].closing).truthy()
end)

test("the clock and links drawers center vertically on their icon", function(h)
    local ui = h.mount({ services = services() })
    for _, ref in { "zenithClock", "zenithLinks" } do
        open(h, ui, ref)
        local shell = ui:find({ class = "shell" })
        h.expect(shell.attrs.anchor).equals("right")
        h.expect(shell.attrs.gravity).equals("right")
        h.expect(shell.attrs["offset-y"]).equals("0")
    end
end)
