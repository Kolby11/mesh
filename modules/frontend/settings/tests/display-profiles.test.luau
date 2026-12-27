local test = require("mesh.test")

local function output(name, description, w, h, x, y, transform, scale, disabled)
    local turned = transform % 2 == 1
    return { name = name, description = description, width = w, height = h, logical_width = turned and h or w, logical_height = turned and w or h,
        refresh = 60.0, scale = scale or 1.0, transform = transform, x = x, y = y, focused = false, vrr = false, hdr = false, disabled = disabled == true, modes = {} }
end

local function owner(dp2_transform)
    return {
        output("DP-1", "HP Inc. HP E32k G5", 3840, 2160, 6580, -373, 0),
        output("DP-2", "HP Inc. HP U32 4K HDR", 3840, 2160, 10420, -373, dp2_transform or 0),
        output("eDP-2", "Samsung Display Corp.", 2880, 1800, 7108, 1865, 0),
    }
end

local function entry(out, mode)
    return { name = out.name, description = out.description, mode = mode or string.format("%dx%d@60", out.width, out.height),
        x = out.x, y = out.y, scale = out.scale, transform = out.transform, hdr = false, disabled = out.disabled == true }
end

local function profile(name, outputs, extra)
    local entries = {}
    for _, out in outputs do entries[#entries + 1] = entry(out) end
    local value = { name = name, auto = false, outputs = entries, adaptive_sync = false, primary = "DP-1", matches_connected = true }
    for k, v in extra or {} do value[k] = v end
    return value
end

local function mount(h, profiles, active, outputs)
    local ui = h.mount({
        services = { ["mesh.display"] = { available = true, outputs = outputs or owner(), profiles = profiles or {}, active_profile = active or "" } },
        width = 900,
        output = { width = 1400, height = 900 },
    })
    ui:all({ role = "tab" })[4]:click()
    h.advance(300)
    return ui
end

local function calls(ui, method)
    local found = {}
    for _, call in ui:calls("mesh.display") do
        if call.method == method then found[#found + 1] = call end
    end
    return found
end

-- Buttons are named by their text, so the same action on several profiles
-- is picked by position.
local function nth(ui, name, index)
    local found = {}
    for _, el in ui:all({ role = "button" }) do
        if el.name == name then found[#found + 1] = el end
    end
    return found[index or 1] or error("no button " .. name .. " #" .. tostring(index or 1))
end

local DESK = profile("Desk", owner())
local PORTRAIT = profile("Portrait desk", owner(1), { primary = "DP-2", auto = true })

local function lid_closed()
    local outs = owner()
    outs[3].disabled = true
    return outs
end

local CLAMSHELL = profile("Clamshell", lid_closed())

test("saved profiles are listed with their monitors and the active one is marked", function(h)
    local ui = mount(h, { DESK, PORTRAIT }, "Desk")
    h.expect(ui:text()).contains("Display profiles").contains("Desk").contains("Portrait desk")
    h.expect(ui:text()).contains("DP-1 3840×2160 · DP-2 3840×2160 · eDP-2 2880×1800")
    h.expect(ui:text()).contains("DP-2 2160×3840")
    h.expect(ui:text()).contains("Active")
    h.expect(ui:find({ role = "switch", name = "Apply Portrait desk automatically when these monitors are connected" }).checked).equals(true)
    h.expect(ui:find({ role = "switch", name = "Apply Desk automatically when these monitors are connected" }).checked).equals(false)
    h.expect(ui:diagnostics()).count(0)
end)

test("an empty list says how to start", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("No profiles yet")
end)

test("saving sends the name and the configured primary display", function(h)
    local ui = mount(h)
    local input = ui:find({ role = "text-input", name = "Save current layout as a profile" })
    input:type("Laptop only")
    h.advance(50)
    ui:find({ role = "button", name = "Save current as profile" }):click()
    h.advance(100)
    local sent = calls(ui, "save_profile")
    h.expect(sent).count(1)
    h.expect(sent[1].args.name).equals("Laptop only")
    h.expect(ui:text()).contains("Saved the profile Laptop only.")
end)

test("saving is disabled until a name is typed", function(h)
    local ui = mount(h)
    h.expect(ui:find({ role = "button", name = "Save current as profile" }).disabled).equals(true)
end)

test("applying a profile that changes orientation asks to keep it and reverts the whole configuration", function(h)
    local ui = mount(h, { DESK, PORTRAIT }, "Desk")
    nth(ui, "Apply", 2):click()
    h.advance(100)
    local applied = calls(ui, "apply_profile")
    h.expect(applied).count(1)
    h.expect(applied[1].args.name).equals("Portrait desk")
    h.expect(ui:text()).contains("Keep the profile Portrait desk? Reverting in 15 s.")
    h.advance(16000)
    local reverted = calls(ui, "apply_config")
    h.expect(reverted).count(1)
    local by_name = {}
    for _, o in reverted[1].args.outputs do by_name[o.name] = o end
    h.expect(by_name["DP-2"].transform).equals(0)
    h.expect(by_name["DP-2"].mode).equals("3840x2160@60")
    h.expect(by_name["eDP-2"].y).equals(1865)
    h.expect(ui:text()).contains("Not confirmed in time")
end)

test("keeping the applied profile stops the countdown", function(h)
    local ui = mount(h, { DESK, PORTRAIT }, "Desk")
    nth(ui, "Apply", 2):click()
    h.advance(100)
    ui:find({ role = "button", name = "Keep" }):click()
    h.advance(30000)
    h.expect(calls(ui, "apply_config")).count(0)
end)

test("a profile that only moves monitors applies without a prompt", function(h)
    local moved = owner()
    moved[3].x = 8000
    local ui = mount(h, { profile("Shifted", moved) }, "")
    nth(ui, "Apply"):click()
    h.advance(100)
    h.expect(calls(ui, "apply_profile")).count(1)
    h.expect(ui:text()).lacks("Reverting in")
end)

test("a rejected profile shows a notice and no prompt", function(h)
    local ui = mount(h, { DESK, PORTRAIT }, "Desk")
    h.reply("mesh.display", "apply_profile", { ok = false, error = "outputs would overlap" })
    nth(ui, "Apply", 2):click()
    h.advance(100)
    h.expect(ui:text()).contains("did not accept the profile Portrait desk").lacks("Reverting in")
end)

test("the active profile cannot be applied again", function(h)
    local ui = mount(h, { DESK }, "Desk")
    h.expect(nth(ui, "Apply").disabled).equals(true)
end)

test("the automatic switch flips the flag", function(h)
    local ui = mount(h, { DESK }, "Desk")
    ui:find({ role = "switch", name = "Apply Desk automatically when these monitors are connected" }):click()
    h.advance(100)
    local sent = calls(ui, "set_profile_auto")
    h.expect(sent).count(1)
    h.expect(sent[1].args.name).equals("Desk")
    h.expect(sent[1].args.enabled).equals(true)
end)

test("renaming sends the new name", function(h)
    local ui = mount(h, { DESK }, "Desk")
    nth(ui, "Rename"):click()
    h.advance(50)
    local input = ui:find({ role = "text-input", name = "Rename profile Desk" })
    input:focus()
    ui:press("a", { ctrl = true })
    ui:type("Office")
    h.advance(50)
    nth(ui, "Rename"):click()
    h.advance(100)
    local sent = calls(ui, "rename_profile")
    h.expect(sent).count(1)
    h.expect(sent[1].args.name).equals("Desk")
    h.expect(sent[1].args.new_name).equals("Office")
end)

test("deleting asks first", function(h)
    local ui = mount(h, { DESK }, "Desk")
    nth(ui, "Delete"):click()
    h.advance(50)
    h.expect(calls(ui, "delete_profile")).count(0)
    h.expect(ui:text()).contains("Delete the profile Desk?")
    nth(ui, "Delete profile"):click()
    h.advance(100)
    h.expect(calls(ui, "delete_profile")).count(1)
end)

test("cancelling a delete keeps the profile", function(h)
    local ui = mount(h, { DESK }, "Desk")
    nth(ui, "Delete"):click()
    h.advance(50)
    ui:find({ role = "button", name = "Cancel" }):click()
    h.advance(50)
    h.expect(calls(ui, "delete_profile")).count(0)
    h.expect(ui:text()).lacks("Delete the profile Desk?")
end)

test("a profile with monitors that are not connected says so", function(h)
    local ui = mount(h, { profile("Dock", owner(), { matches_connected = false }) }, "")
    h.expect(ui:text()).contains("some monitors not connected")
end)

test("the section is localized", function(h)
    local ui = h.mount({
        services = { ["mesh.display"] = { available = true, outputs = owner(), profiles = { DESK }, active_profile = "Desk" } },
        settings = { shell = { i18n = { locale = "sk" } } },
        width = 900,
        output = { width = 1400, height = 900 },
    })
    ui:all({ role = "tab" })[4]:click()
    h.advance(300)
    h.expect(ui:text()).contains("Profily displejov").contains("Aktívny")
end)

test("a profile with a disabled monitor summarizes it as disabled", function(h)
    local ui = mount(h, { DESK, CLAMSHELL }, "Desk")
    h.expect(ui:text()).contains("DP-1 3840×2160 · DP-2 3840×2160 · eDP-2 disabled")
    h.expect(ui:diagnostics()).count(0)
end)

test("applying a profile that disables a monitor asks to keep it and reverting re-enables it", function(h)
    local ui = mount(h, { DESK, CLAMSHELL }, "Desk")
    nth(ui, "Apply", 2):click()
    h.advance(100)
    local applied = calls(ui, "apply_profile")
    h.expect(applied).count(1)
    h.expect(applied[1].args.name).equals("Clamshell")
    h.expect(ui:text()).contains("Keep the profile Clamshell? Reverting in 15 s.")
    ui:find({ role = "button", name = "Revert" }):click()
    h.advance(100)
    local reverted = calls(ui, "apply_config")
    h.expect(reverted).count(1)
    local by_name = {}
    for _, o in reverted[1].args.outputs do by_name[o.name] = o end
    h.expect(by_name["eDP-2"].disabled).equals(false)
    h.expect(by_name["DP-1"].disabled).equals(false)
    h.expect(by_name["DP-2"].disabled).equals(false)
    h.expect(ui:text()).contains("The previous display configuration is back.")
end)

test("a disabled monitor stays reachable on the Display page to re-enable", function(h)
    local ui = mount(h, { DESK, CLAMSHELL }, "Clamshell", lid_closed())
    local row = ui:find({ role = "button", name = "eDP-2" })
    h.expect(row.attrs["aria-description"]).equals("Disabled")
    row:click()
    h.advance(200)
    local toggle = ui:find({ role = "switch", name = "Use this monitor" })
    h.expect(toggle.checked).equals(false)
    toggle:click()
    h.advance(100)
    local sent = calls(ui, "set_enabled")
    h.expect(sent).count(1)
    h.expect(sent[1].args.name).equals("eDP-2")
    h.expect(sent[1].args.enabled).equals(true)
end)

local function preview(h, id, status, primary)
    h.service("mesh.display", {
        supports_preview = true,
        preview = { id = id, kind = "profile", name = "Portrait desk", primary = primary or "",
            transform = 0, expires = h.now() + 15, status = status },
    })
    h.advance(50)
end

test("provider preview defers a primary move until the matching Keep succeeds", function(h)
    local ui = mount(h, { DESK, PORTRAIT }, "Desk")
    h.service("mesh.display", { supports_preview = true })
    h.advance(50)
    nth(ui, "Apply", 2):click()
    h.advance(100)
    h.expect(calls(ui, "apply_profile")).count(0)
    local sent = calls(ui, "preview_change")
    h.expect(sent).count(1)
    h.expect(sent[1].args.change.kind).equals("profile")
    h.expect(sent[1].args.change.name).equals("Portrait desk")
    preview(h, "A", "pending", "DP-2")
    h.expect(ui:text()).contains("Keep the profile Portrait desk? Reverting in 15 s.")
    h.expect(ui:calls("mesh.settings")).count(0)
    h.advance(1100)
    h.expect(ui:text()).contains("Reverting in 14 s.")
    ui:find({ role = "button", name = "Keep" }):click()
    h.advance(100)
    local finished = calls(ui, "finish_preview")
    h.expect(finished).count(1)
    h.expect(finished[1].args.id).equals("A")
    h.expect(finished[1].args.keep).equals(true)
    local saved = ui:calls("mesh.settings")
    h.expect(saved).count(1)
    h.expect(saved[1].method).equals("set_output_preference")
    h.expect(saved[1].args.value).equals("DP-2")
    preview(h, "A", "kept", "DP-2")
    h.expect(ui:text()).lacks("Reverting in")
    h.expect(ui:diagnostics()).count(0)
end)

test("provider preview reappears after navigation and never runs a second rollback", function(h)
    local ui = mount(h, { DESK, PORTRAIT }, "Desk")
    preview(h, "A", "pending")
    ui:all({ role = "tab" })[2]:click()
    h.advance(1500)
    ui:all({ role = "tab" })[4]:click()
    h.advance(200)
    h.expect(ui:text()).contains("Keep the profile Portrait desk?")
    preview(h, "B", "pending")
    ui:find({ role = "button", name = "Revert" }):click()
    h.advance(100)
    local finished = calls(ui, "finish_preview")
    h.expect(finished).count(1)
    h.expect(finished[1].args.id).equals("B")
    h.expect(finished[1].args.keep).equals(false)
    preview(h, "B", "reverted")
    h.expect(ui:text()).contains("The previous display configuration is back.")
    h.advance(16000)
    h.expect(calls(ui, "apply_config")).count(0)
    h.expect(calls(ui, "finish_preview")).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

test("provider preview reported as expired cannot be kept", function(h)
    local ui = mount(h, { DESK }, "Desk")
    preview(h, "A", "pending")
    h.reply("mesh.display", "finish_preview", { ok = false })
    ui:find({ role = "button", name = "Keep" }):click()
    h.advance(100)
    preview(h, "A", "expired")
    h.expect(ui:text()).contains("Not confirmed in time").lacks("Reverting in")
    h.expect(ui:calls("mesh.settings")).count(0)
    h.expect(calls(ui, "apply_config")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("provider preview for enabling a monitor includes its connector and desired state", function(h)
    local outputs = lid_closed()
    outputs[3].description = ""
    local ui = mount(h, { DESK, CLAMSHELL }, "Clamshell", outputs)
    h.service("mesh.display", { supports_preview = true })
    h.advance(50)
    ui:find({ role = "button", name = "eDP-2" }):click()
    h.advance(200)
    ui:find({ role = "switch", name = "Use this monitor" }):click()
    h.advance(100)
    local sent = calls(ui, "preview_change")
    h.expect(sent).count(1)
    h.expect(sent[1].args.change.kind).equals("enabled")
    h.expect(sent[1].args.change.name).equals("eDP-2")
    h.expect(sent[1].args.change.enabled).equals(true)
    h.expect(calls(ui, "set_enabled")).count(0)
    h.expect(ui:diagnostics()).count(0)
end)
