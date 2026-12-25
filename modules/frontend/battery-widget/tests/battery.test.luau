local test = require("mesh.test")

-- A laptop battery as UPower reports it; tests override the fields they vary.
local function battery(fields)
    local state = {
        level = 64,
        charging = false,
        time_remaining_minutes = 135,
        time_to_full_minutes = 0,
        power_draw_watts = 7.5,
        energy_full_watt_hours = 50,
        health_percent = 91.2,
    }
    for key, value in fields or {} do
        state[key] = value
    end
    return { services = { ["mesh.power"] = state } }
end

local function widget(ui)
    return ui:find({ class = "battery-widget" })
end

local function glyph(ui)
    return ui:find({ class = "battery-glyph" }).attrs.name
end

-- Mounted alone, the widget is narrower than its 720px container rule, so the
-- value text is not displayed and is read from the element's content.
local function value(ui)
    return ui:find({ class = "battery-value", hidden = true }).attrs.content
end

test("a discharging battery names its level, estimate, draw and health", function(h)
    local ui = h.mount(battery())
    local w = widget(ui)
    h.expect(w.name).equals("Battery 64%. Discharging. Time to empty: 2h, 15m. Health: 91.2%.")
    h.expect(w.attrs.title).contains("Time to empty: 2h, 15m").contains("Discharging: 7.50W").contains("Health: 91.2%")
    h.expect(value(ui)).equals("64%")
    h.expect(glyph(ui)).equals("battery-low")
    h.expect(ui:diagnostics()).count(0)
end)

test("a charging battery shows the time to full and the charge rate", function(h)
    local ui = h.mount(battery({ level = 42, charging = true, time_remaining_minutes = 0, time_to_full_minutes = 45, power_draw_watts = 30 }))
    local w = widget(ui)
    h.expect(w.name).contains("Battery 42%").contains("Charging").contains("Time to full: 45m").lacks("Discharging")
    h.expect(w.attrs.title).contains("Charging: 30.00W").lacks("Time to empty")
end)

test("plugging in switches the estimate from empty to full", function(h)
    local ui = h.mount(battery({ time_to_full_minutes = 60 }))
    h.expect(widget(ui).name).contains("Time to empty: 2h, 15m")
    h.service("mesh.power", { charging = true })
    h.expect(widget(ui).name).contains("Time to full: 1h").lacks("Time to empty")
end)

test("the glyph follows the level from empty to full", function(h)
    local ui = h.mount(battery({ level = 100 }))
    h.expect(glyph(ui)).equals("battery-full")
    h.expect(value(ui)).equals("100%")
    local expected = { [80] = "battery-good", [50] = "battery-low", [25] = "battery-caution", [4] = "battery-empty" }
    for level, icon in expected do
        h.service("mesh.power", { level = level })
        h.expect(glyph(ui)).equals(icon)
        h.expect(value(ui)).equals(`{level}%`)
    end
end)

test("unknown estimates, draw and health read as dashes", function(h)
    local ui = h.mount(battery({ level = 3, time_remaining_minutes = 0, power_draw_watts = 0, health_percent = 0 }))
    h.expect(widget(ui).name).equals("Battery 3%. Discharging. Time to empty: --. Health: --.")
    h.expect(widget(ui).attrs.title).contains("Discharging: --")
end)

test("a machine without a battery does not claim 0%", function(h)
    local ui = h.mount(battery({ level = 0, energy_full_watt_hours = 0, time_remaining_minutes = 0, power_draw_watts = 0, health_percent = 0 }))
    h.expect(value(ui)).equals("N/A")
    h.expect(widget(ui).name).lacks("0%")
end)

test("without a power service the widget reads N/A", function(h)
    local ui = h.mount()
    h.expect(value(ui)).equals("N/A")
    h.expect(widget(ui).name).contains("Battery N/A")
    h.expect(glyph(ui)).equals("battery-empty")
end)

test("a level tick repaints without rebuilding the widget", function(h)
    local ui = h.mount(battery())
    -- Let the transitions a mount starts finish; they add a frame of their own.
    h.advance(500)
    local level = 64
    local m = ui:measure("level tick", function()
        level = if level == 64 then 63 else 64
        h.service("mesh.power", { level = level })
    end)
    h.expect(m.frames.max).equals(1)
    h.expect(m.stages_ms.tree_build).equals(nil)
end)
