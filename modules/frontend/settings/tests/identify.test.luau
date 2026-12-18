local test = require("mesh.test")

local function output(name, description, x)
    return { name = name, description = description, width = 3840, height = 2160, logical_width = 3840, logical_height = 2160,
        refresh = 60.0, scale = 1.0, transform = 0, x = x, y = 0, focused = false, vrr = false, hdr = false, modes = {} }
end

local function mount(h)
    local ui = h.mount({
        services = { ["mesh.display"] = { available = true, outputs = {
            output("DP-1", "Dell U2723QE", 0),
            output("DP-2", "HP U32 4K HDR", 3840),
            output("eDP-2", "Panel", 7680),
        } } },
        width = 900,
        output = { width = 1400, height = 900 },
    })
    ui:all({ role = "tab" })[4]:click()
    h.advance(300)
    return ui
end

local SURFACE = "@mesh/monitor-identify"

local function requests(ui, action)
    local found = {}
    for _, request in ui:surface_requests(action) do
        if request.surface == SURFACE then found[#found + 1] = request end
    end
    return found
end

test("the tiles carry the same numbers as the identify overlay", function(h)
    local ui = mount(h)
    for _, number in ipairs({ "1", "2", "3" }) do
        h.expect(ui:query({ class = "monitor-number", text = number, hidden = true })).exists()
    end
    h.expect(ui:find({ role = "button", name = "DP-2 3840×2160" }).attrs["aria-label"]).equals("DP-2, 3840×2160, #2")
end)

test("Identify shows the overlay on every output and hides it after three seconds", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "Identify monitors" }):click()
    h.advance(50)
    h.expect(requests(ui, "show")).count(1)
    h.expect(requests(ui, "hide")).count(0)
    h.expect(ui:text()).contains("Showing each monitor's number on its screen.")
    h.advance(2800)
    h.expect(requests(ui, "hide")).count(0)
    h.advance(400)
    h.expect(requests(ui, "hide")).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

test("pressing Identify again restarts the timeout", function(h)
    local ui = mount(h)
    local button = ui:find({ role = "button", name = "Identify monitors" })
    button:click()
    h.advance(2000)
    button:click()
    h.advance(2000)
    h.expect(requests(ui, "hide")).count(0)
    h.advance(1200)
    h.expect(requests(ui, "hide")).count(1)
end)

test("selecting a tile dismisses the overlay", function(h)
    local ui = mount(h)
    ui:find({ role = "button", name = "Identify monitors" }):click()
    h.advance(100)
    ui:find({ role = "button", name = "DP-2 3840×2160" }):click()
    h.advance(100)
    h.expect(requests(ui, "hide")).count(1)
end)
