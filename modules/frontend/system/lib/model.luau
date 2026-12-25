-- Presentation model for `mesh.system`. It is evaluated once per consuming
-- component, with that component's interface declaration and grants, so it
-- holds no state of its own: every function reads the service when called.
-- A view makes a reader reactive by assigning it to a global:
--     load = computed(system.cpu)
local model = {}

local found, system = pcall(require, "mesh.system@>=1.0")
if not found then
    system = nil
end

local BINARY_BYTE_UNITS = { "B", "KiB", "MiB", "GiB", "TiB" }
local DECIMAL_BYTE_UNITS = { "B", "KB", "MB", "GB", "TB" }
local BINARY_RATE_UNITS = { "B/s", "KiB/s", "MiB/s", "GiB/s", "TiB/s" }
local DECIMAL_RATE_UNITS = { "B/s", "KB/s", "MB/s", "GB/s", "TB/s" }
local BIT_RATE_UNITS = { "bit/s", "kbit/s", "Mbit/s", "Gbit/s", "Tbit/s" }

local function ready()
    return system ~= nil and system.available == true
end

local function finite(value)
    local number = tonumber(value)
    if number == nil or number ~= number or number == math.huge or number == -math.huge then
        return nil
    end
    return number
end

local function non_negative(value)
    local number = finite(value)
    if number == nil or number < 0 then
        return 0
    end
    return number
end

local function optional_non_negative(value)
    local number = finite(value)
    if number == nil or number < 0 then
        return nil
    end
    return number
end

local function format_percent(percent)
    if mesh ~= nil and mesh.locale ~= nil and mesh.locale.format_percent ~= nil then
        return mesh.locale.format_percent(percent)
    end
    return string.format("%d%%", percent)
end

local function scale_value(value, units, base, decimals)
    local index = 1
    while value >= base and index < #units do
        value /= base
        index += 1
    end
    local places = decimals
    if places == nil then
        places = index == 1 and 0 or 1
    else
        places = math.clamp(math.floor(places), 0, 4)
    end
    return string.format("%." .. tostring(places) .. "f %s", value, units[index])
end

-- A whole level in 0..100, rounded to nearest; non-numbers, NaN and
-- infinities read as 0.
function model.percent(value)
    local number = finite(value)
    if number == nil then
        return 0
    end
    return math.clamp(math.floor(number + 0.5), 0, 100)
end

-- `used / total` clamped to 0..1; 0 when either input is non-finite or
-- non-positive.
function model.ratio(used, total)
    local u = finite(used)
    local t = finite(total)
    if u == nil or t == nil or t <= 0 or u <= 0 then
        return 0
    end
    return math.clamp(u / t, 0, 1)
end

-- Format a byte count with binary units (B, KiB, MiB, GiB, TiB) by default,
-- or decimal units (B, KB, MB, GB, TB) when `opts.decimal` is true.
function model.bytes(value, opts)
    local decimal = type(opts) == "table" and opts.decimal == true
    local decimals = type(opts) == "table" and finite(opts.decimals) or nil
    local units = decimal and DECIMAL_BYTE_UNITS or BINARY_BYTE_UNITS
    local base = decimal and 1000 or 1024
    return scale_value(non_negative(value), units, base, decimals)
end

-- Format a transfer rate in bytes per second.
--   opts.bits     when true, formats as bit/s..Tbit/s (base 1000)
--   opts.decimal  when true (and not `bits`), uses B/s..TB/s (base 1000)
--   opts.decimals optional decimal precision override
function model.rate(bytes_per_sec, opts)
    local bits = type(opts) == "table" and opts.bits == true
    local decimal = type(opts) == "table" and opts.decimal == true
    local decimals = type(opts) == "table" and finite(opts.decimals) or nil
    local units = if bits then BIT_RATE_UNITS elseif decimal then DECIMAL_RATE_UNITS else BINARY_RATE_UNITS
    local base = (bits or decimal) and 1000 or 1024
    local raw = non_negative(bytes_per_sec)
    local value = bits and raw * 8 or raw
    if value > 0 and value < 1 then
        return "<1 " .. units[1]
    end
    return scale_value(value, units, base, decimals)
end

