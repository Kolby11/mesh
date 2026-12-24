local test = require("mesh.test")

local function output(name, description, x)
    return { name = name, description = description, width = 3840, height = 2160, logical_width = 3840, logical_height = 2160,
        refresh = 60.0, scale = 1.0, transform = 0, x = x, y = 0, focused = false, vrr = false, hdr = false, modes = {} }
end

local function outputs()
    return {
        output("DP-1", "Dell U2723QE", 0),
        output("DP-2", "HP U32 4K HDR", 3840),
        output("eDP-2", "", 7680),
    }
end

-- The overlay is `aria-hidden`, so `ui:text()` leaves its text out.
local function shown(ui)
    local list = {}
    for _, node in ui:all({ tag = "text", hidden = true }) do
        list[#list + 1] = node.attrs.content
    end
    return list
end

local function mount(h, connector)
    return h.mount({
        services = { ["mesh.display"] = { available = true, outputs = outputs() } },
        connector = connector,
        output = { width = 1920, height = 1080 },
    })
end

test("each instance shows its own number, connector and model", function(h)
    local ui = mount(h, "DP-2")
    h.expect(shown(ui)).contains("2").contains("DP-2").contains("HP U32 4K HDR")
    h.expect(shown(ui)).lacks("DP-1")
    h.expect(ui:diagnostics()).count(0)
end)

test("the number is the output's place in the display list", function(h)
    local ui = mount(h, "eDP-2")
    h.expect(shown(ui)).contains("3").contains("eDP-2").contains("Display")
end)

test("an output the provider does not list takes its number from the shell", function(h)
    local ui = mount(h, "HDMI-A-1")
    h.expect(shown(ui)[1]).equals("1")
    h.expect(shown(ui)[2]).equals("HDMI-A-1")
end)

test("a number follows the provider's order when outputs change", function(h)
    local ui = mount(h, "DP-2")
    local reordered = outputs()
    reordered[1], reordered[2] = reordered[2], reordered[1]
    h.service("mesh.display", { outputs = reordered })
    h.advance(100)
    h.expect(shown(ui)).contains("1").contains("HP U32 4K HDR")
end)

test("the overlay is decorative and takes no pointer input", function(h)
    local ui = mount(h, "DP-1")
    h.expect(ui:all({ role = "button" })).count(0)
    h.expect(ui:all({ role = "text-input" })).count(0)
end)

test("disabled outputs are skipped when numbering", function(h)
    local list = outputs()
    list[2].disabled = true
    local ui = h.mount({
        services = { ["mesh.display"] = { available = true, outputs = list } },
        connector = "eDP-2",
        output = { width = 1920, height = 1080 },
    })
    h.expect(shown(ui)).contains("2").contains("eDP-2").lacks("3")
    h.expect(ui:diagnostics()).count(0)
end)
