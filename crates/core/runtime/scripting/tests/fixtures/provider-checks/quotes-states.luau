-- Provider check: runs after the shared host mocks and the provider in one
-- chunk. Replies are keyed by host; a host without one is unreachable.
local NEWEST = 1798153200
local now = NEWEST + 1200
os = { time = function() return now end }
local replies, urls = {}, {}
local during_request = nil
mesh.http_request = function(spec)
    urls[#urls + 1] = spec.url
    eq(spec.timeout_ms, 8000, "every request has a deadline")
    if during_request then local hook = during_request; during_request = nil; hook() end
    local reply = replies[spec.url:match("^https://([^/]+)/")]
    if type(reply) == "function" then reply = reply() end
    return reply or { success = false, status = 0, error = "io: Network is unreachable" }
end
local COINBASE, KRAKEN = "api.exchange.coinbase.com", "api.kraken.com"
local function ok(body) return { success = true, status = 200, body = body } end
-- Coinbase order, newest first. Closes rise by one an hour and end at `last`.
local function candles(count, newest, last)
    local rows = {}
    for index = 0, count - 1 do
        rows[#rows + 1] = { newest - index * 3600, 1, 2, 3, index == 0 and last or 100 + count - 1 - index, 5 }
    end
    return rows
end
local function kraken_rows(count, newest, last)
    local rows = {}
    for index = count - 1, 0, -1 do
        rows[#rows + 1] = { newest - index * 3600, "1", "2", "3", index == 0 and last or tostring(100 + count - 1 - index) .. ".5", "4", "5", 6 }
    end
    return rows
end
local function later(seconds) now += seconds end
local function requests() local n = #urls; urls = {}; return n end

-- Off: nothing is requested and a refresh says why.
start({}); on_poll({})
eq(state.status, "off"); eq(#state.quotes, 0); eq(requests(), 0, "disabled"); eq(interval, 30000)
eq(on_command_refresh({}).error, "disabled")

-- Enabled without a reader: loading, still no request.
config_value = { enabled = true }
consumers = false
on_poll({})
eq(state.status, "loading"); eq(state.error, nil); eq(requests(), 0, "no reader")

-- The first reader gets a quote from the primary source alone.
consumers = true
replies[COINBASE] = ok(candles(30, NEWEST, 126))
on_poll({})
eq(requests(), 1, "one request")
eq(state.status, "ready"); eq(state.error, nil); eq(state.updated_at, now)
local quote = state.quotes[1]
eq(quote.instrument, "BTC-USD"); eq(quote.currency, "USD"); eq(quote.name, nil); eq(quote.source, "Coinbase Exchange")
eq(quote.price, 126); eq(quote.change, 21); eq(math.floor(quote.change_percent * 1000 + 0.5), 20000)
eq(quote.window_seconds, 86400); eq(#quote.samples, 25)
eq(quote.samples[1].time, NEWEST - 86400); eq(quote.samples[1].value, 105); eq(quote.samples[25].value, 126)
eq(quote.as_of, now, "the open candle is as of the fetch")
eq(interval, 300000)
check_utf8(state)

-- Polls before the interval do not fetch; the manual refresh is rate limited.
on_poll({}); eq(requests(), 0, "not due"); eq(interval, 300000)
eq(on_command_refresh({}).error, "rate_limited")
later(20); eq(on_command_refresh({}).ok, true); eq(requests(), 1)
later(300); on_poll({}); eq(requests(), 1, "due")

-- Unreachable: the last good quote stays, marked stale, and retries back off.
replies[COINBASE] = nil
local waits = {}
for attempt = 1, 9 do
    later(interval / 1000); on_poll({})
    eq(requests(), 2, "primary and fallback are tried once each")
    eq(state.status, "stale"); eq(state.error, "offline"); eq(state.quotes[1].price, 126)
    waits[attempt] = interval
    on_poll({}); eq(requests(), 0, "no request before the retry is due")
end
eq(table.concat(waits, ","), "30000,60000,120000,240000,480000,960000,1800000,1800000,1800000")
local reply = on_command_refresh({}); eq(reply.ok, false); eq(reply.error, "rate_limited")
later(3600); reply = on_command_refresh({}); eq(reply.ok, false); eq(reply.error, "offline"); requests()

-- Recovery clears the failure and returns to the configured interval.
replies[COINBASE] = ok(candles(300, NEWEST + 10800, 90))
later(1800); on_poll({})
eq(state.status, "ready"); eq(state.error, nil); eq(state.quotes[1].price, 90); eq(interval, 300000); requests()

-- A source that stopped publishing is stale however fresh the fetch.
later(6 * 3600); on_poll({})
eq(state.status, "stale"); eq(state.error, "aged"); eq(state.quotes[1].as_of, NEWEST + 14400); requests()

-- Readers returning after a long idle see the old quote as stale at once.
replies[COINBASE] = ok(candles(30, now - now % 3600, 91))
later(300); on_poll({}); eq(state.status, "ready"); requests()
consumers = false; later(5 * 3600); consumers = true
on_demand({}, true)
eq(state.status, "stale"); eq(state.error, "aged"); eq(requests(), 0)
replies[COINBASE] = ok(candles(30, now - now % 3600, 92))
on_poll({}); eq(state.status, "ready"); eq(state.quotes[1].price, 92); requests()

-- A changed instrument drops the old quote; replies that fail validation
-- leave no quote and report an error.
local function this_hour() return now - now % 3600 end
local hour = this_hour()
local function row(time, close) return { time, 1, 2, 3, close, 5 } end
local malformed = {
    "<html>busy</html>", {}, { row(hour, 5) }, { row(hour, 5), "x" }, { row(hour, 5), { hour - 3600 } },
    { row(hour, 5), row(hour - 3600, "5") }, { row(hour, 5), row(hour - 3600, -1) }, { row(hour, 5), row(hour - 3600, 0 / 0) },
    { row(hour, 5), row(hour - 3600, math.huge) }, { row(hour, 5), row(hour - 1800, 5) }, { row(hour, 5), row("then", 5) },
    { row(hour + 30 * 86400, 5), row(hour, 5) }, { row(hour, 5), row(hour - 30 * 3600, 5) }, candles(1001, hour, 5),
    { message = "NotFound" },
}
config_value = { enabled = true, instrument = "ETH-USD", name = "Ether" }
for index, body in malformed do
    replies[COINBASE] = ok(body)
    later(4000); on_poll({})
    eq(state.status, "error", "malformed " .. index); eq(state.error, "invalid_response"); eq(#state.quotes, 0)
    eq(urls[1], "https://api.exchange.coinbase.com/products/ETH-USD/candles?granularity=3600")
    assert(urls[2]:find("pair=ETHUSD&interval=60&since=" .. (now - 93600), 1, true), urls[2])
    requests()
end

-- Transport and HTTP failures without a quote.
for _, case in {
    { { success = false, status = 0, error = "timeout: global" }, "offline", "timeout" },
    { { success = false, status = 0, error = "dns lookup failed" }, "offline", "offline" },
    { { success = false, status = 503, body = "busy" }, "error", "http" },
    { function() error("HTTP reply exceeds the output limit") end, "error", "host" },
} do
    replies[COINBASE] = case[1]
    later(4000); on_poll({})
    eq(state.status, case[2]); eq(state.error, case[3]); eq(#state.quotes, 0); requests()
end

-- The fallback source: text prices, its own pair name, strict validation.
replies[COINBASE] = { success = false, status = 500, body = "" }
hour = this_hour()
replies[KRAKEN] = ok({ error = {}, result = { XETHZUSD = kraken_rows(27, hour, "3000.25"), last = hour } })
later(4000); on_poll({})
eq(state.status, "ready"); quote = state.quotes[1]
eq(quote.source, "Kraken"); eq(quote.name, "Ether"); eq(quote.price, 3000.25); eq(#quote.samples, 25); eq(quote.samples[1].value, 102.5)
check_utf8(state); requests()
for index, body in {
    { error = { "EQuery:Unknown asset pair" }, result = {} },
    { error = {}, result = { XETHZUSD = kraken_rows(27, hour, 3000.25), last = hour } },
    { error = {}, result = { XETHZUSD = kraken_rows(27, hour, "1e5"), last = hour } },
    { error = {}, result = { XETHZUSD = kraken_rows(27, hour, "0x10"), last = hour } },
    { error = {}, result = { A = kraken_rows(27, hour, "5"), B = kraken_rows(27, hour, "5") } },
    { result = { XETHZUSD = kraken_rows(27, hour, "5") } },
} do
    replies[KRAKEN] = ok(body)
    later(1900); on_poll({})
    eq(requests(), 2, "fallback " .. index)
    eq(state.status, "stale", "fallback " .. index); eq(state.error, "http"); eq(state.quotes[1].price, 3000.25)
end
config_value = { enabled = true, instrument = "BTC-USD" }
hour = this_hour()
replies[KRAKEN] = ok({ error = {}, result = { XXBTZUSD = kraken_rows(3, hour, "7"), last = hour } })
on_poll({}); assert(urls[2]:find("pair=XBTUSD&", 1, true), urls[2]); eq(state.quotes[1].window_seconds, 7200); requests()

-- An instrument that could reach another path is never requested.
for _, instrument in { "../accounts", "BTC-USD/../..", "btc-usd", "BTC-USD?x=1", "BTCUSD", "AAAAAAAAAAAA-USDT", "" } do
    config_value = { enabled = true, instrument = instrument }
    later(4000); on_poll({})
    eq(state.status, "error", instrument); eq(state.error, "invalid_instrument"); eq(#state.quotes, 0); eq(requests(), 0, instrument)
    eq(on_command_refresh({}).error, "invalid_instrument")
end

-- Names that are not text the contract can carry are dropped.
replies[COINBASE] = function() return ok(candles(30, this_hour(), 8)) end
for _, name in { "\255\254", string.rep("n", 65), 7 } do
    config_value = { enabled = true, instrument = "BTC-USD", name = name }
    later(4000); on_poll({}); eq(state.status, "ready"); eq(state.quotes[1].name, nil); check_utf8(state)
end
requests()

-- A settings change while a request is out discards its reply and asks again.
config_value = { enabled = true, instrument = "BTC-USD" }; later(4000); on_poll({}); requests()
during_request = function()
    config_value = { enabled = true, instrument = "SOL-EUR" }
    on_poll({})
    eq(state.status, "loading"); eq(#state.quotes, 0)
end
later(4000); on_poll({})
eq(urls[1]:match("products/([^/]+)"), "BTC-USD"); eq(urls[2]:match("products/([^/]+)"), "SOL-EUR"); eq(requests(), 2)
eq(state.status, "ready"); eq(state.quotes[1].instrument, "SOL-EUR"); eq(state.quotes[1].currency, "EUR")

-- Switched off while a request is out: the reply is dropped.
during_request = function() config_value = { enabled = false } end
later(4000); on_poll({})
eq(state.status, "off"); eq(#state.quotes, 0); eq(state.updated_at, 0); eq(interval, 30000)
