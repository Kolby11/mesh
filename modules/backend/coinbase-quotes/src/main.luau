-- Coinbase Exchange quote provider, with Kraken as fallback.
--
-- Both sources serve hourly candles without a key. The quote is the newest
-- close; change and samples cover the candles of the 24 hours before it, and
-- `window_seconds` states the span those candles really cover, since an hour
-- without trades has no candle. Nothing is requested while the provider is
-- disabled or no component reads `mesh.quotes`.

local HOUR = 3600
local WINDOW = 24 * HOUR
local TIMEOUT_MS = 8000
local RETRY_MIN, RETRY_MAX = 30, 1800
local REFRESH_GAP = 10
-- Disabled, the provider only rereads its settings.
local IDLE_POLL_MS = 30000
local MAX_ROWS = 1000
local MAX_PRICE = 1e12
-- Candle times may run ahead of a host clock that is behind.
local CLOCK_SLACK = WINDOW

state = { available = true, status = "off", quotes = {}, updated_at = 0 }

local quote = nil
local updated_at = 0
local status, reason = "off", nil
local failures = 0
local next_at = 0
local last_attempt = -math.huge
local fetching = false
local active_key = nil

local function settings()
    local ok, value = pcall(mesh.config)
    local config = ok and type(value) == "table" and value or {}
    local name = config.name
    if type(name) ~= "string" or name == "" or #name > 64 or not utf8.len(name) then
        name = nil
    end
    return {
        enabled = config.enabled == true,
        instrument = type(config.instrument) == "string" and config.instrument or "BTC-USD",
        name = name,
        interval = math.clamp(tonumber(config.interval_minutes) or 5, 1, 60) * 60,
    }
end

local function key_of(config)
    return table.concat({ tostring(config.enabled), config.instrument, config.name or "", tostring(config.interval) }, "\n")
end

local function pair_of(instrument)
    if #instrument > 16 then
        return nil
    end
    return string.match(instrument, "^(%u[%u%d]+)%-(%u%u%u+)$")
end

local function publish()
    state = {
        available = true,
        status = status,
        error = reason,
        quotes = quote and { quote } or {},
        updated_at = updated_at,
    }
end

local function request(url)
    local called, reply = pcall(mesh.http_request, { url = url, timeout_ms = TIMEOUT_MS })
    if not called or type(reply) ~= "table" then
        mesh.log.warn("[coinbase-quotes] request was not made: " .. tostring(reply))
        return nil, "host"
    end
    if not reply.success then
        if (tonumber(reply.status) or 0) ~= 0 then
            return nil, "http"
        end
        local text = string.lower(tostring(reply.error or ""))
        local timed_out = string.find(text, "timeout", 1, true) or string.find(text, "timed out", 1, true)
        return nil, timed_out and "timeout" or "offline"
    end
    local decoded, body = pcall(mesh.json.decode, reply.body or "")
    if not decoded or type(body) ~= "table" then
        return nil, "invalid_response"
    end
    return body
end

local function close_of(value, as_text)
    if as_text then
        if type(value) ~= "string" or not string.match(value, "^%d+%.?%d*$") then
            return nil
        end
        value = tonumber(value)
    end
    if type(value) ~= "number" or value ~= value or value <= 0 or value >= MAX_PRICE then
        return nil
    end
    return value
end

