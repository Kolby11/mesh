local test = require("mesh.test")

local GIB = 1073741824

local function reading(step)
    local cpu, net = {}, {}
    for index = 1, 40 do
        cpu[index] = (index * 37 + step * 53) % 100
        net[index] = { uptime = index * 2, rx = (index * 7919 + step * 104729) % 900000, tx = (index * 3571 + step * 7919) % 90000 }
    end
    return {
        cpu = 10 + step * 7 % 80, cpu_history = cpu, net_history = net,
        net_rx = net[40].rx, net_tx = net[40].tx, memory_used = 8 * GIB, memory_total = 16 * GIB,
    }
end

local function mount(h, state)
    local ui = h.mount({ services = { ["mesh.system"] = state or reading(0) }, output = { width = 1920, height = 1080 } })
    h.advance(1000)
    return ui
end

local function values(ui, class)
    local list = {}
    for value in string.gmatch(ui:find({ class = class, hidden = true }).attrs.values, "%S+") do
        list[#list + 1] = tonumber(value)
    end
    return list
end

test("the charts plot the newest samples", function(h)
    local state = reading(0)
    state.cpu_history = { 0, 50, 100 }
    state.net_history = { { uptime = 2, rx = 800, tx = 0 }, { uptime = 4, rx = 400, tx = 200 } }
    local ui = mount(h, state)
    local load = values(ui, "bars")
    h.expect(load).count(3)
    h.expect(math.abs(load[1] * 48 - 2)).below(0.01)
    h.expect(math.abs(load[3] * 48 - 46)).below(0.01)
    h.expect(ui:find({ class = "bars", hidden = true }).rect.width).equals(16)
    h.expect(values(ui, "rx")).equals({ 1, 0.5 })
    h.expect(values(ui, "tx")).equals({ 0.0625, 0.25 })
    h.service("mesh.system", reading(1))
    h.expect(values(ui, "bars")).count(28)
    h.expect(values(ui, "rx")).count(30)
    h.expect(ui:diagnostics()).count(0)
end)

test("pausing marks the inspected transfer sample", function(h)
    local ui = mount(h)
    h.expect(ui:all({ class = "inspected", hidden = true })).count(0)
    ui:find({ ref = "toggleTransferHistory" }):click()
    ui:find({ ref = "previousTransferSample" }):click()
    h.advance(300)
    h.expect(ui:text()).contains("Sample 29 of 30")
    local marks = ui:all({ class = "inspected", hidden = true })
    h.expect(marks).count(2)
    local trace = ui:find({ class = "rx", hidden = true }).rect
    h.expect(marks[1].rect.x - trace.x).equals(28 * 4)
    h.expect(marks[1].rect.y + marks[1].rect.height).equals(trace.y + trace.height)
    h.expect(marks[1].rect.height).equals(values(ui, "rx")[29] * 16)
    ui:find({ ref = "toggleTransferHistory" }):click()
    h.expect(ui:all({ class = "inspected", hidden = true })).count(0)
end)

test("a system reading repaints without rebuilding the instruments", function(h)
    local ui = mount(h)
    local step = 0
    local m = ui:measure("system reading", function()
        step += 1
        h.service("mesh.system", reading(step))
    end)
    h.expect(m.stages_ms.tree_build).equals(nil)
    h.expect(m.frames.max).below(4)
end)
