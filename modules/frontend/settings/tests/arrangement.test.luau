local test = require("mesh.test")

-- The owner's layout: two 4K panels side by side, a laptop panel below them
-- with a small gap.
local OWNER = {
    { name = "DP-1", description = "Left 4K", width = 3840, height = 2160, logical_width = 3840, logical_height = 2160, refresh = 60.0, scale = 1.0, x = 6580, y = -373, focused = true, vrr = false, hdr = false, modes = {} },
    { name = "DP-2", description = "Right 4K", width = 3840, height = 2160, logical_width = 3840, logical_height = 2160, refresh = 60.0, scale = 1.0, x = 10420, y = -373, focused = false, vrr = false, hdr = false, modes = {} },
    { name = "eDP-2", description = "Laptop", width = 2880, height = 1800, logical_width = 2880, logical_height = 1800, refresh = 120.0, scale = 1.0, x = 7108, y = 1865, focused = false, vrr = false, hdr = false, modes = {} },
}

local function mount(h, options)
    options = options or {}
    local ui = h.mount({
        services = { ["mesh.display"] = { available = true, outputs = options.outputs or OWNER } },
        settings = options.settings,
        width = 900,
        output = { width = 1400, height = 900 },
    })
    ui:all({ role = "tab" })[4]:click()
    h.advance(300)
    return ui
end

local function monitor(ui, name)
    for _, el in ui:all({ role = "button" }) do
        if el.name:find(name .. " ", 1, true) == 1 and not el.name:find("@", 1, true) then return el end
    end
    error("no monitor named " .. name)
end

