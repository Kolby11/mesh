local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.brightness@>=1.0" then
            if service == nil then
                error("service unavailable")
            end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/brightness/model")
    require = real_require
    assert(ok, result)
    return result
end

test("unavailable service returns safe defaults and rejects writes", function(h)
    local brightness = load_with({ available = false, level = 70 })
    h.expect(brightness.level()).equals({
        available = false,
        percent = 0,
        state = "unavailable",
        icon = "display-brightness-medium",
        text = "",
    })
    h.expect(brightness.set(50)).equals(false)
    h.expect(brightness.set_async(50)).equals(nil)
    h.expect(brightness.nudge(10)).equals(false)
    h.expect(brightness.step(1)).equals(false)
end)

test("level normalizes percentage and selects semantic icons", function(h)
    local svc = { available = true, level = 0 }
    local brightness = load_with(svc)
    h.expect(brightness.level().icon).equals("display-brightness-off")

    svc.level = 25.4
    local low = brightness.level()
    h.expect(low.available).equals(true)
    h.expect(low.percent).equals(25)
    h.expect(low.state).equals("normal")
    h.expect(low.icon).equals("display-brightness-low")

    svc.level = 50
    h.expect(brightness.level().icon).equals("display-brightness-medium")

    svc.level = 85
    h.expect(brightness.level().icon).equals("display-brightness-high")
end)

test("set, set_async, nudge, and step dispatch clamped levels", function(h)
    local calls = {}
    local pending_handle = { await = function() return { status = "ok" } end }
    local svc = {
        available = true,
        level = 50,
        set = function(level)
            calls[#calls + 1] = level
            return pending_handle
        end,
    }
    local brightness = load_with(svc)

    h.expect(brightness.set(120)).equals(true)
    h.expect(brightness.set_async(34.6)).equals(pending_handle)
    -- Rapid nudges build on the last written level while svc.level has not moved.
    h.expect(brightness.nudge(10)).equals(true)
    h.expect(brightness.step(-1, 5)).equals(true)
    h.expect(brightness.step(0, 5)).equals(false)

    h.expect(calls).equals({ 100, 35, 45, 40 })
end)
