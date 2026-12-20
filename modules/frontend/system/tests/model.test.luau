local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.system@>=1.0" then
            if service == nil then
                error("service unavailable")
            end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/system/model")
    require = real_require
    assert(ok, result)
    return result
end

test("pure formatters guard nil, non-numbers, NaN, infinities and negatives", function(h)
    local system = load_with(nil)

    h.expect(system.percent(nil)).equals(0)
    h.expect(system.percent("abc")).equals(0)
    h.expect(system.percent(0 / 0)).equals(0)
    h.expect(system.percent(math.huge)).equals(0)
    h.expect(system.percent(-math.huge)).equals(0)
    h.expect(system.percent(-5)).equals(0)
    h.expect(system.percent(42.6)).equals(43)
    h.expect(system.percent(140)).equals(100)

    h.expect(system.ratio(nil, 100)).equals(0)
    h.expect(system.ratio(50, 0)).equals(0)
    h.expect(system.ratio(50, -10)).equals(0)
    h.expect(system.ratio(0 / 0, 100)).equals(0)
    h.expect(system.ratio(25, 100)).equals(0.25)
    h.expect(system.ratio(200, 100)).equals(1)

    h.expect(system.bytes(nil)).equals("0 B")
    h.expect(system.bytes(0 / 0)).equals("0 B")
    h.expect(system.bytes(math.huge)).equals("0 B")
    h.expect(system.bytes(-10)).equals("0 B")
    h.expect(system.bytes(512)).equals("512 B")
    h.expect(system.bytes(1536)).equals("1.5 KiB")
    h.expect(system.bytes(1024 * 1024 * 1024 * 16)).equals("16.0 GiB")
    h.expect(system.bytes(1500, { decimal = true })).equals("1.5 KB")

    h.expect(system.rate(nil)).equals("0 B/s")
    h.expect(system.rate(0.5)).equals("<1 B/s")
    h.expect(system.rate(2048)).equals("2.0 KiB/s")
    h.expect(system.rate(125000, { bits = true })).equals("1.0 Mbit/s")
    h.expect(system.rate(1500, { decimal = true })).equals("1.5 KB/s")

    h.expect(system.uptime_parts(nil)).equals({
        days = 0,
        hours = 0,
        minutes = 0,
        seconds = 0,
        total_hours = 0,
        total_seconds = 0,
    })
    h.expect(system.uptime_parts(90061.8)).equals({
        days = 1,
        hours = 1,
        minutes = 1,
        seconds = 1,
        total_hours = 25,
        total_seconds = 90061,
    })
end)

test("unavailable service returns safe defaults across all readers", function(h)
    local system = load_with({ available = false, cpu = 80 })
    local snap = system.snapshot()
    h.expect(snap.available).equals(false)
    h.expect(snap.state).equals("unavailable")
    h.expect(snap.cpu.available).equals(false)
    h.expect(snap.cpu.text).equals("")
    h.expect(snap.memory.available).equals(false)
    h.expect(snap.memory.swap_available).equals(false)
    h.expect(snap.disk.available).equals(false)
    h.expect(snap.gpu.available).equals(false)
    h.expect(snap.gpu.present).equals(false)
    h.expect(snap.gpu.state).equals("unavailable")
    h.expect(snap.network.available).equals(false)
    h.expect(snap.uptime.available).equals(false)
end)

test("focused readers normalize required and optional fields safely", function(h)
    local GIB = 1024 * 1024 * 1024
    local system = load_with({
        available = true,
        cpu = 37.6,
        cpu_frequency_mhz = 3450,
        cpu_history = { 10, 0 / 0, 120, -5 },
        memory_used = 8 * GIB,
        memory_total = 16 * GIB,
        swap_used = 1 * GIB,
        swap_total = 4 * GIB,
        disk_used = 100 * GIB,
        disk_total = 500 * GIB,
        disk_available = 380 * GIB,
        temperature = 62.5,
        gpu = nil,
        net_rx = 2048,
        net_tx = 0,
        net_history = {
            { uptime = 100, rx = 1024, tx = 512 },
            { uptime = 102, rx = 4096, tx = 256 },
        },
        uptime = 7325,
    })

    local cpu = system.cpu()
    h.expect(cpu.available).equals(true)
    h.expect(cpu.percent).equals(38)
    h.expect(cpu.frequency_mhz).equals(3450)
    h.expect(cpu.frequency_ghz).equals(3.45)
    h.expect(cpu.temperature).equals(62.5)
    h.expect(cpu.history).equals({ 10, 0, 100, 0 })
    h.expect(cpu.state).equals("normal")

    local mem = system.memory()
    h.expect(mem.percent).equals(50)
    h.expect(mem.used_text).equals("8.0 GiB")
    h.expect(mem.total_text).equals("16.0 GiB")
    h.expect(mem.swap_available).equals(true)
    h.expect(mem.swap_percent).equals(25)

    local disk = system.disk()
    h.expect(disk.percent).equals(20)
    h.expect(disk.free).equals(380 * GIB)
    h.expect(disk.free_available).equals(380 * GIB)

    local gpu = system.gpu()
    h.expect(gpu.available).equals(true)
    h.expect(gpu.present).equals(false)
    h.expect(gpu.state).equals("absent")

    local net = system.network()
    h.expect(net.rx_text).equals("2.0 KiB/s")
    h.expect(net.rx_peak).equals(4096)
    h.expect(net.tx_peak).equals(512)
    h.expect(net.state).equals("active")

    local up = system.uptime()
    h.expect(up.total_hours).equals(2)
    h.expect(up.minutes).equals(2)
    h.expect(up.seconds).equals(5)

    local prev_mesh = mesh
    mesh = { locale = { format_percent = function(v) return tostring(v) .. " %" end } }
    local localized = system.cpu()
    mesh = prev_mesh
    h.expect(localized.text).equals("38 %")
end)

test("gpu reader exposes utilization, temperature and VRAM when present", function(h)
    local GIB = 1024 * 1024 * 1024
    local system = load_with({
        available = true,
        gpu = 96.2,
        gpu_temperature = 78,
        gpu_memory_used = 6 * GIB,
        gpu_memory_total = 12 * GIB,
    })
    local gpu = system.gpu()
    h.expect(gpu.present).equals(true)
    h.expect(gpu.percent).equals(96)
    h.expect(gpu.state).equals("high")
    h.expect(gpu.temperature).equals(78)
    h.expect(gpu.memory_available).equals(true)
    h.expect(gpu.memory_percent).equals(50)
    h.expect(gpu.memory_used_text).equals("6.0 GiB")
end)
