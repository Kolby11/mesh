local test = require("mesh.test")

local function history(last)
    local days = {}
    for index = 1, 49 do
        days[index] = 0
    end
    for offset, value in last do
        days[49 - #last + offset] = value
    end
    return days
end

local function usage_json(today_total, apps)
    return '[{"bars":[],"total":' .. today_total .. ',"apps":' .. apps .. '},'
        .. '{"bars":[],"total":36000,"apps":[]},'
        .. '{"bars":[],"total":0,"apps":[]}]'
end

local function quote(fields)
    local value = {
        instrument = "BTC-USD",
        price = 49312.4,
        currency = "USD",
        change = -750,
        change_percent = -1.5,
        window_seconds = 86400,
        samples = { { time = 1798066800, value = 520 }, { time = 1798110000, value = 540 }, { time = 1798153200, value = 500 } },
        as_of = 1798153800,
        source = "Coinbase Exchange",
    }
    for name, field in fields or {} do
        value[name] = field
    end
    return value
end

local SYSTEM = {
    available = true,
    cpu = 42,
    cpu_history = { 10, 80, 30, 42 },
    memory_used = 4 * 1073741824,
    memory_total = 16 * 1073741824,
    disk_used = 60,
    disk_total = 100,
    net_rx = 2048,
    net_tx = 512,
}

test("narrow desktop keeps the three cards below the player", function(h)
    local ui = h.mount({ width = 800, output = { width = 800, height = 600 }, services = { ["mesh.system"] = SYSTEM } })
    h.advance(500)
    local market = ui:find({ class = "market-card" }).rect
    local activity = ui:find({ class = "activity-card" }).rect
    local usage = ui:find({ class = "usage-card" }).rect
    h.expect(market.y + market.height <= activity.y).equals(true)
    h.expect(activity.x + activity.width <= usage.x).equals(true)
    h.expect(usage.x + usage.width <= 800).equals(true)
    h.expect(usage.y + usage.height <= 600).equals(true)
    local chart = ui:find({ class = "usage-chart" }).rect
    h.expect(chart.height >= 8).equals(true)
    local caption = ui:find({ text = "Memory 25%" }).rect
    h.expect(caption.y + caption.height <= usage.y + usage.height).equals(true)
    h.expect(ui:query({ class = "inbox-card" })).equals(nil)
    h.expect(ui:diagnostics()).count(0)
end)

test("wide desktop adds notifications with quiet mode and the weather", function(h)
    local ui = h.mount({ width = 1920, services = {
        ["mesh.notifications"] = { available = true, dnd = false, notifications = {
            { id = 1, app_name = "Files", summary = "Copy complete" },
        } },
    } })
    h.advance(500)
    local usage = ui:find({ class = "usage-card" }).rect
    local inbox = ui:find({ class = "inbox-card" }).rect
    local weather = ui:find({ class = "weather-card" }).rect
    h.expect(usage.y + usage.height <= inbox.y).equals(true)
    h.expect(weather.y + weather.height <= 1080).equals(true)
    h.expect(ui:text()).contains("Copy complete")
    ui:find({ class = "inbox-dnd" }):tap()
    h.expect(ui:calls("mesh.notifications")[1].method).equals("set_dnd")
    h.service("mesh.notifications", { available = true, dnd = true, notifications = {} })
    h.advance(300)
    h.expect(ui:find({ class = "inbox-dnd-on" }).visible).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("usage card shows each resource and graphs the processor history", function(h)
    local ui = h.mount({ services = { ["mesh.system"] = SYSTEM } })
    h.advance(300)
    local text = ui:text()
    h.expect(text).contains("42%")
    h.expect(text).contains("Memory 25% · Disk 60%")
    h.expect(text).contains("↓ 2.0 KiB/s  ↑ 512 B/s")
    local chart = ui:find({ class = "usage-chart" })
    h.expect(chart.attrs["values"]).equals("[0.1,0.8,0.3,0.42]")
    h.expect(chart.attrs["aria-label"]).equals("Processor history: now 42%, peak 80%, average 41%")

    h.service("mesh.system", { cpu = 7, cpu_history = { 80, 30, 42, 7 } })
    h.advance(100)
    chart = ui:find({ class = "usage-chart" })
    h.expect(chart.attrs["values"]).equals("[0.8,0.3,0.42,0.07]")
    h.expect(chart.attrs["aria-label"]).contains("now 7%")
    h.expect(ui:diagnostics()).count(0)
end)

test("usage card waits without a system provider", function(h)
    local ui = h.mount({ services = { ["mesh.system"] = { available = false } } })
    h.advance(300)
    h.expect(ui:text()).contains("Measuring")
    h.expect(ui:find({ class = "usage-chart" }).attrs["aria-label"]).equals("Measuring")
    h.expect(ui:diagnostics()).count(0)
end)

test("activity card grids seven weeks of screen time", function(h)
    local ui = h.mount({ services = { ["mesh.insights"] = {
        available = true,
        usage = usage_json(5400, '[["firefox",3600],["kitty",1800]]'),
        history_day = "2026-12-25",
        daily_seconds = history({ 7200, 0, 1800, 5400 }),
    } } })
    h.advance(300)
    local text = ui:text()
    h.expect(text).contains("1 h 30 min")
    h.expect(text).contains("firefox · 1 h 0 min")
    h.expect(ui:all({ class = "activity-week", hidden = true })).count(7)
    h.expect(ui:all({ class = "activity-cell", hidden = true })).count(49)
    h.expect(ui:all({ class = "activity-level-4", hidden = true })).count(1)
    h.expect(ui:all({ class = "activity-level-3", hidden = true })).count(1)
    h.expect(ui:all({ class = "activity-level-1", hidden = true })).count(1)
    h.expect(ui:all({ class = "activity-level-0", hidden = true })).count(46)
    local cells = ui:all({ class = "activity-cell", hidden = true })
    h.expect(cells[49].classes).contains("activity-level-3")
    h.expect(cells[46].classes).contains("activity-level-4")
    h.expect(cells[1].rect.height >= 4).equals(true)
    h.expect(ui:find({ class = "activity-grid" }).attrs["aria-label"]).equals(
        "Screen time: 1 h 30 min today, 10 h 0 min in 7 days, active on 3 of the last 49 days, busiest day 2 h 0 min")
    h.expect(ui:diagnostics()).count(0)
end)

test("activity card places a shorter history in the newest cells", function(h)
    local ui = h.mount({ services = { ["mesh.insights"] = {
        available = true, usage = usage_json(60, "[]"), history_day = "2026-12-25", daily_seconds = { 600, 60 },
    } } })
    h.advance(300)
    local cells = ui:all({ class = "activity-cell", hidden = true })
    h.expect(cells).count(49)
    h.expect(cells[48].classes).contains("activity-level-4")
    h.expect(cells[49].classes).contains("activity-level-1")
    h.expect(cells[47].classes).contains("activity-level-0")
    h.expect(ui:diagnostics()).count(0)
end)

test("activity card says when collection is off or has recorded nothing", function(h)
    local ui = h.mount({ services = { ["mesh.insights"] = { available = false } } })
    h.advance(300)
    h.expect(ui:text()).contains("Activity collection is off")
    h.expect(ui:all({ class = "activity-level-0", hidden = true })).count(49)
    h.expect(ui:find({ class = "activity-grid" }).attrs["aria-label"]).equals("Activity collection is off")

    h.service("mesh.insights", { available = true, usage = usage_json(0, "[]"), daily_seconds = history({}) })
    h.advance(100)
    h.expect(ui:text()).contains("No activity recorded yet")
    h.expect(ui:diagnostics()).count(0)
end)

test("market card names the instrument and window of the quote it plots", function(h)
    local ui = h.mount({ services = { ["mesh.quotes"] = { available = true, status = "ready", quotes = { quote() }, updated_at = 1798153800 } } })
    h.advance(300)
    local text = ui:text()
    h.expect(text).contains("49,312 USD")
    h.expect(text).contains("−1.50% · 24 h")
    h.expect(text).contains("BTC-USD")
    h.expect(text).contains("MARKET")
    local chart = ui:find({ class = "market-chart" })
    h.expect(chart.attrs["points"]).equals("0.0,50.0 50.0,4.0 100.0,96.0")
    h.expect(chart.attrs["aria-label"]).equals("BTC-USD over 24 h: now 49,312 USD, low 500.00, high 540.00, change −1.50%")
    h.expect(ui:find({ class = "market-down" }).visible).equals(true)
    h.expect(ui:query({ class = "market-note" })).equals(nil)
    h.expect(ui:query({ class = "market-stale" })).equals(nil)

    h.service("mesh.quotes", { quotes = { quote({ name = "Bitcoin", price = 0.5, change_percent = 2, window_seconds = 7200 }) } })
    h.advance(100)
    text = ui:text()
    h.expect(text).contains("Bitcoin")
    h.expect(text).contains("0.500000 USD")
    h.expect(text).contains("+2.00% · 2 h")
    h.expect(ui:find({ class = "market-up" }).visible).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("market card shows only what an optional-field quote carries", function(h)
    local bare = { instrument = "ETH-EUR", price = 3000, currency = "EUR", as_of = 1798153800 }
    local ui = h.mount({ services = { ["mesh.quotes"] = { available = true, status = "ready", quotes = { bare } } } })
    h.advance(300)
    local text = ui:text()
    h.expect(text).contains("3,000 EUR")
    h.expect(text).contains("ETH-EUR")
    h.expect(ui:query({ class = "market-chart" })).equals(nil)
    h.expect(ui:query({ class = "market-up" })).equals(nil)
    h.expect(ui:query({ class = "market-down" })).equals(nil)
    h.expect(ui:diagnostics()).count(0)
end)

test("market card marks a stale quote and says when it is from", function(h)
    local ui = h.mount({ services = { ["mesh.quotes"] = {
        available = true, status = "stale", error = "offline", quotes = { quote() }, updated_at = 1798153800,
    } } })
    h.advance(300)
    local text = ui:text()
    h.expect(text).contains("49,312 USD")
    local note = ui:find({ class = "market-note" })
    h.expect(note.text).contains("Out of date · as of ")
    h.expect(ui:find({ class = "market-stale" }).visible).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("market card explains each state that has no quote", function(h)
    local ui = h.mount({ services = { ["mesh.quotes"] = { available = false } } })
    h.advance(300)
    h.expect(ui:text()).contains("No quote source is running")
    h.expect(ui:query({ class = "market-chart" })).equals(nil)
    h.expect(ui:query({ class = "market-pair" })).equals(nil)

    for status, message in {
        off = "Quotes are turned off",
        loading = "Waiting for the first quote",
        offline = "Offline, no quote yet",
        error = "The quote source sent no usable quote",
        ready = "No quote received yet",
    } do
        h.service("mesh.quotes", { available = true, status = status, quotes = {} })
        h.advance(100)
        h.expect(ui:text()).contains(message)
        h.expect(ui:query({ class = "market-chart" })).equals(nil)
    end
    h.expect(ui:diagnostics()).count(0)
end)

test("cards read in Slovak", function(h)
    local ui = h.mount({
        settings = { shell = { i18n = { locale = "sk" } } },
        services = {
            ["mesh.system"] = SYSTEM,
            ["mesh.insights"] = { available = false },
            ["mesh.quotes"] = { available = true, status = "stale", error = "timeout", quotes = { quote() } },
        },
    })
    h.advance(300)
    local text = ui:text()
    h.expect(ui:find({ text = "Pamäť" }).visible).equals(true)
    h.expect(text).contains("Zber aktivity je vypnutý")
    h.expect(text).contains("TRH")
    h.expect(text).contains("−1,50% · 24 h")
    h.expect(ui:find({ class = "market-note" }).text).contains("Neaktuálne · stav k ")
    h.expect(ui:find({ class = "market-chart" }).attrs["aria-label"]).contains("BTC-USD za 24 h: teraz")
    h.service("mesh.quotes", { status = "off", quotes = {} })
    h.advance(100)
    h.expect(ui:text()).contains("Kurzy sú vypnuté")
    h.expect(ui:find({ class = "usage-chart" }).attrs["aria-label"]).contains("História procesora")
end)

test("Do not disturb dims without a notification service", function(h)
    local ui = h.mount({ width = 1920 })
    h.advance(500)
    local idle = ui:find({ class = "inbox-dnd" })
    h.expect(idle.disabled).truthy()
    h.service("mesh.notifications", { available = true, dnd = false, notifications = {} })
    h.advance(100)
    local live = ui:find({ class = "inbox-dnd" })
    h.expect(live.disabled).falsy()
    h.expect(idle.opacity).below(live.opacity)
end)
