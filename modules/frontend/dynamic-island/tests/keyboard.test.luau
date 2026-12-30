local test = require("mesh.test")

local function focused(ui)
    for _, element in ui:all({ hidden = true }) do
        if element.focused and element.focusable then return element end
    end
    return nil
end

local function tab_names(h, ui, count)
    local names = {}
    for index = 1, count do
        ui:press("Tab")
        h.advance(32)
        local element = focused(ui)
        names[index] = element and element.name or ""
    end
    return names
end

local function mount(h, services)
    local ui = h.mount({ width = 1366, output = { width = 1366, height = 768 }, services = services })
    h.advance(600)
    return ui
end

test("Tab visits only the visible controls of the compact island", function(h)
    local ui = mount(h, { ["mesh.idle"] = { available = true, inhibit_available = true, inhibited = false } })
    local names = tab_names(h, ui, 6)
    h.expect(names[1]).equals("Show all panels")
    h.expect(names[3]).equals("Workspaces")
    h.expect(names[4]).equals("Caffeine")
    h.expect(names[5]).equals("Offline")
    h.expect(names[6]).equals("Sound unavailable")
    for _, name in tab_names(h, ui, 8) do h.expect(name).differs("Clock").differs("Now playing: ") end
end)

test("Tab skips Caffeine when inhibition is unavailable", function(h)
    local ui = mount(h, { ["mesh.idle"] = { available = true, inhibit_available = false, inhibited = false } })
    local names = tab_names(h, ui, 5)
    h.expect(names[3]).equals("Workspaces")
    h.expect(names[4]).equals("Offline")
    h.expect(names[5]).equals("Sound unavailable")
    h.expect(ui:query({ name = "Caffeine" })).missing()
end)

test("the tab row takes the keyboard while it shows and Escape puts it away", function(h)
    local ui = mount(h)
    ui:find({ name = "Show all panels" }):press("Enter")
    h.advance(500)
    h.expect(focused(ui).name).equals("Home")
    h.expect(tab_names(h, ui, 2)).equals({ "Workspaces", "Media" })
    ui:press("Escape")
    h.advance(500)
    h.expect(ui:all({ class = "st-tabs-away", hidden = true })).count(1)
    h.expect(ui:all({ class = "is-nav" })).count(0)
end)

test("the focus goes straight into an open panel", function(h)
    local ui = mount(h)
    ui:find({ name = "Show all panels" }):press("Enter")
    h.advance(500)
    ui:find({ class = "st-tab", name = "Clock" }):press("Enter")
    h.advance(900)
    h.expect(focused(ui).name).equals("Back")
    h.expect(tab_names(h, ui, 3)).equals({ "Home", "Close the panel", "Timer" })
end)

test("the notifications face opens the list from the keyboard", function(h)
    local ui = mount(h, { ["mesh.notifications"] = { available = true, dnd = false, notifications = {} } })
    ui:find({ class = "island" }):wheel(1)
    -- Wheel turns closer than 260 ms of real time count as one.
    local from = os.clock()
    while os.clock() - from < 0.3 do end
    h.advance(700)
    ui:find({ class = "island" }):wheel(1)
    h.advance(700)
    local face = ui:find({ role = "button", name = "No notifications You're all caught up" })
    h.expect(face.focusable).equals(true)
    face:press("Enter")
    h.advance(900)
    h.expect(ui:all({ class = "nt-center" })).count(1)
end)
