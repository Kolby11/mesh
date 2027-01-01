local test = require("mesh.test")

local function mount(h, settings, services)
    local ui = h.mount({ settings = settings, services = services, width = 1200, output = { width = 1320, height = 900 } })
    h.advance(200)
    ui:find({ role = "tab", name = "Accessibility" }):click()
    h.advance(300)
    return ui
end

local function defects(ui, options)
    local found = {}
    for _, issue in ipairs(ui:accessibility_issues(options)) do
        found[#found + 1] = issue.rule .. ": " .. issue.key .. ": " .. issue.message
    end
    return found
end

local function last_call(ui, interface)
    local calls = ui:calls(interface)
    return calls[#calls]
end

test("the page gathers size, contrast, motion, transparency and keyboard focus", function(h)
    local ui = mount(h)
    for _, name in { "Text size", "Shell scale" } do
        h.expect(ui:query({ role = "slider", name = name }) ~= nil).equals(true)
    end
    for _, name in { "High contrast", "Reduce motion", "Reduce transparency", "Thick focus ring" } do
        h.expect(ui:query({ role = "switch", name = name }) ~= nil).equals(true)
    end
end)

test("reduce motion writes the shell's own setting", function(h)
    local ui = mount(h)
    h.expect(ui:find({ role = "switch", name = "Reduce motion" }).checked).equals(false)
    ui:find({ role = "switch", name = "Reduce motion" }):click()
    h.advance(300)
    local call = last_call(ui, "mesh.settings")
    h.expect(call.method).equals("set_reduced_motion")
    h.expect(call.args.enabled).equals(true)
    h.expect(ui:find({ role = "switch", name = "Reduce motion" }).checked).equals(true)
end)

test("a stored reduced motion shows as on", function(h)
    local ui = mount(h, { shell = { motion = { reduced = true } } })
    h.expect(ui:find({ role = "switch", name = "Reduce motion" }).checked).equals(true)
end)

test("sticky keys show the saved setting and write only the keyboard option", function(h)
    local ui = mount(h, { shell = { keyboard = { sticky_keys = true } } })
    local row = ui:find({ role = "switch", name = "Sticky keys for MESH shortcuts" })
    h.expect(row.checked).equals(true)
    row:click()
    h.advance(300)
    local call = last_call(ui, "mesh.keybinds")
    h.expect(call.method).equals("set_option")
    h.expect(call.args).equals({ name = "sticky_keys", value = "false" })
end)

test("the page has no accessibility defects", function(h)
    h.expect(table.concat(defects(mount(h), { keyboard = true }), "\n")).equals("")
end)

test("screen reader support only changes AT-SPI and launching Orca is separate", function(h)
    local ui = mount(h, nil, {
        ["mesh.accessibility"] = { available = true, enabled = false },
        ["mesh.apps"] = { available = true, installed = { { id = "org.gnome.Orca", name = "Orca" } } },
    })
    ui:find({ role = "switch", name = "Screen reader support" }):click()
    h.advance(200)
    local call = last_call(ui, "mesh.accessibility")
    h.expect(call.method).equals("set_enabled")
    h.expect(call.args).equals({ enabled = true })
    h.expect(#ui:calls("mesh.apps")).equals(0)
    ui:find({ role = "button", name = "Launch Orca" }):click()
    h.advance(200)
    h.expect(last_call(ui, "mesh.apps").args).equals({ id = "org.gnome.Orca" })
end)

test("screen reader support explains a missing service", function(h)
    local ui = mount(h, nil, { ["mesh.accessibility"] = { available = false } })
    h.expect(ui:find({ role = "switch", name = "Screen reader support" }).disabled).equals(true)
    h.expect(string.find(table.concat(ui:text(), "\n"), "AT-SPI service is unavailable", 1, true) ~= nil).equals(true)
    h.expect(ui:query({ role = "button", name = "Launch Orca" }) == nil).equals(true)
end)

test("screen reader support stays on when requested by the desktop", function(h)
    local ui = mount(h, nil, {
        ["mesh.accessibility"] = { available = true, enabled = true, screen_reader_requested = true },
    })
    local row = ui:find({ role = "switch", name = "Screen reader support" })
    h.expect(row.checked).equals(true)
    h.expect(row.disabled).equals(true)
end)

for _, theme in { "@mesh/material", "@glass/liquid-theme", "@tapedeck/theme", "@sorbet/theme", "@paper/theme" } do
    test("no page has an accessibility defect in " .. theme, function(h)
        local ui = h.mount({
            theme = theme, width = 1200, output = { width = 1320, height = 900 },
            services = { ["mesh.automation"] = { available = true, requests = {}, clients = {
                { name = "agent", scopes = { "automation.read", "automation.act" }, can_act = true, granted_at = 1, connected = true },
            } } },
        })
        h.advance(200)
        local pages, found, programs = {}, {}, false
        for _, tab in ui:all({ role = "tab" }) do pages[#pages + 1] = tab.name end
        h.expect(#pages).above(8)
        for _, page in pages do
            -- Opening a page can hide a tab that depends on what it shows.
            local tab = ui:query({ role = "tab", name = page })
            if tab then
                tab:click()
                h.advance(400)
                programs = programs or string.find(string.lower(table.concat(ui:text(), "\n")), "can read and control the shell", 1, true) ~= nil
                for _, defect in defects(ui) do found[#found + 1] = page .. ": " .. defect end
            end
        end
        h.expect(programs).equals(true)
        h.expect(table.concat(found, "\n")).equals("")
    end)
end
