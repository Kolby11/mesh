local test = require("mesh.test")

local function asked(fields)
    local request = {
        id = "7", client = "claude-code", scopes = { "automation.read", "automation.act" },
        process = "/usr/bin/mesh-mcp", name_taken = false, widens = false,
    }
    for key, value in pairs(fields or {}) do request[key] = value end
    return { available = true, clients = {}, requests = { request }, prompt = true }
end

local function mount(h, state, options)
    options = options or {}
    options.services = { ["mesh.automation"] = state }
    local ui = h.mount(options)
    h.advance(100)
    return ui
end

test("a request opens the prompt and names who asks for what", function(h)
    local ui = mount(h, asked())
    h.expect(ui:surface_requests("show")).count(1)
    h.expect(ui:text()).contains("Allow “claude-code” to use the shell?")
    h.expect(ui:find({ role = "button", name = "Don't allow" }).focused).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("without its capability the prompt never opens", function(h)
    local state = asked()
    state.prompt = false
    local ui = mount(h, state)
    h.expect(ui:surface_requests("show")).count(0)
end)

test("allowing waits until the prompt could be read", function(h)
    local ui = mount(h, asked())
    h.expect(ui:find({ name = "Allow reading and control", role = "button" }).disabled).equals(true)
    h.advance(900)
    ui:find({ name = "Allow reading and control", role = "button" }):click()
    h.advance(50)
    local calls = ui:calls("mesh.automation")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("approve")
    h.expect(calls[1].args).equals({ id = "7", scope = "all" })
end)

test("a new request makes the buttons wait again", function(h)
    local ui = mount(h, asked())
    h.advance(900)
    h.service("mesh.automation", asked({ id = "8", client = "other" }))
    h.advance(100)
    h.expect(ui:find({ name = "Allow reading", role = "button" }).disabled).equals(true)
end)

test("a program that only reads is not offered control", function(h)
    local ui = mount(h, asked({ scopes = { "automation.read" } }))
    h.expect(ui:query({ name = "Allow reading and control", role = "button" })).missing()
end)

test("taking over a known name is pointed out", function(h)
    local ui = mount(h, asked({ name_taken = true }))
    h.expect(ui:text()).contains("A program with this name already has access. Allowing this one takes that access over.")
end)

test("the prompt closes once nothing waits", function(h)
    local ui = mount(h, asked())
    h.service("mesh.automation", { requests = {} })
    h.advance(100)
    h.expect(#ui:surface_requests("hide") > 0).equals(true)
end)

test("the prompt is localized", function(h)
    local ui = mount(h, asked(), { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:find({ role = "button", name = "Nepovoliť" }).visible).equals(true)
end)

for _, theme in { "@mesh/material", "@glass/liquid-theme", "@sorbet/theme", "@tapedeck/theme", "@paper/theme", "@prompt/theme" } do
    test("the prompt is readable and keyboard operable in " .. theme, function(h)
        local ui = mount(h, asked({ name_taken = true }), { theme = theme })
        h.advance(900)
        h.expect(ui:query({ role = "button", name = "Allow reading and control" })).exists()
        for _, issue in ui:accessibility_issues({ keyboard = true }) do
            error(issue.rule .. ": " .. issue.key .. ": " .. issue.message)
        end
    end)
end
