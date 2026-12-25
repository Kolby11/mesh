-- Linux system load provider.
--
-- Processor and network figures are rates, so each poll compares counters
-- with the previous sample. The disk only changes slowly and costs a process,
-- so it is re-read every DISK_EVERY polls.

local POLL_MS = 2000
local HISTORY = 30
local DISK_EVERY = 15
-- Processor package sensors, most specific first.
local CPU_SENSORS = { "k10temp", "zenpower", "coretemp", "cpu_thermal", "acpitz" }
local MAX_CARDS = 8
local MAX_HWMON = 16
-- The host polls right after `start`. Processor ticks last 10 ms, so a load
-- figure over a shorter time than this is noise.
local MIN_SAMPLE_SECONDS = 0.5

state = {
    available = false,
    cpu = 0,
    cpu_history = {},
    memory_used = 0,
    memory_total = 0,
    disk_used = 0,
    disk_total = 0,
    temperature = nil,
    net_rx = 0,
    net_tx = 0,
    uptime = 0,
}

local previous_cpu = nil
local previous_net = nil
local sampled_at = nil
local net_history = {}
local history = {}
local polls = 0
local disk = { used = 0, total = 0 }
local sensor = nil
local adapters = {}

local function read(path)
    local reply = mesh.read_file(path)
    return reply.success and reply.contents or nil
end

local function cpu_counters()
    local text = read("/proc/stat")
    local line = text and text:match("^cpu%s+([^\n]+)")
    if not line then
        return nil
    end
    local total, idle, index = 0, 0, 0
    for value in line:gmatch("%d+") do
        index += 1
        local number = tonumber(value) or 0
        -- guest and guest_nice are already counted in user and nice.
        if index <= 8 then
            total += number
        end
        if index == 4 or index == 5 then
            idle += number
        end
    end
    return { total = total, idle = idle }
end

-- The mean frequency and the number of logical processors.
local function cpu_details()
    local total, count, threads = 0, 0, 0
    for line in (read("/proc/cpuinfo") or ""):gmatch("[^\n]+") do
        if line:match("^processor%s*:") then threads += 1 end
        local mhz = tonumber(line:match("^cpu MHz%s*:%s*([%d%.]+)%s*$"))
        if mhz and mhz > 0 then
            total += mhz
            count += 1
        end
    end
    return count > 0 and total / count or nil, threads > 0 and threads or nil
end

local function memory()
    local text = read("/proc/meminfo") or ""
    local total = tonumber(text:match("MemTotal:%s+(%d+)")) or 0
    local available = tonumber(text:match("MemAvailable:%s+(%d+)")) or 0
    local swap_total = tonumber(text:match("SwapTotal:%s+(%d+)"))
    local swap_free = tonumber(text:match("SwapFree:%s+(%d+)"))
    local swap_used
    if swap_total and swap_free and swap_free <= swap_total then
        swap_used = (swap_total - swap_free) * 1024
        swap_total *= 1024
    else
        swap_total = nil
    end
    return (total - available) * 1024, total * 1024, swap_total, swap_used
end

