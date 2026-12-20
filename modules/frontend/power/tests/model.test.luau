local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.power@>=1.0" then
            if service == nil then
                error("service unavailable")
            end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/power/model")
    require = real_require
    assert(ok, result)
    return result
end

test("unavailable or missing service reports safe defaults", function(h)
    local power = load_with({ available = false, level = 80, charging = true })
    h.expect(power.battery()).equals({
        available = false,
        present = false,
        percent = 0,
        charging = false,
        low = false,
        critical = false,
        state = "unavailable",
        icon = "battery-caution",
        text = "",
        minutes = 0,
        watts = 0,
        health = 0,
    })

    local missing = load_with(nil)
    h.expect(missing.battery().available).equals(false)
    h.expect(missing.battery().state).equals("unavailable")
end)

test("available service with no battery reports absent state", function(h)
    local power = load_with({
        available = true,
        level = 0,
        charging = false,
        energy_full_watt_hours = 0,
    })
    local bat = power.battery()
    h.expect(bat.available).equals(true)
    h.expect(bat.present).equals(false)
    h.expect(bat.state).equals("absent")
    h.expect(bat.text).equals("")
end)

test("discharging, low, critical, and charging states report rounded metrics", function(h)
    local svc = {
        available = true,
        level = 64.6,
        charging = false,
        time_remaining_minutes = 125.4,
        time_to_full_minutes = 0,
        power_draw_watts = 11.5,
        energy_full_watt_hours = 52,
        health_percent = 94,
    }
    local power = load_with(svc)

    local bat = power.battery()
    h.expect(bat.available).equals(true)
    h.expect(bat.present).equals(true)
    h.expect(bat.percent).equals(65)
    h.expect(bat.charging).equals(false)
    h.expect(bat.low).equals(false)
    h.expect(bat.critical).equals(false)
    h.expect(bat.state).equals("discharging")
    h.expect(bat.icon).equals("battery-good")
    h.expect(bat.minutes).equals(125)
    h.expect(bat.watts).equals(11.5)
    h.expect(bat.health).equals(94)

    svc.level = 5
    local critical = power.battery()
    h.expect(critical.low).equals(true)
    h.expect(critical.critical).equals(true)
    h.expect(critical.icon).equals("battery-caution")

    svc.charging = true
    svc.time_to_full_minutes = 42.6
    local charging = power.battery()
    h.expect(charging.low).equals(false)
    h.expect(charging.critical).equals(false)
    h.expect(charging.state).equals("charging")
    h.expect(charging.icon).equals("battery-full-charging")
    h.expect(charging.minutes).equals(43)
end)
