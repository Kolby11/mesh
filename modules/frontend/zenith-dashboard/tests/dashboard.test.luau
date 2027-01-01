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
    h.expect(ui:surface_requests("hide")[1].surface).equals("@zenith/dashboard")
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

test("leaving the dashboard hides it soon, and returning keeps it", function(h)
    local ui = h.mount({})
    h.advance(600)
    ui:find({ class = "clock" }):hover()
    h.advance(50)
    ui:leave()
    h.advance(100)
    ui:find({ class = "clock" }):hover()
    h.advance(400)
    h.expect(ui:surface_requests("hide")).count(0)
    ui:leave()
    h.advance(250)
    h.expect(ui:surface_requests("hide")).count(1)
end)

test("a pointer that returns while the drawer slides out takes it back", function(h)
    local ui = h.mount({})
    h.advance(600)
    ui:find({ class = "clock" }):hover()
    ui:leave()
    h.advance(250)
    h.expect(ui:surface_requests("hide")).count(1)
    h.expect(ui:surface_requests("show")).count(0)
    ui:find({ class = "clock" }):hover()
    h.expect(ui:surface_requests("show")).count(1)
end)

test("leaving across the tab row waits for the hover bridge", function(h)
    local ui = h.mount({})
    h.advance(600)
    ui:find({ ref = "tabMedia" }):hover()
    h.advance(50)
    ui:leave()
    h.advance(250)
    h.expect(ui:surface_requests("hide")).count(0)
end)

local TABS = { "tabHome", "tabMedia", "tabPerformance" }

local function frame(ui)
    local rects = {}
    for _, query in { { class = "panel" }, { class = "close" }, { ref = "tabHome" }, { ref = "tabMedia" }, { ref = "tabPerformance" } } do
        local rect = ui:find(query).rect
        table.insert(rects, string.format("%d,%d %dx%d", rect.x, rect.y, rect.width, rect.height))
    end
    return table.concat(rects, " | ")
end

local function shown_page(ui)
    local pages = ui:all({ class = "page" })
    return #pages, pages[1].rect
end

test("each page sizes the panel to fit its content", function(h)
    local ui = h.mount({ services = services() })
    h.advance(700)
    local home_frame = frame(ui)
    local home_panel = ui:find({ class = "panel" }).rect
    local count, home_page = shown_page(ui)
    h.expect(count).equals(1)
    h.expect(home_panel.width).equals(992)

    ui:find({ ref = "tabMedia" }):click()
    h.advance(600)
    local media_panel = ui:find({ class = "panel" }).rect
    local media_count, media_page = shown_page(ui)
    h.expect(media_count).equals(1)
    h.expect(media_panel.width).equals(680)
    h.expect(media_page.height < home_page.height).truthy()

    ui:find({ ref = "tabPerformance" }):click()
    h.advance(600)
    local perf_panel = ui:find({ class = "panel" }).rect
    local perf_count, perf_page = shown_page(ui)
    h.expect(perf_count).equals(1)
    h.expect(perf_panel.width).equals(820)
    h.expect(perf_page.height < media_page.height).truthy()

    ui:find({ ref = "tabHome" }):click()
    h.advance(600)
    h.expect(frame(ui)).equals(home_frame)
    h.expect(ui:diagnostics()).count(0)
end)

test("the drawer fits a 1280 px wide output", function(h)
    local ui = h.mount({ services = services(), output = { width = 1280, height = 720 } })
    h.expect(ui:find({ class = "drawer" }).rect.width <= 1280).truthy()
end)

test("a long title or a missing player does not resize the media page", function(h)
    local ui = h.mount({ services = services() })
    ui:find({ ref = "tabMedia" }):click()
    h.advance(600)
    local before = frame(ui)
    local card = ui:find({ class = "now-playing" }).rect
    h.service("mesh.media", { title = string.rep("An endless title ", 20), artist = string.rep("Somebody ", 30), album = "" })
    h.expect(frame(ui)).equals(before)
    h.expect(ui:find({ class = "now-playing" }).rect.width).equals(card.width)
    h.service("mesh.media", { available = false })
    h.expect(frame(ui)).equals(before)
    h.expect(ui:find({ class = "now-playing" }).rect.width).equals(card.width)
end)

test("Tab moves across the tabs and Enter switches pages", function(h)
    local ui = h.mount({ services = services() })
    h.advance(700)
    local home = ui:find({ ref = "tabHome" })
    h.expect(home.role).equals("tab")
    h.expect(home.selected).truthy()
    home:focus()
    ui:press("Tab")
    h.expect(ui:find({ ref = "tabMedia" }).focused).truthy()
    ui:press("Enter")
    h.expect(ui:find({ ref = "tabMedia" }).selected).truthy()
    h.expect(ui:find({ ref = "tabHome" }).selected).falsy()
    h.expect(ui:text()).contains("mpv")
    ui:press("Tab")
    h.expect(ui:find({ ref = "tabPerformance" }).focused).truthy()
    ui:press("Enter")
    h.expect(ui:find({ ref = "tabPerformance" }).selected).truthy()
    h.expect(ui:text()).contains("51 °C")
    ui:press("Tab")
    h.advance(60)
    for _, ref in TABS do
        h.expect(ui:find({ ref = ref }).focused).falsy()
    end
    for _, ref in TABS do
        h.expect(ui:find({ ref = ref }).name ~= "").truthy()
    end
    h.expect(ui:accessibility_issues()).count(0)
end)

test("only a tab switch plays the page entrance", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:query({ class = "page-in" })).missing()
    ui:find({ ref = "tabMedia" }):click()
    h.expect(ui:find({ class = "page-in" }).text).contains("mpv")
    ui:hide()
    h.advance(600)
    ui:show()
    h.expect(ui:query({ class = "page-in" })).missing()
end)

test("the wallpaper button shows the picker the shell names, and only then", function(h)
    local ui = h.mount({ services = services() })
    h.expect(ui:all({ class = "wallpapers" })).count(0)
    ui = h.mount({ services = services(), props = { wallpaper_picker = "@wallpaper/honeycomb" } })
    h.advance(700)
    ui:find({ class = "wallpapers" }):tap()
    h.expect(ui:surface_requests("hide")).count(1)
    h.expect(ui:surface_requests("show")[1].surface).equals("@wallpaper/honeycomb")
end)
