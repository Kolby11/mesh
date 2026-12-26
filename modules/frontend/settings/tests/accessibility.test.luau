local test = require("mesh.test")

local function mount(h, settings)
    local ui = h.mount({ settings = settings, width = 1200, output = { width = 1320, height = 900 } })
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

test("the page has no accessibility defects", function(h)
    h.expect(table.concat(defects(mount(h), { keyboard = true }), "\n")).equals("")
end)

for _, theme in { "@mesh/material", "@mesh/liquid-glass", "@mesh/tapedeck", "@mesh/sorbet", "@mesh/paper" } do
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
