local test = require("mesh.test")

local function output(name, w, h, x, y, transform)
    local turned = transform % 2 == 1
    return { name = name, description = name, width = w, height = h, logical_width = turned and h or w, logical_height = turned and w or h,
        refresh = 60.0, scale = 1.0, transform = transform, x = x, y = y, focused = false, vrr = false, hdr = false, modes = {} }
end

local function owner(dp2_transform)
    return {
        output("DP-1", 3840, 2160, 6580, -373, 0),
        output("DP-2", 3840, 2160, 10420, -373, dp2_transform or 0),
        output("eDP-2", 2880, 1800, 7108, 1865, 0),
    }
end

local function mount(h, outputs, settings)
    local ui = h.mount({
        services = { ["mesh.display"] = { available = true, outputs = outputs or owner() } },
        settings = settings,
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

local function calls(ui, method)
    local found = {}
    for _, call in ui:calls("mesh.display") do
        if call.method == method then found[#found + 1] = call end
    end
    return found
end

local function choose(ui, h, name, label)
    monitor(ui, name):click()
    h.advance(50)
    ui:find({ role = "radio", name = label }):click()
    h.advance(100)
end

test("the orientation choices follow the selected monitor", function(h)
    local ui = mount(h, owner(1))
    h.expect(ui:text()).contains("Orientation of DP-1")
    h.expect(ui:find({ role = "radio", name = "Landscape" }).checked).equals(true)
    monitor(ui, "DP-2"):click()
    h.advance(50)
    h.expect(ui:find({ role = "radio", name = "Portrait (90°)" }).checked).equals(true)
    h.expect(ui:find({ role = "radio", name = "Landscape" }).checked).equals(false)
    h.expect(ui:diagnostics()).count(0)
end)

test("a portrait monitor is drawn tall with swapped resolution", function(h)
    local ui = mount(h, owner(1))
    local dp1, dp2 = monitor(ui, "DP-1"), monitor(ui, "DP-2")
    h.expect(dp2.rect.height).above(dp2.rect.width)
    h.expect(dp1.rect.width).above(dp1.rect.height)
    local expected = 3840 / 2160
    h.expect(math.abs(dp2.rect.height / dp2.rect.width - expected)).below(0.15)
    h.expect(ui:text()).contains("2160×3840")
end)

test("choosing portrait calls set_transform and opens the revert prompt", function(h)
    local ui = mount(h)
    choose(ui, h, "DP-2", "Portrait (90°)")
    local sent = calls(ui, "set_transform")
    h.expect(sent).count(1)
    h.expect(sent[1].args.name).equals("DP-2")
    h.expect(sent[1].args.transform).equals(1)
    h.expect(ui:text()).contains("Keep DP-2 in Portrait (90°)? Reverting in 15 s.")
    h.expect(ui:find({ role = "button", name = "Keep" })).exists()
end)

test("choosing the current orientation sends nothing", function(h)
    local ui = mount(h)
    choose(ui, h, "DP-2", "Landscape")
    h.expect(calls(ui, "set_transform")).count(0)
end)

test("an unconfirmed change reverts after 15 seconds to the whole previous layout", function(h)
    local ui = mount(h)
    choose(ui, h, "DP-2", "Portrait (90°)")
    h.advance(5000)
    h.expect(ui:text()).contains("Reverting in 10 s")
    h.expect(calls(ui, "set_layout")).count(0)
    h.advance(10500)
    local reverted = calls(ui, "set_layout")
    h.expect(reverted).count(1)
    local by_name = {}
    for _, entry in reverted[1].args.positions do by_name[entry.name] = entry end
    h.expect(by_name["DP-2"].transform).equals(0)
    h.expect(by_name["DP-2"].x).equals(10420)
    h.expect(by_name["DP-1"].x).equals(6580)
    h.expect(by_name["eDP-2"].y).equals(1865)
    h.expect(ui:text()).contains("Not confirmed in time")
    h.advance(20000)
    h.expect(calls(ui, "set_layout")).count(1)
end)

test("keeping the change stops the countdown", function(h)
    local ui = mount(h)
    choose(ui, h, "DP-2", "Portrait (90°)")
    ui:find({ role = "button", name = "Keep" }):click()
    h.advance(30000)
    h.expect(calls(ui, "set_layout")).count(0)
    h.expect(ui:text()).lacks("Reverting in")
end)

test("reverting by hand restores the layout at once", function(h)
    local ui = mount(h)
    choose(ui, h, "DP-2", "Portrait (90°)")
    h.advance(3000)
    ui:find({ role = "button", name = "Revert" }):click()
    h.advance(100)
    h.expect(calls(ui, "set_layout")).count(1)
    h.expect(ui:text()).contains("DP-2 is back in its previous orientation.")
    h.advance(20000)
    h.expect(calls(ui, "set_layout")).count(1)
end)

test("a second change before confirming still reverts to the original layout", function(h)
    local ui = mount(h)
    choose(ui, h, "DP-2", "Portrait (90°)")
    h.service("mesh.display", { outputs = owner(1) })
    h.advance(100)
    ui:find({ role = "radio", name = "Landscape (180°)" }):click()
    h.advance(100)
    h.expect(ui:text()).contains("Reverting in 15 s")
    h.advance(16000)
    local reverted = calls(ui, "set_layout")
    h.expect(reverted).count(1)
    for _, entry in reverted[1].args.positions do
        if entry.name == "DP-2" then h.expect(entry.transform).equals(0) end
    end
end)

test("a rejected orientation shows a notice and no prompt", function(h)
    local ui = mount(h)
    h.reply("mesh.display", "set_transform", { ok = false, error = "no" })
    choose(ui, h, "DP-2", "Portrait (90°)")
    h.expect(ui:text()).contains("did not accept that orientation")
    h.expect(ui:text()).lacks("Reverting in")
end)

test("the orientation control is localized", function(h)
    local ui = mount(h, nil, { shell = { i18n = { locale = "sk" } } })
    h.expect(ui:text()).contains("Orientácia displeja DP-1")
    h.expect(ui:find({ role = "radio", name = "Na výšku (90°)" })).exists()
    h.expect(ui:find({ role = "radio", name = "Zrkadlovo (270°)" })).exists()
end)

test("mirrored orientations map to transforms 4 through 7 and revert to the mirrored layout", function(h)
    local ui = mount(h, owner(6))
    monitor(ui, "DP-2"):click()
    h.advance(100)
    for index, label in ipairs({ "Mirrored", "Mirrored (90°)", "Mirrored (180°)", "Mirrored (270°)" }) do
        local transform = index + 3
        ui:find({ role = "radio", name = label }):click()
        h.advance(100)
        local sent = calls(ui, "set_transform")
        h.expect(sent).count(index)
        h.expect(sent[index].args.name).equals("DP-2")
        h.expect(sent[index].args.transform).equals(transform)
        h.expect(ui:text()).contains("Keep DP-2 in " .. label .. "?")
        h.service("mesh.display", { outputs = owner(transform) })
        h.advance(100)
        h.expect(ui:find({ role = "radio", name = label }).checked).equals(true)
        h.expect(ui:text()).contains(transform % 2 == 1 and "2160×3840" or "3840×2160")
    end
    ui:find({ role = "button", name = "Revert" }):click()
    h.advance(100)
    local reverted = calls(ui, "set_layout")
    h.expect(reverted).count(1)
    h.expect(reverted[1].args.positions[2].transform).equals(6)
    h.expect(ui:diagnostics()).count(0)
end)

test("monitor details name the mirrored transform", function(h)
    local ui = mount(h, owner(5))
    monitor(ui, "DP-2"):click()
    h.advance(100)
    ui:find({ role = "button", name = "DP-2 settings" }):click()
    h.advance(300)
    h.expect(ui:text()).contains("Mirrored (90°)")
    h.expect(ui:text()).lacks("Orientation of DP-2")
end)

test("provider preview uses the display service countdown for an orientation change", function(h)
    local ui = mount(h)
    h.service("mesh.display", { supports_preview = true })
    h.advance(50)
    choose(ui, h, "DP-2", "Portrait (90°)")
    h.expect(calls(ui, "set_transform")).count(0)
    local sent = calls(ui, "preview_change")
    h.expect(sent).count(1)
    h.expect(sent[1].args.change.name).equals("DP-2")
    h.expect(sent[1].args.change.transform).equals(1)
    h.service("mesh.display", { outputs = owner(1), preview = {
        id = "turn", kind = "transform", name = "DP-2", primary = "", transform = 1,
        expires = h.now() + 10, status = "pending",
    } })
    h.advance(100)
    h.expect(ui:text()).contains("Keep DP-2 in Portrait (90°)? Reverting in 10 s.")
    ui:find({ role = "button", name = "Revert" }):click()
    h.advance(100)
    h.expect(calls(ui, "finish_preview")[1].args.id).equals("turn")
    h.expect(calls(ui, "set_layout")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)
