local test = require("mesh.test")

local GIB = 1073741824

local function services()
    return {
        ["mesh.device"] = { hostname = "attic" },
        ["mesh.system"] = {
            cpu = 25,
            temperature = 51.4,
            memory_used = 8 * GIB,
            memory_total = 16 * GIB,
            disk_used = 100 * GIB,
            disk_total = 400 * GIB,
            uptime = 3 * 3600 + 5 * 60,
        },
        ["mesh.weather"] = { temperature = 21, unit = "C", location = "Bratislava", condition = "clear" },
        ["mesh.media"] = {
            title = "Blue Monday",
            artist = "New Order",
            album = "Power",
            player = "mpv",
            playback_state = "paused",
            position = 60,
            length = 240,
        },
    }
end

test("the home page shows the host, uptime, weather and track", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:text()).contains("attic").contains("Up 3 h 05 min").contains("21°C").contains("Bratislava")
    h.expect(ui:text()).contains("Blue Monday").contains("New Order")
    h.service("mesh.device", { hostname = "cellar" })
    h.service("mesh.system", { uptime = 2 * 86400 + 3600 })
    h.service("mesh.weather", { temperature = 4, location = "Oslo" })
    h.expect(ui:text()).contains("cellar").contains("Up 2 d 1 h").contains("4°C").contains("Oslo")
    h.expect(ui:diagnostics()).count(0)
end)

test("the calendar marks today", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:find({ class = "calendar-month" }).text).equals(os.date("%B %Y", h.now()))
    h.expect(ui:find({ class = "calendar-today" }).text).equals(tostring(tonumber(os.date("%d", h.now()))))
    h.expect(ui:all({ class = "calendar-head" })).count(7)
end)

test("missing services fall back to neutral wording", function(h)
    local ui = h.mount({ services = {
        ["mesh.device"] = { available = false },
        ["mesh.weather"] = { available = false },
        ["mesh.media"] = { available = false },
        ["mesh.system"] = { available = false },
    } })
    h.expect(ui:text()).contains("This computer").contains("Weather unavailable").contains("Nothing playing").lacks("Up ")
    h.expect(ui:find({ role = "button", name = "Play" }).disabled).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the performance page reports load with details", function(h)
    local ui = h.mount({ services = services() })
    ui:find({ ref = "tabPerformance" }):click()
    h.expect(ui:find({ ref = "tabPerformance" }).selected).truthy()
    h.expect(ui:text()).contains("25%").contains("51 °C").contains("8.0 of 16.0 GiB").contains("100.0 of 400.0 GiB")
    h.service("mesh.system", { cpu = 80, temperature = h.none })
    h.expect(ui:text()).contains("80%").lacks("51 °C")
end)

test("the media page shows progress and drives the player", function(h)
    local ui = h.mount({ services = services() })
    ui:find({ ref = "tabMedia" }):click()
    h.expect(ui:text()).contains("mpv").contains("Power").contains("1:00").contains("4:00")
    h.expect(tonumber(ui:find({ class = "progress" }).value)).equals(250)
    ui:find({ role = "button", name = "Play" }):click()
    ui:find({ role = "button", name = "Next track" }):click()
    ui:find({ role = "button", name = "Previous track" }):click()
    local calls = ui:calls("mesh.media")
    h.expect(calls).count(3)
    h.expect(calls[1].method).equals("play_pause")
    h.expect(calls[2].method).equals("next")
    h.expect(calls[3].method).equals("previous")
    h.service("mesh.media", { playback_state = "playing" })
    h.expect(ui:query({ role = "button", name = "Pause" })).exists()
end)

test("a playing track's position keeps moving", function(h)
    local ui = h.mount({ services = services() })
    ui:find({ ref = "tabMedia" }):click()
    h.service("mesh.media", { playback_state = "playing", updated_at = h.now() })
    h.advance(5000)
    h.expect(ui:text()).lacks("1:00")
end)

test("Close hides the dashboard", function(h)
    local ui = h.mount({ services = services() })
    ui:find({ role = "button", name = "Close dashboard" }):click()
    h.expect(ui:surface_requests("hide")[1].surface).equals("@mesh/zenith-dashboard")
end)

test("the dashboard reads in Slovak", function(h)
    local ui = h.mount({ services = services(), settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:text()).contains("Ut").lacks("Dashboard").lacks("Good ")
    h.expect(ui:diagnostics()).count(0)
end)

test("the calendar keeps its short labels in the selected weekday order", function(h)
    local ui = h.mount({
        services = services(),
        settings = { shell = { i18n = { locale = "sk", first_day = "saturday" } } },
    })
    local names = ui:all({ class = "calendar-head" })
    h.expect(names[1].text).equals("So")
    h.expect(names[2].text).equals("Ne")
    h.expect(names[3].text).equals("Po")
    h.expect(ui:diagnostics()).count(0)
end)
