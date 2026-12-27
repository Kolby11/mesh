local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = {
            active_workspace = 2,
            workspaces = { { id = 1, name = "", windows = 1 }, { id = 2, name = "", windows = 0 } },
        },
        ["mesh.network"] = { kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.audio"] = { percent = 40, muted = false },
        ["mesh.media"] = {
            title = "Blue Monday", artist = "New Order", player = "mpv",
            playback_state = "paused", position = 60, length = 240,
        },
        ["mesh.notifications"] = { notifications = {
            { id = 7, app_name = "Mail", summary = "Lunch at noon", body = "Bring the drawings" },
            { id = 8, app_name = "Chat", summary = "", body = "" },
        } },
    }
end

local function mount(h, part, options)
    options = options or {}
    options.services = options.services or services()
    options.props = { part = part }
    local ui = h.mount(options)
    h.advance(600)
    return ui
end

local function slovak()
    return { settings = { shell = { i18n = { locale = "sk" } } } }
end

-- The margin's doodles in order: network, volume, battery, notifications, settings.
local function doodles(ui)
    local list = {}
    for _, node in ui:all({ class = "gm-doodle" }) do
        list[#list + 1] = node.attrs["aria-label"]
    end
    return list
end

test("the page shows the time, the date and this month with today circled", function(h)
    local ui = mount(h, "page")
    local now = h.now()
    local day = tostring(tonumber(os.date("%d", now)))
    h.expect(ui:find({ class = "gk-clock-time" }).text).contains(os.date("%M", now))
    h.expect(ui:find({ class = "gk-clock-date" }).text)
        .contains(string.lower(os.date("%A", now))).contains(day).contains(string.lower(os.date("%B", now)))
    h.expect(ui:find({ class = "gk-card-calendar" }).attrs["aria-label"]).equals(os.date("%B %Y", now))
    h.expect(ui:all({ class = "gk-cal-weekday" })).count(7)
    h.expect(ui:all({ class = "gk-cal-weekday" })[1].text).equals("mo")
    h.expect(ui:find({ class = "gk-cal-strong" }).text).equals(day)
    h.expect(ui:diagnostics()).count(0)
end)

test("the page's clock moves with the minute", function(h)
    local ui = mount(h, "page")
    local before = ui:find({ class = "gk-clock-time" }).text
    h.advance(61000)
    h.expect(ui:find({ class = "gk-clock-time" }).text).differs(before)
end)

test("the record player shows the track and drives the player", function(h)
    local ui = mount(h, "page")
    h.expect(ui:text()).contains("Blue Monday").contains("New Order").contains("paused at…").contains("1:00 / 4:00")
    ui:find({ role = "button", name = "Play" }):click()
    ui:find({ role = "button", name = "Next track" }):click()
    ui:find({ role = "button", name = "Previous track" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.expect(calls[3].method).equals("previous")
    h.service("mesh.media", { playback_state = "playing", artist = "" })
    h.expect(ui:text()).contains("on the turntable…").contains("unknown artist")
    h.expect(ui:find({ role = "button", name = "Pause" }).pressed).truthy()
    h.expect(ui:all({ class = "gk-record-spinning", hidden = true })).count(1)
end)

test("the record's elapsed time runs while it plays", function(h)
    local ui = mount(h, "page")
    h.service("mesh.media", { playback_state = "playing", updated_at = h.now() })
    h.advance(5000)
    h.expect(ui:find({ class = "gk-record-time" }).text).contains("/ 4:00").lacks("1:00 /")
end)

test("the record player rests without a track", function(h)
    local ui = mount(h, "page")
    h.service("mesh.media", { title = "", artist = "", playback_state = "stopped", length = 0 })
    h.expect(ui:text()).contains("the needle's up").contains("nothing playing").lacks("Blue Monday")
    h.expect(ui:find({ class = "gk-record-time", hidden = true }).attrs.content or "").equals("")
    h.expect(ui:find({ role = "button", name = "Play" }).disabled).truthy()
    h.expect(ui:find({ role = "button", name = "Next track" }).disabled).truthy()
    h.service("mesh.media", { available = false })
    h.expect(ui:text()).contains("nothing playing")
    h.expect(ui:diagnostics()).count(0)
end)

test("the scribbles card lists notifications and ticks them off", function(h)
    local ui = mount(h, "page")
    h.expect(ui:text()).contains("lunch at noon").contains("Bring the drawings").contains("— mail").contains("chat")
    ui:find({ role = "button", name = "Tick off lunch at noon" }):click()
    ui:find({ role = "button", name = "erase all" }):click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(2)
    h.expect(calls[1].method).equals("dismiss")
    h.expect(calls[1].args.id).equals(7)
    h.expect(calls[2].method).equals("clear")
end)

test("the scribbles card writes accented letters in lower case too", function(h)
    local ui = mount(h, "page")
    h.service("mesh.notifications", { notifications = { { id = 3, app_name = "Čas", summary = "Čaj o Šiestej", body = "" } } })
    h.expect(ui:text()).contains("čaj o šiestej").contains("— čas")
end)

test("the scribbles card keeps the five newest and counts the rest", function(h)
    local ui = mount(h, "page")
    local list = {}
    for index = 1, 7 do
        list[index] = { id = index, app_name = "Mail", summary = "Letter" .. index, body = "" }
    end
    h.service("mesh.notifications", { notifications = list })
    h.expect(ui:all({ class = "gk-note" })).count(5)
    h.expect(ui:text()).contains("letter1").contains("letter5").lacks("letter6").contains("+2 more")
end)

test("an empty scribbles card says so and has nothing to erase", function(h)
    local ui = mount(h, "page")
    h.service("mesh.notifications", { notifications = {} })
    h.expect(ui:text()).contains("a blank page, for now")
    local blank = ui:find({ class = "gk-notes-empty-text" }).rect
    local study = ui:find({ class = "gk-study-note", hidden = true }).rect
    h.expect(blank.width >= 300 and blank.height >= 28).truthy()
    h.expect(study.width >= 400 and study.height >= 26).truthy()
    h.expect(ui:find({ role = "button", name = "erase all" }).disabled).truthy()
    h.service("mesh.notifications", { available = false })
    h.expect(ui:text()).contains("a blank page, for now")
    h.expect(ui:diagnostics()).count(0)
end)

test("the page's quiet link switches do not disturb", function(h)
    local ui = mount(h, "page")
    local quiet = ui:find({ role = "button", name = "shh…" })
    h.expect(quiet.pressed).falsy()
    quiet:click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls[1].method).equals("set_dnd")
    h.expect(calls[1].args.enabled).equals(true)
    h.service("mesh.notifications", { dnd = true })
    h.expect(ui:find({ role = "button", name = "quiet ✓" }).pressed).truthy()
end)

test("the page reads in Slovak", function(h)
    local ui = mount(h, "page", slovak())
    h.expect(ui:text()).contains("zastavené pri…").contains("čmáranice").contains("je približne")
    h.expect(ui:all({ class = "gk-cal-weekday" })[1].text).equals("po")
    h.expect(ui:find({ role = "button", name = "Ďalšia skladba" })).exists()
    h.expect(ui:find({ role = "button", name = "Odškrtnúť lunch at noon" })).exists()
    h.expect(ui:find({ class = "gk-clock-date" }).text).matches("^%S+, %d+%. %S+a$")
    h.expect(ui:diagnostics()).count(0)
end)

test("the margin's page numbers follow the window manager and focus on click", function(h)
    local ui = mount(h, "margin")
    local pages = ui:all({ class = "gm-page" })
    h.expect(pages).count(5)
    h.expect(pages[1].attrs["aria-label"]).equals("Page 1")
    h.expect(pages[2].pressed).truthy()
    h.service("mesh.wm", { active_workspace = 1 })
    pages = ui:all({ class = "gm-page" })
    h.expect(pages[1].pressed).truthy()
    h.expect(pages[2].pressed).falsy()
    pages[4]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(4)
    h.expect(ui:diagnostics()).count(0)
end)

test("the margin's doodles report the network, volume, battery and notifications", function(h)
    local ui = mount(h, "margin")
    h.expect(doodles(ui)).equals({
        "Attic, signal 55%. Open Settings", "Volume 40%. Click to mute, scroll to adjust", "Battery 64%",
        "2 notifications. Click for quiet mode", "Open Settings",
    })
    h.service("mesh.network", { kind = "ethernet" })
    h.service("mesh.audio", { muted = true })
    h.service("mesh.power", { charging = true, level = 70 })
    h.service("mesh.notifications", { dnd = true })
    h.expect(doodles(ui)).equals({
        "Wired connection. Open Settings", "Muted. Click to unmute", "Charging, 70%",
        "Quiet mode is on. Click to allow popups", "Open Settings",
    })
    h.expect(ui:all({ class = "gm-doodle" })[4].pressed).truthy()
end)

test("the margin says what is missing", function(h)
    local ui = mount(h, "margin")
    h.service("mesh.network", { kind = "none", connectivity = "none" })
    h.service("mesh.audio", { available = false })
    h.service("mesh.power", { level = 0, energy_full_watt_hours = 0 })
    h.expect(doodles(ui)).equals({
        "No network connection. Open Settings", "Audio unavailable", "No battery: running on mains power",
        "2 notifications. Click for quiet mode", "Open Settings",
    })
    h.expect(ui:diagnostics()).count(0)
end)

test("the margin's battery turns red when it runs low", function(h)
    local ui = mount(h, "margin")
    h.expect(ui:all({ class = "gm-low" })).count(0)
    h.service("mesh.power", { level = 9 })
    h.expect(ui:all({ class = "gm-low" })).count(1)
    h.service("mesh.power", { charging = true })
    h.expect(ui:all({ class = "gm-low" })).count(0)
end)

test("the margin's speaker mutes on click and follows the wheel", function(h)
    local ui = mount(h, "margin")
    ui:find({ ref = "volumeButton" }):click()
    ui:find({ ref = "volumeButton" }):wheel(1)
    ui:find({ ref = "volumeButton" }):wheel(-1)
    local calls = ui:calls("mesh.audio")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("toggle_mute")
    h.expect(calls[2].method).equals("volume_up")
    h.expect(calls[3].method).equals("volume_down")
end)

test("the margin's envelope switches do not disturb and the gear opens Settings", function(h)
    local ui = mount(h, "margin")
    local buttons = ui:all({ class = "gm-doodle" })
    buttons[4]:click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls[1].method).equals("set_dnd")
    h.expect(calls[1].args.enabled).equals(true)
    buttons[5]:click()
    buttons[1]:click()
    local shown = ui:surface_requests("show")
    h.expect(shown).count(2)
    h.expect(shown[1].surface).equals("@mesh/settings")
end)

test("the margin's clock moves with the minute", function(h)
    local ui = mount(h, "margin")
    local before = ui:find({ class = "gm-time-part" }).text
    h.expect(before).contains(os.date(":%M", h.now()))
    h.advance(61000)
    h.expect(ui:find({ class = "gm-time-part" }).text).differs(before)
end)

test("the margin reads in Slovak", function(h)
    local ui = mount(h, "margin", slovak())
    h.expect(ui:all({ class = "gm-page" })[1].attrs["aria-label"]).equals("Strana 1")
    h.expect(ui:text()).contains("strany").contains("appky")
    h.expect(doodles(ui)).equals({
        "Attic, signál 55 %. Otvoriť Nastavenia", "Hlasitosť 40 %. Kliknutím stlmíte, posúvaním upravíte", "Batéria 64 %",
        "Upozornenia: 2. Kliknutím zapnete ticho", "Otvoriť Nastavenia",
    })
    h.expect(ui:diagnostics()).count(0)
end)

test("the margin shows a day period only on a twelve-hour clock", function(h)
    local ui = mount(h, "margin", { settings = { shell = { i18n = { hour_cycle = "h12" } } } })
    local period = tonumber(os.date("%H", h.now())) < 12 and "AM" or "PM"
    h.expect(ui:find({ class = "gm-period" }).text).equals(period)
    ui = mount(h, "margin", { settings = { shell = { i18n = { hour_cycle = "h23" } } } })
    h.expect(ui:all({ class = "gm-period" })).count(0)
end)

test("the sketched month follows the first weekday and circles the local day", function(h)
    local ui = mount(h, "page", { settings = { shell = { i18n = { locale = "sk", first_day = "sunday" } } } })
    local labels = ui:all({ class = "gk-cal-weekday" })
    h.expect(labels[1].text).equals("ne")
    local current = os.date("*t", h.now())
    local today = ui:find({ class = "gk-cal-strong" })
    h.expect(today.text).equals(tostring(current.day))
    local column = labels[current.wday].rect
    h.expect(math.abs(today.rect.x + today.rect.width / 2 - column.x - column.width / 2)).below(3)
    h.expect(ui:diagnostics()).count(0)
end)
