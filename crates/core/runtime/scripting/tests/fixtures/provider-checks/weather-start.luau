-- `start` never waits for the network; the poll right after it does the work.
local clock, fetches, offline = 1000000, 0, false
os = setmetatable({ time = function() return clock end }, { __index = os })
mesh.http_request = function()
    fetches += 1
    if offline then return { success = false } end
    return { success = true, body = { current = { temperature_2m = fetches, apparent_temperature = 1 } } }
end
config_value = { latitude = 1, longitude = 2 }
local provider = { storage = {} }
start(provider); eq(fetches, 0, "start"); eq(state.available, false)
on_poll(provider); eq(fetches, 1, "first poll"); eq(state.temperature, 1); eq(interval, 900000)

-- A restart shows the stored forecast and asks again only when it is due.
state = { available = false }
clock += 600
start(provider); eq(state.temperature, 1, "stored"); eq(state.updated_at, 1000000)
on_poll(provider); eq(fetches, 1, "still fresh"); eq(interval, 300000)
clock += 300
on_poll(provider); eq(fetches, 2, "due"); eq(state.temperature, 2)

-- Other settings ask for another forecast.
config_value = { latitude = 1, longitude = 2, unit = "F" }
on_poll(provider); eq(fetches, 3, "changed settings"); eq(state.unit, "F")

-- A failed request keeps the last forecast and is retried.
clock += 900; offline = true
on_poll(provider); eq(state.temperature, 3, "kept"); eq(interval, 60000)
clock += 60; offline = false
on_poll(provider); eq(fetches, 5, "retried"); eq(state.temperature, 5)

-- Old conditions are not shown as current ones.
clock += 3600; state = { available = false }
start(provider); eq(state.available, false, "expired")
