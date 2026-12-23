state = { available = false, usage = "", cards = "", lyrics = "" }
local stream

local function launch()
    local config = mesh.config() or {}
    if not config.enabled then return end
    stream = mesh.exec_stream("python3", { "-I", "-u", "modules/backend/modern-insights/src/collect.py",
        config.spotify_lyrics and "spotify" or "offline" })
    mesh.service.set_poll_interval(stream and 0 or 30000)
end

function start(self)
    launch()
end

function on_poll(self)
    if not stream then launch() end
end

function on_stream_batch(self, program, lines, id)
    if not stream or id ~= stream.id then return end
    for _, line in lines do
        local key, data = line:match("^(%a+)\t(.+)$")
        if key == "usage" or key == "cards" or key == "lyrics" then
            state[key] = data
            state.available = true
        end
    end
end

function on_stream_closed(self, program, success, id)
    if not stream or id ~= stream.id then return end
    stream = nil
    mesh.service.set_poll_interval(30000)
end

function on_demand(self, active)
    if active then
        if not stream then launch() end
    elseif stream then
        mesh.close_stream(stream)
        stream = nil
    end
end
