local test = require("mesh.test")

local function month(last)
    local days = {}
    for index = 1, 30 do
        days[index] = 0
    end
    for offset, value in last do
        days[30 - #last + offset] = value
    end
    return days
end

local function usage_json(today_total, apps, days)
    local daily = table.concat(days, ",")
    return '[{"bars":[],"total":' .. today_total .. ',"apps":' .. apps .. '},'
        .. '{"bars":[],"total":36000,"apps":[]},'
        .. '{"bars":[' .. daily .. '],"total":0,"apps":[]}]'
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

test("activity card grids four weeks of screen time", function(h)
    local ui = h.mount({ services = { ["mesh.insights"] = {
        available = true,
        usage = usage_json(5400, '[["firefox",3600],["kitty",1800]]', month({ 7200, 0, 1800, 5400 })),
    } } })
    h.advance(300)
    local text = ui:text()
    h.expect(text).contains("1 h 30 min")
    h.expect(text).contains("firefox · 1 h 0 min")
    h.expect(ui:all({ class = "activity-cell", hidden = true })).count(28)
    h.expect(ui:all({ class = "activity-level-4", hidden = true })).count(1)
    h.expect(ui:all({ class = "activity-level-3", hidden = true })).count(1)
    h.expect(ui:all({ class = "activity-level-1", hidden = true })).count(1)
    h.expect(ui:all({ class = "activity-level-0", hidden = true })).count(25)
    h.expect(ui:find({ class = "activity-grid" }).attrs["aria-label"]).equals(
        "Screen time: 1 h 30 min today, 10 h 0 min in 7 days, active on 3 of the last 28 days, busiest day 2 h 0 min")
    h.expect(ui:diagnostics()).count(0)
end)

test("activity card says when collection is off or has recorded nothing", function(h)
    local ui = h.mount({ services = { ["mesh.insights"] = { available = false } } })
    h.advance(300)
    h.expect(ui:text()).contains("Activity collection is off")
    h.expect(ui:all({ class = "activity-level-0", hidden = true })).count(28)
    h.expect(ui:find({ class = "activity-grid" }).attrs["aria-label"]).equals("Activity collection is off")

    h.service("mesh.insights", { available = true, usage = usage_json(0, "[]", month({})) })
    h.advance(100)
    h.expect(ui:text()).contains("No activity recorded yet")
    h.expect(ui:diagnostics()).count(0)
end)

test("market card plots the quote and describes it", function(h)
    local ui = h.mount({ services = { ["mesh.insights"] = {
        available = true,
        cards = '{"price":"$500","change":"-1.50%","values":[520,540,500]}',
    } } })
    h.advance(300)
    local text = ui:text()
    h.expect(text).contains("$500")
    h.expect(text).contains("-1.50% · 24 h")
    h.expect(text).contains("BTC/USD")
    local chart = ui:find({ class = "market-chart" })
    h.expect(chart.attrs["points"]).equals("0.0,50.0 50.0,4.0 100.0,96.0")
    h.expect(chart.attrs["aria-label"]).equals("Price over 24 hours: now $500, low 500, high 540, change -1.50%")
    h.expect(ui:find({ class = "market-down" }).visible).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("market card explains a missing quote source", function(h)
    local ui = h.mount({ services = { ["mesh.insights"] = { available = false } } })
    h.advance(300)
    h.expect(ui:text()).contains("No quote source is running. Turn on an insights provider in Settings.")
    h.expect(ui:query({ class = "market-chart" })).equals(nil)

    h.service("mesh.insights", { available = true, cards = '{"commits":[],"turns":3}' })
    h.advance(100)
    h.expect(ui:text()).contains("No quote received yet")
    h.expect(ui:query({ class = "market-chart" })).equals(nil)
    h.expect(ui:diagnostics()).count(0)
end)

test("cards read in Slovak", function(h)
    local ui = h.mount({
        settings = { shell = { i18n = { locale = "sk" } } },
        services = {
            ["mesh.system"] = SYSTEM,
            ["mesh.insights"] = { available = false },
        },
    })
    h.advance(300)
    local text = ui:text()
    h.expect(ui:find({ text = "Pamäť" }).visible).equals(true)
    h.expect(text).contains("Zber aktivity je vypnutý")
    h.expect(text).contains("TRH")
    h.expect(ui:find({ class = "usage-chart" }).attrs["aria-label"]).contains("História procesora")
end)