-- Break uptime seconds into whole components.
--   days, hours (0..23), minutes (0..59), seconds (0..59),
--   total_hours, total_seconds
function model.uptime_parts(seconds)
    local total = math.floor(non_negative(seconds))
    return {
        days = total // 86400,
        hours = (total % 86400) // 3600,
        minutes = (total % 3600) // 60,
        seconds = total % 60,
        total_hours = total // 3600,
        total_seconds = total,
    }
end

-- Processor load, optional frequency, temperature and logical processor count,
-- and history samples.
function model.cpu()
    if not ready() then
        return {
            available = false,
            percent = 0,
            ratio = 0,
            text = "",
            frequency_mhz = nil,
            frequency_ghz = nil,
            threads = nil,
            temperature = nil,
            history = {},
            state = "unavailable",
            icon = "utilities-system-monitor",
        }
    end
    local raw_cpu = non_negative(system.cpu)
    local percent = model.percent(raw_cpu)
    local frequency_mhz = optional_non_negative(system.cpu_frequency_mhz)
    local history = {}
    if type(system.cpu_history) == "table" then
        for _, sample in system.cpu_history do
            local n = finite(sample)
            history[#history + 1] = n ~= nil and math.clamp(n, 0, 100) or 0
        end
    end
    return {
        available = true,
        percent = percent,
        ratio = model.ratio(raw_cpu, 100),
        text = format_percent(percent),
        frequency_mhz = frequency_mhz,
        frequency_ghz = frequency_mhz ~= nil and (frequency_mhz / 1000) or nil,
        threads = optional_non_negative(system.cpu_threads),
        temperature = finite(system.temperature),
        history = history,
        state = percent >= 90 and "high" or "normal",
        icon = "utilities-system-monitor",
    }
end

-- RAM and optional swap usage.
function model.memory()
    if not ready() then
        return {
            available = false,
            used = 0,
            total = 0,
            free = 0,
            ratio = 0,
            percent = 0,
            text = "",
            used_text = "",
            total_text = "",
            swap_available = false,
            swap_used = 0,
            swap_total = 0,
            swap_ratio = 0,
            swap_percent = 0,
            swap_used_text = "",
            swap_total_text = "",
            state = "unavailable",
            icon = "memory",
        }
    end
    local used = non_negative(system.memory_used)
    local total = non_negative(system.memory_total)
    local ratio = model.ratio(used, total)
    local percent = model.percent(ratio * 100)
    local swap_total_opt = optional_non_negative(system.swap_total)
    local swap_available = swap_total_opt ~= nil and swap_total_opt > 0
    local swap_total = swap_available and swap_total_opt or 0
    local swap_used = swap_available and non_negative(system.swap_used) or 0
    local swap_ratio = model.ratio(swap_used, swap_total)
    local swap_percent = model.percent(swap_ratio * 100)
    return {
        available = true,
        used = used,
        total = total,
        free = math.max(0, total - used),
        ratio = ratio,
        percent = percent,
        text = format_percent(percent),
        used_text = model.bytes(used),
        total_text = model.bytes(total),
        swap_available = swap_available,
        swap_used = swap_used,
        swap_total = swap_total,
        swap_ratio = swap_ratio,
        swap_percent = swap_percent,
        swap_used_text = swap_available and model.bytes(swap_used) or "",
        swap_total_text = swap_available and model.bytes(swap_total) or "",
        state = percent >= 90 and "high" or "normal",
        icon = "memory",
    }
end

-- Root filesystem usage and optional unprivileged available space.
function model.disk()
    if not ready() then
        return {
            available = false,
            used = 0,
            total = 0,
            free = 0,
            free_available = nil,
            ratio = 0,
            percent = 0,
            text = "",
            used_text = "",
            total_text = "",
            free_text = "",
            state = "unavailable",
            icon = "drive-harddisk",
        }
    end
    local used = non_negative(system.disk_used)
    local total = non_negative(system.disk_total)
    local free_available = optional_non_negative(system.disk_available)
    local free = free_available ~= nil and free_available or math.max(0, total - used)
    local ratio = model.ratio(used, total)
    local percent = model.percent(ratio * 100)
    return {
        available = true,
        used = used,
        total = total,
        free = free,
        free_available = free_available,
        ratio = ratio,
        percent = percent,
        text = format_percent(percent),
        used_text = model.bytes(used),
        total_text = model.bytes(total),
        free_text = model.bytes(free),
        state = percent >= 90 and "high" or "normal",
        icon = "drive-harddisk",
    }
end

-- Busiest awake graphics adapter when reported.
--   available  whether the system service is serving state
--   present    whether a GPU utilization reading is present
--   state      "unavailable", "absent", "normal" or "high"
function model.gpu()
    local service_ready = ready()
    local gpu_value = service_ready and optional_non_negative(system.gpu) or nil
    if gpu_value == nil then
        return {
            available = service_ready,
            present = false,
            percent = 0,
            ratio = 0,
            text = "",
            temperature = nil,
            memory_available = false,
            memory_used = 0,
            memory_total = 0,
            memory_ratio = 0,
            memory_percent = 0,
            memory_used_text = "",
            memory_total_text = "",
            state = service_ready and "absent" or "unavailable",
            icon = "video-display",
        }
    end
    local percent = model.percent(gpu_value)
    local mem_total_opt = optional_non_negative(system.gpu_memory_total)
    local mem_available = mem_total_opt ~= nil and mem_total_opt > 0
    local mem_total = mem_available and mem_total_opt or 0
    local mem_used = mem_available and non_negative(system.gpu_memory_used) or 0
    local mem_ratio = model.ratio(mem_used, mem_total)
    local mem_percent = model.percent(mem_ratio * 100)
    return {
        available = true,
        present = true,
        percent = percent,
        ratio = model.ratio(gpu_value, 100),
        text = format_percent(percent),
        temperature = finite(system.gpu_temperature),
        memory_available = mem_available,
        memory_used = mem_used,
        memory_total = mem_total,
        memory_ratio = mem_ratio,
        memory_percent = mem_percent,
        memory_used_text = mem_available and model.bytes(mem_used) or "",
        memory_total_text = mem_available and model.bytes(mem_total) or "",
        state = percent >= 95 and "high" or "normal",
        icon = "video-display",
    }
end

-- Network throughput and recent transfer history.
-- `opts` is forwarded to `rate()` (for example `{ bits = true }`).
function model.network(opts)
    if not ready() then
        return {
            available = false,
            rx = 0,
            tx = 0,
            rx_text = "",
            tx_text = "",
            history = {},
            rx_peak = 0,
            tx_peak = 0,
            rx_peak_text = "",
            tx_peak_text = "",
            state = "unavailable",
        }
    end
    local rx = non_negative(system.net_rx)
    local tx = non_negative(system.net_tx)
    local history = {}
    local rx_peak, tx_peak = 0, 0
    if type(system.net_history) == "table" then
        for _, sample in system.net_history do
            if type(sample) == "table" then
                local s_rx = non_negative(sample.rx)
                local s_tx = non_negative(sample.tx)
                if s_rx > rx_peak then
                    rx_peak = s_rx
                end
                if s_tx > tx_peak then
                    tx_peak = s_tx
                end
                history[#history + 1] = {
                    uptime = non_negative(sample.uptime),
                    rx = s_rx,
                    tx = s_tx,
                }
            end
        end
    end
    return {
        available = true,
        rx = rx,
        tx = tx,
        rx_text = model.rate(rx, opts),
        tx_text = model.rate(tx, opts),
        history = history,
        rx_peak = rx_peak,
        tx_peak = tx_peak,
        rx_peak_text = model.rate(rx_peak, opts),
        tx_peak_text = model.rate(tx_peak, opts),
        state = (rx > 0 or tx > 0) and "active" or "idle",
    }
end

-- Uptime since boot as broken-down components.
function model.uptime()
    if not ready() then
        return {
            available = false,
            days = 0,
            hours = 0,
            minutes = 0,
            seconds = 0,
            total_hours = 0,
            total_seconds = 0,
            state = "unavailable",
            icon = "clock",
        }
    end
    local parts = model.uptime_parts(system.uptime)
    parts.available = true
    parts.state = "normal"
    parts.icon = "clock"
    return parts
end

-- Complete system snapshot composing every focused reader.
function model.snapshot(opts)
    local is_ready = ready()
    return {
        available = is_ready,
        state = is_ready and "ready" or "unavailable",
        cpu = model.cpu(),
        memory = model.memory(),
        disk = model.disk(),
        gpu = model.gpu(),
        network = model.network(opts),
        uptime = model.uptime(),
    }
end

return model