local function network_counters()
    local text = read("/proc/net/dev")
    if not text then
        return nil
    end
    local interfaces = {}
    for name, fields in text:gmatch("\n%s*([^:%s]+):([^\n]+)") do
        if name ~= "lo" then
            local values = {}
            for value in fields:gmatch("%d+") do
                values[#values + 1] = tonumber(value)
            end
            if values[1] and values[9] then
                interfaces[name] = { rx = values[1], tx = values[9] }
            end
        end
    end
    return interfaces
end

local function find_sensor()
    local found = {}
    for index = 0, 15 do
        local name = read("/sys/class/hwmon/hwmon" .. index .. "/name")
        if name then
            found[name:match("^%s*(.-)%s*$")] = "/sys/class/hwmon/hwmon" .. index .. "/temp1_input"
        end
    end
    for _, candidate in CPU_SENSORS do
        if found[candidate] then
            return found[candidate]
        end
    end
    return nil
end

local function temperature()
    local text = sensor and read(sensor)
    local millidegrees = text and tonumber(text:match("%-?%d+"))
    return millidegrees and millidegrees / 1000 or nil
end

local function number_in(path)
    return tonumber((path and read(path) or ""):match("^%s*(%-?%d+)"))
end

local function asleep(adapter)
    return (read(adapter.status) or ""):match("^%s*suspend") ~= nil
end

-- Adapters whose driver reports utilization in sysfs (amdgpu among others).
-- Nothing is read from a runtime-suspended adapter, so sampling never wakes
-- it; its sensor is looked up once it is awake.
local function find_adapters()
    local found = {}
    for card = 0, MAX_CARDS - 1 do
        local device = "/sys/class/drm/card" .. card .. "/device/"
        local adapter = {
            device = device,
            busy = device .. "gpu_busy_percent",
            status = device .. "power/runtime_status",
            used = device .. "mem_info_vram_used",
            total = device .. "mem_info_vram_total",
        }
        if asleep(adapter) or read(adapter.busy) then
            found[#found + 1] = adapter
        end
    end
    return found
end

local function adapter_sensor(adapter)
    if adapter.temperature == nil then
        adapter.temperature = false
        for index = 0, MAX_HWMON - 1 do
            local path = adapter.device .. "hwmon/hwmon" .. index .. "/temp1_input"
            if read(path) then
                adapter.temperature = path
                break
            end
        end
    end
    return adapter.temperature or nil
end

local function graphics()
    local busiest, busy = nil, nil
    for _, adapter in adapters do
        local percent = not asleep(adapter) and number_in(adapter.busy)
        if percent and (not busy or percent > busy) then
            busiest, busy = adapter, math.clamp(percent, 0, 100)
        end
    end
    if not busiest then
        return {}
    end
    local used, total = number_in(busiest.used), number_in(busiest.total)
    if not (used and total and used >= 0 and used <= total) then
        used, total = nil, nil
    end
    local millidegrees = number_in(adapter_sensor(busiest))
    return {
        busy = busy,
        memory_used = used,
        memory_total = total,
        temperature = millidegrees and millidegrees / 1000 or nil,
    }
end

local function read_disk()
    local result = mesh.exec("df", { "-B1", "--output=size,used,avail", "/" })
    if not result.success then return end
    local total, used, available = (result.stdout or ""):match("\n%s*(%d+)%s+(%d+)%s+(%-?%d+)%s*$")
    if total then
        disk = { total = tonumber(total), used = tonumber(used), available = math.max(0, tonumber(available)) }
    end
end

local function sample()
    local uptime = tonumber((read("/proc/uptime") or ""):match("^([%d%.]+)"))
    if uptime and sampled_at and math.abs(uptime - sampled_at) < MIN_SAMPLE_SECONDS then return end
    sampled_at = uptime
    local cpu = state.cpu
    local counters = cpu_counters()
    if counters and previous_cpu then
        local total = counters.total - previous_cpu.total
        local idle = counters.idle - previous_cpu.idle
        if total > 0 then
            cpu = math.clamp((1 - idle / total) * 100, 0, 100)
        end
    end
    previous_cpu = counters or previous_cpu
    if counters then
        history[#history + 1] = cpu
        while #history > HISTORY do
            table.remove(history, 1)
        end
    end

    local rx_rate, tx_rate = state.net_rx, state.net_tx
    local net = network_counters()
    if net and uptime and (not previous_net or uptime ~= previous_net.uptime) then
        local rx, tx = 0, 0
        if previous_net and uptime > previous_net.uptime then
            for name, counters in net do
                local previous = previous_net.interfaces[name]
                if previous then
                    rx += math.max(0, counters.rx - previous.rx)
                    tx += math.max(0, counters.tx - previous.tx)
                end
            end
            local elapsed = uptime - previous_net.uptime
            rx_rate, tx_rate = rx / elapsed, tx / elapsed
            net_history[#net_history + 1] = {uptime = uptime, rx = rx_rate, tx = tx_rate}
            if #net_history > HISTORY then table.remove(net_history, 1) end
        else
            rx_rate, tx_rate = 0, 0
            table.clear(net_history)
        end
        previous_net = { interfaces = net, uptime = uptime }
    end

    if polls % DISK_EVERY == 0 then
        read_disk()
    end
    polls += 1

    local used, total, swap_total, swap_used = memory()
    local gpu = graphics()
    local frequency, threads = cpu_details()
    state = {
        available = counters ~= nil,
        cpu = cpu,
        cpu_frequency_mhz = frequency,
        cpu_threads = threads,
        cpu_history = table.clone(history),
        swap_total = swap_total,
        swap_used = swap_used,
        memory_used = used,
        memory_total = total,
        disk_available = disk.available,
        disk_used = disk.used,
        disk_total = disk.total,
        temperature = temperature(),
        gpu = gpu.busy,
        gpu_temperature = gpu.temperature,
        gpu_memory_used = gpu.memory_used,
        gpu_memory_total = gpu.memory_total,
        net_rx = rx_rate,
        net_tx = tx_rate,
        net_history = #net_history > 0 and table.clone(net_history) or nil,
        uptime = uptime or 0,
    }
end

function start(self)
    sensor = find_sensor()
    adapters = find_adapters()
    sample()
    mesh.service.set_poll_interval(POLL_MS)
end

function on_poll(self)
    sample()
end

-- Core stops polling while nothing reads the load. Rates and histories
-- restart on return rather than averaging across the idle gap.
function on_demand(self, active)
    if active then return end
    previous_cpu = nil
    previous_net = nil
    sampled_at = nil
    table.clear(history)
    table.clear(net_history)
end
