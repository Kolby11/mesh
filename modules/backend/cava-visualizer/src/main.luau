-- Audio spectrum provider over cava's raw ASCII output.
--
-- cava sleeps after one second of silence and stops writing frames, so the
-- provider marks itself inactive on an all-zero frame and publishes nothing
-- until sound returns.
--
-- Levels are published in hundredths. Near-silent streams make cava emit
-- values of a few thousandths on every frame; rounded, they read as silence
-- instead of redrawing every consumer thirty times a second for no visible
-- change, and a frame equal to the previous one is not published.

local function config_path()
    return (mesh.paths.runtime or "/tmp") .. "/mesh-cava.conf"
end

local function cava_config(count)
    return string.format(
        "[general]\nbars = %d\nframerate = 30\nsleep_timer = 1\n[output]\nmethod = raw\nraw_target = /dev/stdout\ndata_format = ascii\nascii_max_range = 1000\nbar_delimiter = 59\nframe_delimiter = 10\n[smoothing]\nnoise_reduction = 77\n",
        count
    )
end

local function band_count()
    local config = mesh.config()
    return type(config) == "table" and config.wide_spectrum and 138 or 24
end

local bands = 24
local RESTART_MS = 5000
local MAX_RESTART_MS = 300000
-- Doubles on every failed start, such as a missing cava, until frames arrive.
local restart_ms = RESTART_MS

state = { available = false, active = false, bars = {} }

local source = nil

local function silent_bars()
    local bars = {}
    for index = 1, bands do
        bars[index] = 0
    end
    return bars
end

local function schedule_restart()
    mesh.service.set_poll_interval(restart_ms)
    restart_ms = math.min(restart_ms * 2, MAX_RESTART_MS)
end

local function launch()
    local path = config_path()
    local wrote = mesh.write_file(path, cava_config(bands))
    if not wrote.success then
        state = { available = false, active = false, bars = silent_bars() }
        schedule_restart()
        return
    end
    source = mesh.exec_stream("cava", { "-p", path })
    if not source then
        state = { available = false, active = false, bars = silent_bars() }
        schedule_restart()
        return
    end
    mesh.service.set_poll_interval(0)
end

local function same_bars(a, b)
    if #a ~= #b then return false end
    for index = 1, #a do
        if a[index] ~= b[index] then return false end
    end
    return true
end

local function publish(line)
    local bars, sum = {}, 0
    for value in line:gmatch("%d+") do
        local level = math.min(100, math.floor((tonumber(value) or 0) / 10 + 0.5)) / 100
        bars[#bars + 1] = level
        sum += level
    end
    if #bars == 0 then
        return
    end
    local active = sum > 0
    if not active and not state.active and state.available then
        return
    end
    if state.available and active == state.active and same_bars(bars, state.bars) then
        return
    end
    state = { available = true, active = active, bars = bars }
end

function start(self)
    bands = band_count()
    state = { available = false, active = false, bars = silent_bars() }
    if mesh.service.has_consumers() then
        launch()
    end
end

function on_demand(self, active)
    restart_ms = RESTART_MS
    if active then return end
    if source then mesh.close_stream(source) end
    source = nil
    state = { available = false, active = false, bars = silent_bars() }
end

function on_stream_batch(self, program, lines, id)
    if source and id == source.id and #lines > 0 then
        restart_ms = RESTART_MS
        publish(lines[#lines])
    end
end

function on_stream_closed(self, program, _success, id)
    if not source or id ~= source.id then return end
    source = nil
    state = { available = false, active = false, bars = silent_bars() }
    schedule_restart()
end

function on_poll(self)
    local requested = band_count()
    if requested ~= bands then
        if source then mesh.close_stream(source) end
        source = nil
        bands = requested
        state = { available = false, active = false, bars = silent_bars() }
    end
    if not mesh.service.has_consumers() then return end
    if not source then
        launch()
    end
end
