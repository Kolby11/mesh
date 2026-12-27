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

-- The side ruler's readings in order: network, volume, battery, notifications, settings.
local function readings(ui)
    local list = {}
    for _, node in ui:all({ class = "dl-reading" }) do
        list[#list + 1] = node.attrs["aria-label"]
    end
    return list
end

test("the T-square shows the track and drives the player", function(h)
    local ui = mount(h, "mat")
    h.expect(ui:text()).contains("PAUSED · NEW ORDER").contains("Blue Monday").contains("1:00 / 4:00")
    ui:find({ role = "button", name = "Play" }):click()
    ui:find({ role = "button", name = "Next track" }):click()
    ui:find({ role = "button", name = "Previous track" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.expect(calls[3].method).equals("previous")
    h.service("mesh.media", { playback_state = "playing", artist = "" })
    h.expect(ui:text()).contains("NOW PLAYING · UNKNOWN ARTIST")
    h.expect(ui:find({ role = "button", name = "Pause" }).pressed).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the T-square's elapsed time runs while the track plays", function(h)
    local ui = mount(h, "mat")
    h.service("mesh.media", { playback_state = "playing", updated_at = h.now() })
    h.advance(5000)
    h.expect(ui:find({ class = "db-blade-time" }).text).contains("/ 4:00").lacks("1:00 /")
end)

test("the T-square rests without a track", function(h)
    local ui = mount(h, "mat")
    h.service("mesh.media", { title = "", artist = "", playback_state = "stopped", length = 0 })
    h.expect(ui:text()).contains("NO PLAYER RUNNING").contains("Nothing on the board").lacks("Blue Monday").lacks("/ 4:00")
    h.expect(ui:find({ role = "button", name = "Play" }).disabled).truthy()
    h.expect(ui:find({ role = "button", name = "Next track" }).disabled).truthy()
    h.service("mesh.media", { available = false })
    h.expect(ui:text()).contains("Nothing on the board")
    h.expect(ui:diagnostics()).count(0)
end)

test("the pinned card lists notifications and dismisses them", function(h)
    local ui = mount(h, "mat")
    h.expect(ui:text()).contains("Lunch at noon").contains("Bring the drawings").contains("MAIL").contains("Chat")
    ui:all({ role = "button", name = "Dismiss this notification" })[1]:click()
    ui:find({ role = "button", name = "clear" }):click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(2)
    h.expect(calls[1].method).equals("dismiss")
    h.expect(calls[1].args.id).equals(7)
    h.expect(calls[2].method).equals("clear")
end)

test("the pinned card keeps the four newest notifications", function(h)
    local ui = mount(h, "mat")
    local list = {}
    for index = 1, 6 do
        list[index] = { id = index, app_name = "Mail", summary = "Letter" .. index, body = "" }
    end
    h.service("mesh.notifications", { notifications = list })
    h.expect(ui:all({ class = "db-memo" })).count(4)
    h.expect(ui:text()).contains("Letter1").contains("Letter4").lacks("Letter5")
end)

test("an empty pinned card says so and has nothing to clear", function(h)
    local ui = mount(h, "mat")
    h.service("mesh.notifications", { notifications = {} })
    h.expect(ui:text()).contains("No notifications pinned.")
    h.expect(ui:find({ role = "button", name = "clear" }).disabled).truthy()
    h.service("mesh.notifications", { available = false })
    h.expect(ui:text()).contains("No notifications pinned.")
    h.expect(ui:diagnostics()).count(0)
end)

test("the full-height mat accepts a note on Enter and lets the user remove it", function(h)
    local ui = mount(h, "mat")
    local mat = ui:find({ class = "db-mat" }).rect
    local field = ui:find({ role = "text-input", name = "Jot a note and press Enter…" })
    h.expect(mat.height).equals(1080)
    h.expect(field.rect.y + field.rect.height <= mat.y + mat.height).truthy()
    h.expect(ui:query({ class = "db-jot" })).missing()
    field:tap()
    h.expect(ui:find({ ref = "dbJot" }).focused).truthy()
    ui:type("  Check alignment  ")
    ui:press("Enter")
    h.advance(100)
    h.expect(ui:find({ class = "db-jot-text" }).text).equals("Check alignment")
    ui:find({ role = "button", name = "Remove this note" }):tap()
    h.advance(100)
    h.expect(ui:query({ class = "db-jot" })).missing()
    h.expect(ui:diagnostics()).count(0)
end)

test("the mat reads in Slovak", function(h)
    local ui = mount(h, "mat", slovak())
    h.expect(ui:text()).contains("POZASTAVENÉ · NEW ORDER").contains("POZNÁMKY").contains("MOJE POZNÁMKY")
    h.expect(ui:find({ role = "button", name = "Ďalšia skladba" })).exists()
    h.expect(ui:find({ role = "button", name = "vymazať" })).exists()
    h.expect(ui:find({ role = "text-input", name = "Napíš poznámku a stlač Enter…" })).exists()
    h.expect(ui:diagnostics()).count(0)
end)

test("the day ruler tells the time and the date", function(h)
    local ui = mount(h, "ruler-top")
    local now = h.now()
    local day = ui:find({ class = "dt-day" })
    h.expect(day.name).contains(os.date(":%M", now)).contains(os.date("%B", now)).contains(os.date("%Y", now))
    h.service("mesh.audio", { percent = 64 })
    h.expect(ui:find({ class = "dt-day" }).name).equals(day.name)
    h.advance(61000)
    h.expect(ui:find({ class = "dt-day" }).name).differs(day.name)
    h.expect(ui:diagnostics()).count(0)
end)

test("the ruler's corner is the tools drawer button", function(h)
    local ui = mount(h, "ruler-top")
    ui:find({ role = "button", name = "Open the drafting tools drawer" }):click()
    h.expect(ui:diagnostics()).count(0)
end)

test("the day ruler reads in Slovak", function(h)
    local ui = h.mount({ props = { part = "ruler-top" }, settings = { shell = { i18n = { locale = "sk" } } } })
    h.advance(600)
    h.expect(ui:find({ role = "button", name = "Otvoriť zásuvku s rysovacími nástrojmi" })).exists()
    h.expect(ui:find({ class = "dt-day" }).name).lacks(os.date("%B", h.now())).contains(os.date("%Y", h.now()))
    h.expect(ui:diagnostics()).count(0)
end)

test("the side ruler's stops follow the window manager and focus on click", function(h)
    local ui = mount(h, "ruler-left")
    local stops = ui:all({ class = "dl-stop" })
    h.expect(stops).count(5)
    h.expect(stops[1].attrs["aria-label"]).equals("Sheet 1")
    h.expect(stops[2].pressed).truthy()
    h.service("mesh.wm", { active_workspace = 1 })
    stops = ui:all({ class = "dl-stop" })
    h.expect(stops[1].pressed).truthy()
    h.expect(stops[2].pressed).falsy()
    stops[4]:click()
    local calls = ui:calls("mesh.wm")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("focus_workspace")
    h.expect(calls[1].args.id).equals(4)
    h.expect(ui:diagnostics()).count(0)
end)

test("the side ruler's readings report the network, volume, battery and notifications", function(h)
    local ui = mount(h, "ruler-left")
    h.expect(ui:text()).contains("55%").contains("40%").contains("64%").contains("2")
    h.expect(readings(ui)).equals({
        "Attic, signal 55%. Open Settings", "Volume 40%. Click to mute, scroll to adjust", "Battery 64%",
        "2 notifications. Click to hold popups", "Open Settings",
    })
    h.service("mesh.network", { kind = "ethernet" })
    h.service("mesh.audio", { muted = true })
    h.service("mesh.power", { charging = true, level = 70 })
    h.service("mesh.notifications", { dnd = true })
    h.expect(ui:text()).contains("wire").contains("mute").contains("70%").contains("held")
    h.expect(readings(ui)).equals({
        "Wired connection. Open Settings", "Muted. Click to unmute", "Charging, 70%",
        "Popups are held. Click to release", "Open Settings",
    })
    h.expect(ui:all({ class = "dl-reading" })[4].pressed).truthy()
end)

test("the side ruler says what is missing", function(h)
    local ui = mount(h, "ruler-left")
    h.service("mesh.network", { kind = "none", connectivity = "none" })
    h.service("mesh.audio", { available = false })
    h.service("mesh.power", { level = 0, energy_full_watt_hours = 0 })
    h.expect(ui:text()).contains("off").contains("—").contains("AC")
    h.expect(readings(ui)).equals({
        "No network connection. Open Settings", "Audio unavailable", "No battery: running on mains power",
        "2 notifications. Click to hold popups", "Open Settings",
    })
    h.expect(ui:diagnostics()).count(0)
end)

test("the side ruler flags a low battery", function(h)
    local ui = mount(h, "ruler-left")
    h.expect(ui:all({ class = "dl-alert" })).count(0)
    h.service("mesh.power", { level = 9 })
    h.expect(ui:all({ class = "dl-alert", hidden = true })).count(2)
    h.service("mesh.power", { charging = true })
    h.expect(ui:all({ class = "dl-alert" })).count(0)
end)

test("the side ruler's speaker mutes on click and follows the wheel", function(h)
    local ui = mount(h, "ruler-left")
    ui:find({ ref = "volumeButton" }):click()
    ui:find({ ref = "volumeButton" }):wheel(1)
    ui:find({ ref = "volumeButton" }):wheel(-1)
    local calls = ui:calls("mesh.audio")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("toggle_mute")
    h.expect(calls[2].method).equals("volume_up")
    h.expect(calls[3].method).equals("volume_down")
end)

test("the side ruler's pin holds popups and SETUP opens Settings", function(h)
    local ui = mount(h, "ruler-left")
    local buttons = ui:all({ class = "dl-reading" })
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

test("the side ruler reads in Slovak", function(h)
    local ui = mount(h, "ruler-left", slovak())
    h.expect(ui:all({ class = "dl-stop" })[1].attrs["aria-label"]).equals("List 1")
    h.expect(ui:text()).contains("LISTY").contains("APKY").contains("NAST.")
    h.expect(readings(ui)).equals({
        "Attic, signál 55 %. Otvoriť Nastavenia", "Hlasitosť 40 %. Kliknutím stlmíte, posúvaním upravíte", "Batéria 64 %",
        "2 upozornení. Kliknutím pozdržíte", "Otvoriť Nastavenia",
    })
    h.expect(ui:text()).contains("55\u{A0}%").contains("40\u{A0}%").contains("64\u{A0}%")
    h.expect(ui:diagnostics()).count(0)
end)

test("notes written and removed within one second stay apart", function(h)
    local ui = mount(h, "mat", { width = 1920, output = { width = 1920, height = 1080 } })
    local function jot(text)
        local field = ui:find({ ref = "dbJot" })
        field:type(text)
        field:press("Enter")
        h.advance(1)
    end
    local function remove(index)
        ui:all({ role = "button", name = "Remove this note" })[index]:click()
    end
    jot("alpha")
    jot("beta")
    remove(2)
    jot("gamma")
    h.expect(ui:all({ class = "db-jot" })).count(2)
    remove(1)
    h.expect(ui:all({ class = "db-jot" })).count(1)
    h.expect(ui:text()).contains("beta").lacks("gamma")
end)