local function layout_calls(ui)
    local found = {}
    for _, call in ui:calls("mesh.display") do
        if call.method == "set_layout" then found[#found + 1] = call end
    end
    return found
end

local function positions(call)
    local by_name = {}
    for _, entry in call.args.positions do by_name[entry.name] = { entry.x, entry.y } end
    return by_name
end

test("each monitor is drawn at its place relative to the others", function(h)
    local ui = mount(h)
    local dp1, dp2, edp = monitor(ui, "DP-1"), monitor(ui, "DP-2"), monitor(ui, "eDP-2")
    h.expect(dp1.rect.y).equals(dp2.rect.y)
    h.expect(dp2.rect.x).above(dp1.rect.x + dp1.rect.width - 1)
    h.expect(edp.rect.y).above(dp1.rect.y + dp1.rect.height - 1)
    h.expect(math.abs(dp1.rect.width - dp2.rect.width)).below(2)
    h.expect(ui:text()).contains("3840×2160").contains("2880×1800").contains("Arrange monitors")
    h.expect(ui:diagnostics()).count(0)
end)

test("arrow up closes the gap under the left panel without moving the others", function(h)
    local ui = mount(h)
    monitor(ui, "eDP-2"):press("ArrowUp")
    h.advance(100)
    local calls = layout_calls(ui)
    h.expect(calls).count(1)
    local at = positions(calls[1])
    h.expect(at["eDP-2"]).equals({ 7108, 1787 })
    h.expect(at["DP-1"]).equals({ 6580, -373 })
    h.expect(at["DP-2"]).equals({ 10420, -373 })
    h.expect(ui:text()).contains("eDP-2 is now below DP-1")
end)

test("arrow right slides the laptop along the underside of the panels", function(h)
    local ui = mount(h)
    monitor(ui, "eDP-2"):press("ArrowRight")
    h.advance(100)
    local at = positions(layout_calls(ui)[1])
    h.expect(at["eDP-2"]).equals({ 7540, 1787 })
end)

test("the move buttons act on the selected monitor", function(h)
    local ui = mount(h)
    h.expect(ui:find({ role = "button", name = "Move right" }).disabled).equals(false)
    monitor(ui, "eDP-2"):click()
    h.advance(50)
    ui:find({ role = "button", name = "Move up" }):click()
    h.advance(100)
    local calls = layout_calls(ui)
    h.expect(calls).count(1)
    h.expect(positions(calls[1])["eDP-2"]).equals({ 7108, 1787 })
end)

test("a lone monitor has nowhere to move: buttons are disabled and keys send nothing", function(h)
    local ui = mount(h, { outputs = { OWNER[1] } })
    h.expect(ui:find({ role = "button", name = "Move left" }).disabled).equals(true)
    h.expect(ui:find({ role = "button", name = "Move down" }).disabled).equals(true)
    monitor(ui, "DP-1"):press("ArrowLeft")
    h.advance(100)
    h.expect(layout_calls(ui)).count(0)
    h.expect(ui:text()).contains("DP-1 has nowhere further to go that way")
end)

test("scaled monitors are laid out by their logical size", function(h)
    local scaled = {
        { name = "A", description = "A", width = 3840, height = 2160, logical_width = 1920, logical_height = 1080, refresh = 60.0, scale = 2.0, x = 0, y = 0, focused = true, vrr = false, hdr = false, modes = {} },
        { name = "B", description = "B", width = 1920, height = 1080, logical_width = 1920, logical_height = 1080, refresh = 60.0, scale = 1.0, x = 1920, y = 300, focused = false, vrr = false, hdr = false, modes = {} },
    }
    local ui = mount(h, { outputs = scaled })
    local a, b = monitor(ui, "A"), monitor(ui, "B")
    h.expect(a.rect.width).equals(b.rect.width)
    monitor(ui, "B"):press("ArrowUp")
    h.advance(100)
    h.expect(positions(layout_calls(ui)[1])["B"]).equals({ 1920, 0 })
end)

test("making a monitor primary writes shell.outputs.primary", function(h)
    local ui = mount(h)
    monitor(ui, "DP-2"):click()
    h.advance(50)
    ui:find({ role = "button", name = "Make DP-2 primary" }):click()
    h.advance(300)
    local writes = {}
    for _, call in ui:calls("mesh.settings") do
        if call.method == "set_output_preference" then writes[#writes + 1] = call end
    end
    h.expect(writes).count(1)
    h.expect(writes[1].args.key).equals("primary")
    h.expect(writes[1].args.value).equals("DP-2")
    h.expect(ui:find({ role = "radio", name = "DP-2" }).checked).equals(true)
    h.expect(ui:find({ role = "radio", name = "DP-1" }).checked).equals(false)
    h.expect(ui:text()).contains("DP-2 is now the primary display")
end)

test("the primary selector picks any output and the badge follows", function(h)
    local ui = mount(h)
    ui:find({ role = "radio", name = "eDP-2" }):click()
    h.advance(300)
    h.expect(ui:find({ role = "radio", name = "eDP-2" }).checked).equals(true)
    ui:find({ role = "radio", name = "DP-1" }):click()
    h.advance(300)
    h.expect(ui:find({ role = "radio", name = "DP-1" }).checked).equals(true)
    h.expect(ui:find({ role = "radio", name = "eDP-2" }).checked).equals(false)
end)

test("the page follows the shell's language", function(h)
    local ui = mount(h, { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:text()).contains("Usporiadanie monitorov").contains("Hlavný displej")
end)

test("dragging eDP-2 upward snaps flush under DP-1 via set_layout", function(h)
    local ui = mount(h)
    monitor(ui, "eDP-2"):drag_by(0, -10)
    h.advance(100)
    local calls = layout_calls(ui)
    h.expect(calls).count(1)
    local at = positions(calls[1])
    h.expect(at["eDP-2"]).equals({ 7108, 1787 })
    h.expect(at["DP-1"]).equals({ 6580, -373 })
    h.expect(at["DP-2"]).equals({ 10420, -373 })
    h.expect(ui:text()).contains("eDP-2 is now below DP-1")
end)

test("a short drag under drag slop selects the monitor without moving it", function(h)
    local ui = mount(h)
    monitor(ui, "DP-2"):drag_by(2, 0)
    h.advance(100)
    h.expect(layout_calls(ui)).count(0)
    h.expect(monitor(ui, "DP-2").pressed).equals(true)
    h.expect(ui:find({ role = "button", name = "Make DP-2 primary" }).disabled).equals(false)
end)

test("dragging eDP-2 horizontally slides it along the bottom without overlap", function(h)
    local ui = mount(h)
    monitor(ui, "eDP-2"):drag_by(120, 0)
    h.advance(100)
    local calls = layout_calls(ui)
    h.expect(calls).count(1)
    local at = positions(calls[1])
    h.expect(at["eDP-2"][1]).above(7108)
    h.expect(at["eDP-2"][2]).equals(1787)
    h.expect(at["DP-1"]).equals({ 6580, -373 })
    h.expect(at["DP-2"]).equals({ 10420, -373 })
end)

test("a missing primary display resolves to the connected monitor at the origin", function(h)
    local rows = { table.clone(OWNER[1]), table.clone(OWNER[2]) }
    rows[1].x, rows[1].y = -3840, 0
    rows[2].x, rows[2].y = 0, 0
    local ui = mount(h, { outputs = rows, settings = { shell = { outputs = { primary = "eDP-2" } } } })
    h.expect(ui:find({ role = "radio", name = "DP-2" }).checked).equals(true)
    h.expect(ui:find({ role = "radio", name = "DP-1" }).checked).equals(false)
    h.expect(ui:diagnostics()).count(0)
end)
