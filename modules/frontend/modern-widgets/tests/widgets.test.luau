local test = require("mesh.test")

local function quote(fields)
    local value = {
        instrument = "BTC-USD", price = 500, currency = "USD", change = 5, change_percent = 1, window_seconds = 86400,
        samples = { { time = 1798066800, value = 5 }, { time = 1798110000, value = 8 }, { time = 1798153200, value = 2 } },
        as_of = 1798153800,
    }
    for name, field in fields or {} do
        value[name] = field
    end
    return value
end

local function mount(h, services, settings)
    local ui = h.mount({ width = 1920, output = { width = 1920, height = 1080 }, theme = "@modern/ink", services = services, settings = settings })
    h.advance(300)
    return ui
end

test("Commit chart and replies come from typed insights", function(h)
    local ui = mount(h, { ["mesh.insights"] = { available = true, responses = 24, history_day = "2026-12-25", commits = { 1, 2 } } })
    h.expect(ui:diagnostics()).count(0)
    local squares = ui:all({ class = "square" })
    h.expect(squares).count(49)
    h.expect(squares[49].attrs["title"]).equals("25 Dec · 2 commits")
    h.expect(squares[48].attrs["title"]).equals("24 Dec · 1 commits")
    h.expect(squares[1].attrs["title"]).equals("07 Nov · 0 commits")
    h.expect(ui:find({ class = "calendar" }).attrs["aria-label"]).equals("3 local Git commits in 49 days")
    h.expect(ui:text()).contains("24")
    h.service("mesh.insights", { responses = h.none })
    h.advance(100)
    h.expect(ui:text()).lacks("24")
end)

test("Market card names its instrument and window", function(h)
    local ui = mount(h, { ["mesh.quotes"] = { available = true, status = "ready", quotes = { quote() } } })
    h.expect(ui:diagnostics()).count(0)
    local text = ui:text()
    h.expect(text).contains("500.00 USD")
    h.expect(text).contains("BTC-USD")
    h.expect(text).contains("+1.00% · 24 h")
    h.expect(ui:all({ class = "segment", hidden = true })).count(2)
    h.expect(ui:find({ class = "market" }).attrs["aria-label"]).equals("BTC-USD: 500.00 USD, change +1.00% over 24 h")
    h.expect(ui:query({ class = "negative" })).equals(nil)

    h.service("mesh.quotes", { quotes = { quote({ name = "Bitcoin", change_percent = -2.5, window_seconds = 21600 }) } })
    h.advance(100)
    text = ui:text()
    h.expect(text).contains("Bitcoin · BTC-USD")
    h.expect(text).contains("−2.50% · 6 h")
    h.expect(ui:find({ class = "negative" }).visible).equals(true)
end)

test("Market card keeps a stale quote and explains a missing one", function(h)
    local ui = mount(h, { ["mesh.quotes"] = { available = true, status = "stale", error = "offline", quotes = { quote() } } })
    h.expect(ui:text()).contains("500.00 USD")
    h.expect(ui:find({ class = "gain" }).text).contains("Out of date · as of ")
    h.expect(ui:find({ class = "old" }).visible).equals(true)

    for status, message in {
        off = "Quotes are turned off",
        loading = "Waiting for the first quote",
        offline = "Offline, no quote yet",
        error = "The quote source sent no usable quote",
    } do
        h.service("mesh.quotes", { status = status, error = h.none, quotes = {} })
        h.advance(100)
        h.expect(ui:text()).contains(message)
        h.expect(ui:all({ class = "segment", hidden = true })).count(0)
        h.expect(ui:query({ class = "old" })).equals(nil)
    end
    h.service("mesh.quotes", { status = "ready", quotes = { { instrument = "ETH-EUR", price = 3000, currency = "EUR", as_of = 1 } } })
    h.advance(100)
    h.expect(ui:text()).contains("3,000 EUR")
    h.expect(ui:all({ class = "segment", hidden = true })).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("Market card without a provider, and in Slovak", function(h)
    local ui = mount(h, {}, { shell = { i18n = { locale = "sk" } } })
    h.expect(ui:text()).contains("Nebeží žiadny zdroj kurzov")
    h.service("mesh.quotes", { available = true, status = "ready", quotes = { quote({ change_percent = -1.5 }) } })
    h.advance(100)
    h.expect(ui:text()).contains("−1,50% · 24 h")
    h.expect(ui:find({ class = "market" }).attrs["aria-label"]).equals("BTC-USD: 500,00 USD, zmena −1,50% za 24 h")
    h.expect(ui:diagnostics()).count(0)
end)
