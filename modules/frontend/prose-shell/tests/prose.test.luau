local test = require("mesh.test")

local function app(id, name, running)
    return { id = id, name = name, icon = "", pinned = false, running = running == true, focused = false, windows = 0 }
end

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.media"] = {
            title = "Blue Monday", artist = "New Order", player = "mpv",
            playback_state = "playing", position = 60, length = 240,
        },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50, time_remaining_minutes = 125 },
        ["mesh.power-profile"] = { profile = "balanced", profiles = { "power-saver", "balanced", "performance" } },
        ["mesh.weather"] = { temperature = 21, feels_like = 19, unit = "C", location = "Bratislava", condition = "clear" },
        ["mesh.notifications"] = { notifications = {}, dnd = false },
        ["mesh.apps"] = {
            apps = { app("terminal", "Terminal", true) },
            installed = { app("files", "Files"), app("firefox", "Firefox"), app("terminal", "Terminal", true) },
        },
        ["mesh.session"] = {},
    }
end

local function mount(h, options)
    options = options or {}
    options.services = options.services or services()
    options.width = 1920
    local ui = h.mount(options)
    h.advance(1000)
    return ui
end

local function prose(ui)
    return table.concat(ui:text(), " ")
end

local function open_note(h, ui, name)
    ui:find({ ref = name }):tap()
    h.advance(200)
end

-- The links of an open note read as words, so several can share a class.
local function link(h, ui, text)
    for _, node in ui:all({ class = "prose-link" }) do
        if node.name == text then return node end
    end
    h.expect(text).equals("a link in the open note")
end

test("the paragraph tells the state of the desktop", function(h)
    local ui = mount(h)
    h.expect(prose(ui)).contains("21° and clear").contains("Bratislava").contains("workspace two")
        .contains("Blue Monday").contains("Terminal").contains("40%").contains("Attic").contains("64%")
        .contains("about 2 hours").contains("no new messages")
    h.expect(ui:diagnostics()).count(0)
end)

test("the paragraph follows its services", function(h)
    local ui = mount(h)
    h.service("mesh.wm", { active_workspace = 1 })
    h.service("mesh.audio", { muted = true })
    h.service("mesh.network", { kind = "none" })
    h.service("mesh.power", { charging = true, level = 70 })
    h.service("mesh.weather", { available = false })
    h.service("mesh.apps", { apps = {} })
    h.expect(prose(ui)).contains("workspace one").contains("muted").contains("offline").contains("70%").contains("charging")
        .lacks("Bratislava").lacks("Terminal")
end)

test("the track phrase plays and pauses, and popups are switched in place", function(h)
    local ui = mount(h)
    ui:find({ ref = "prose_track" }):click()
    h.expect(ui:calls("mesh.media")[1].method).equals("play_pause")
    ui:find({ ref = "prose_hushed" }):click()
    h.expect(ui:calls("mesh.notifications")[1].method).equals("set_dnd")
    h.expect(ui:find({ ref = "prose_hushed" }).pressed).truthy()
end)

test("the power note asks before it acts", function(h)
    local ui = mount(h)
    open_note(h, ui, "prose_battery")
    h.expect(prose(ui)).contains("64% remains").contains("balanced")
    link(h, ui, "performance"):tap()
    h.expect(ui:calls("mesh.power-profile")[1].method).equals("set_profile")
    link(h, ui, "restart"):tap()
    h.expect(ui:calls("mesh.session")).count(0)
    link(h, ui, "Yes"):tap()
    h.expect(ui:calls("mesh.session")).count(1)
    h.expect(ui:calls("mesh.session")[1].method).equals("reboot")
end)

test("the sound note sets a level", function(h)
    local ui = mount(h)
    open_note(h, ui, "prose_volume")
    link(h, ui, "loud"):tap()
    local calls = ui:calls("mesh.audio")
    h.expect(calls[1].method).equals("set_volume")
    h.expect(calls[1].args.percent).equals(80)
end)

test("the launcher suggests applications and Enter opens the best match", function(h)
    local ui = mount(h)
    ui:find({ ref = "prose_open" }):click()
    h.advance(100)
    h.expect(prose(ui)).contains("for instance").contains("Files").contains("Firefox")
    ui:find({ ref = "prose_ask" }):type("fire")
    h.advance(300)
    h.expect(prose(ui)).contains("Firefox").lacks("Files")
    ui:find({ ref = "prose_ask" }):press("Enter")
    h.expect(ui:calls("mesh.apps")[1].method).equals("activate")
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("firefox")
end)

test("the arrow keys pick a suggestion and an unknown name says so", function(h)
    local ui = mount(h)
    ui:find({ ref = "prose_open" }):click()
    h.advance(100)
    ui:find({ ref = "prose_ask" }):type("nothing")
    h.advance(300)
    h.expect(prose(ui)).contains("nothing by that name")
    ui:find({ ref = "prose_ask" }):press("Escape")
    ui:find({ ref = "prose_open" }):click()
    h.advance(100)
    ui:find({ ref = "prose_ask" }):press("ArrowDown")
    ui:find({ ref = "prose_ask" }):press("ArrowDown")
    ui:find({ ref = "prose_ask" }):press("Enter")
    h.expect(ui:calls("mesh.apps")[1].args.id).equals("firefox")
end)

test("the notification note lists and dismisses", function(h)
    local ui = mount(h)
    h.service("mesh.notifications", { notifications = {
        { id = 7, app_name = "Mail", summary = "Lunch", body = "At noon", time = h.now() },
    } })
    h.expect(prose(ui)).contains("one new notification")
    open_note(h, ui, "prose_notes")
    h.expect(prose(ui)).contains("Mail:").contains("Lunch")
    link(h, ui, "Dismiss"):tap()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls[1].method).equals("dismiss")
    h.expect(calls[1].args.id).equals(7)
end)

test("the notification note keeps the newest when there are more than five", function(h)
    local ui = mount(h)
    local list = {}
    for index = 1, 7 do
        list[index] = { id = index, app_name = "Mail", summary = "Letter" .. index, body = "", time = h.now() - index }
    end
    h.service("mesh.notifications", { notifications = list })
    open_note(h, ui, "prose_notes")
    h.expect(prose(ui)).contains("Letter1.").contains("Letter5.").lacks("Letter6.").lacks("Letter7.")
end)

test("the paragraph reads in Slovak", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(prose(ui)).contains("Blue Monday").contains("Attic").lacks("workspace").lacks("battery")
    h.expect(ui:diagnostics()).count(0)
end)

test("the weekday in the calendar note follows the locale preference and preserves weekends", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { first_day = "saturday" } } } })
    open_note(h, ui, "prose_day")
    local names = ui:all({ class = "prose-cal-wd" })
    h.expect(names[1].text).equals("Sa")
    h.expect(names[2].text).equals("Su")
    h.expect(names[1].classes).contains("prose-cal-weekend")
    h.expect(names[3].classes).lacks("prose-cal-weekend")
    h.expect(ui:find({ class = "prose-cal-today" }).text).equals(tostring(os.date("*t", h.now()).day))
    h.expect(ui:diagnostics()).count(0)
end)