-- Rows are `{ time, _, _, _, close, ... }` in either source; Kraken writes
-- prices as text. One unusable row rejects the whole reply.
local function samples_of(rows, as_text, now)
    if type(rows) ~= "table" or #rows < 2 or #rows > MAX_ROWS then
        return nil
    end
    local closes, times = {}, {}
    for _, row in rows do
        if type(row) ~= "table" then
            return nil
        end
        local time, close = row[1], close_of(row[5], as_text)
        if type(time) ~= "number" or time <= 0 or time % HOUR ~= 0 or time > now + CLOCK_SLACK or not close then
            return nil
        end
        if closes[time] == nil then
            times[#times + 1] = time
        end
        closes[time] = close
    end
    table.sort(times)
    local newest = times[#times]
    local samples = {}
    for _, time in times do
        if time >= newest - WINDOW then
            samples[#samples + 1] = { time = time, value = closes[time] }
        end
    end
    return #samples >= 2 and samples or nil
end

local function coinbase(config, now)
    local body, failure = request("https://api.exchange.coinbase.com/products/" .. config.instrument .. "/candles?granularity=" .. HOUR)
    if not body then
        return nil, failure
    end
    local samples = samples_of(body, false, now)
    if not samples then
        return nil, "invalid_response"
    end
    return samples
end

local function kraken(config, now)
    local base, currency = pair_of(config.instrument)
    local pair = (base == "BTC" and "XBT" or base) .. currency
    local body, failure = request(string.format(
        "https://api.kraken.com/0/public/OHLC?pair=%s&interval=60&since=%d", pair, now - WINDOW - 2 * HOUR))
    if not body then
        return nil, failure
    end
    if type(body.error) ~= "table" or next(body.error) ~= nil or type(body.result) ~= "table" then
        return nil, "invalid_response"
    end
    -- The result is keyed by Kraken's own pair name beside a `last` cursor.
    local rows = nil
    for name, value in body.result do
        if name ~= "last" then
            if rows ~= nil then
                return nil, "invalid_response"
            end
            rows = value
        end
    end
    local samples = samples_of(rows, true, now)
    if not samples then
        return nil, "invalid_response"
    end
    return samples
end

local function fetch(config, now)
    local samples, failure = coinbase(config, now)
    local source = "Coinbase Exchange"
    if not samples then
        local fallback = kraken(config, now)
        if not fallback then
            return nil, failure
        end
        samples, source = fallback, "Kraken"
    end
    local first, last = samples[1], samples[#samples]
    local _, currency = pair_of(config.instrument)
    return {
        instrument = config.instrument,
        name = config.name,
        price = last.value,
        currency = currency,
        change = last.value - first.value,
        change_percent = (last.value / first.value - 1) * 100,
        window_seconds = last.time - first.time,
        samples = samples,
        -- The newest candle is still open while its hour runs.
        as_of = math.min(now, last.time + HOUR),
        source = source,
    }
end

local function schedule(config, now)
    local wait = config.interval
    if failures > 0 then
        wait = math.min(RETRY_MIN * 2 ^ (failures - 1), RETRY_MAX)
    end
    next_at = now + wait
    mesh.service.set_poll_interval(wait * 1000)
end

local function aged(config, now)
    return quote ~= nil and now - quote.as_of > 2 * HOUR + config.interval
end

-- Applies the settings; returns them when a request may be made.
local function prepare()
    local config = settings()
    local key = key_of(config)
    if key ~= active_key then
        local kept = quote and quote.instrument == config.instrument and config.enabled
        active_key = key
        failures, next_at = 0, 0
        if kept then
            quote.name = config.name
        else
            quote, updated_at = nil, 0
        end
        if not config.enabled then
            status, reason = "off", nil
        elseif not pair_of(config.instrument) then
            status, reason = "error", "invalid_instrument"
        elseif not kept then
            status, reason = "loading", nil
        end
        publish()
    end
    if not config.enabled or reason == "invalid_instrument" then
        mesh.service.set_poll_interval(IDLE_POLL_MS)
        return nil
    end
    return config
end

local refresh
-- Returns whether a fresh quote was stored. The request yields, so a second
-- caller must not start another one.
function refresh(config)
    fetching = true
    last_attempt = os.time()
    local key = key_of(config)
    local fetched, result, failure = pcall(fetch, config, last_attempt)
    fetching = false
    if not fetched then
        mesh.log.warn("[coinbase-quotes] " .. tostring(result))
        result, failure = nil, "host"
    end
    if key ~= key_of(settings()) then
        -- The settings changed while the request was out; its result belongs
        -- to another instrument or to a provider that was switched off.
        local current = prepare()
        return current ~= nil and refresh(current)
    end
    local now = os.time()
    if result then
        quote, updated_at, failures = result, now, 0
        status, reason = "ready", nil
        if aged(config, now) then
            status, reason = "stale", "aged"
        end
    else
        failures += 1
        reason = failure
        if quote then
            status = "stale"
        elseif failure == "offline" or failure == "timeout" then
            status = "offline"
        else
            status = "error"
        end
    end
    schedule(config, now)
    publish()
    return result ~= nil
end

function start(self)
    -- The host polls right after `start`; that poll makes the first request,
    -- so `loading` is published before it.
    prepare()
end

function on_poll(self)
    local config = prepare()
    if not config or fetching or not mesh.service.has_consumers() then
        return
    end
    local now = os.time()
    if now < next_at then
        mesh.service.set_poll_interval((next_at - now) * 1000)
        return
    end
    refresh(config)
end

function on_demand(self, active)
    if not active then
        return
    end
    local config = prepare()
    if config and status == "ready" and aged(config, os.time()) then
        status, reason = "stale", "aged"
        publish()
    end
end

function on_command_refresh(self)
    local config = prepare()
    if not config then
        return { ok = false, error = status == "off" and "disabled" or "invalid_instrument" }
    end
    if fetching then
        return { ok = false, error = "busy" }
    end
    if os.time() - last_attempt < REFRESH_GAP then
        return { ok = false, error = "rate_limited" }
    end
    local ok = refresh(config)
    return { ok = ok, error = ok and "" or (reason or "superseded") }
end
