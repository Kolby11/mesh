local test = require("mesh.test")

local ADA = { uid = 1000, name = "ada", real_name = "Ada Lovelace" }
local ROOT = { uid = 0, name = "root", real_name = "" }

local function asked(overrides)
    local state = {
        active = true, status = "registered", phase = "prompt", ready = true,
        prompt = "Password: ", echo = false, failures = 0, attempts_left = 5, queued = 0,
        request = {
            id = 1,
            action_id = "org.freedesktop.policykit.exec",
            message = "Authentication is needed to run `/usr/bin/true' as the super user",
            icon = "",
            program = { name = "pkexec", path = "/usr/bin/pkexec", pid = 4242 },
            details = { command_line = "/usr/bin/true --all" },
            identities = { ADA },
            identity = 1000,
        },
    }
    for key, value in pairs(overrides or {}) do state[key] = value end
    return state
end

local function mount(h, overrides, options)
    options = options or {}
    options.services = { ["mesh.auth-agent"] = asked(overrides) }
    local ui = h.mount(options)
    h.advance(400)
    return ui
end

test("it names the program, the command, the action and the user", function(h)
    local ui = mount(h)
    h.expect(ui:diagnostics()).count(0)
    local text = ui:text()
    for _, part in ipairs({
        "as the super user", "pkexec", "/usr/bin/pkexec, process 4242", "/usr/bin/true --all",
        "org.freedesktop.policykit.exec",
    }) do
        h.expect(text).contains(part)
    end
    h.expect(ui:query({ role = "radiogroup" })).missing()
    h.expect(ui:find({ role = "dialog", name = "Administrator access" }).visible).equals(true)
    local password = ui:find({ ref = "field" })
    h.expect(password.focused).equals(true)
    h.expect(password.name).equals("Password for Ada Lovelace (ada)")
    h.expect(password.value == nil).truthy()
    h.expect(password.attrs.value == nil).truthy()
    h.expect(ui:find({ ref = "confirm" }).disabled).equals(true)
end)

test("a program polkit could not name is called unknown", function(h)
    local state = asked()
    state.request.program = { name = "", path = "" }
    local ui = mount(h, { request = state.request })
    h.expect(ui:text()).contains("An unknown program")
end)

test("Tab stays inside the dialog", function(h)
    local ui = mount(h)
    ui:press("Tab")
    h.expect(ui:find({ ref = "cancel" }).focused).equals(true)
    ui:press("Tab")
    h.expect(ui:find({ ref = "field" }).focused).equals(true)
end)

test("cancel tells the core", function(h)
    local ui = mount(h)
    ui:find({ ref = "cancel" }):tap()
    local calls = ui:calls("mesh.auth-agent")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("cancel")
end)

test("several users are a radio group", function(h)
    local state = asked()
    state.request.identities = { ADA, ROOT }
    local ui = mount(h, { request = state.request })
    local people = ui:all({ role = "radio" })
    h.expect(people).count(2)
    h.expect(people[1].checked).equals(true)
    people[2]:tap()
    local calls = ui:calls("mesh.auth-agent")
    h.expect(calls[1].method).equals("choose_identity")
    h.expect(calls[1].args.uid).equals(0)
end)

test("a visible question is answered with its text", function(h)
    local ui = mount(h, { echo = true, prompt = "Token name:", info = "Touch the key" })
    h.expect(ui:find({ ref = "answer" }).name).equals("Token name:")
    h.expect(ui:text()).contains("Touch the key")
    ui:find({ ref = "answer" }):type("blue")
    ui:press("Enter")
    local calls = ui:calls("mesh.auth-agent")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("respond")
    h.expect(calls[1].args.text).equals("blue")

    h.service("mesh.auth-agent", { echo = false, prompt = "Password: " })
    h.advance(100)
    h.expect(ui:query({ ref = "answer" })).missing()
    h.expect(ui:find({ ref = "field" }).focused).equals(true)
end)

test("a wrong password, the wait and Caps Lock are said out loud", function(h)
    local ui = mount(h, { error = "wrong_password", failures = 4, attempts_left = 1, retry_after_ms = 2000, caps_lock = true, queued = 2 })
    h.expect(ui:find({ role = "alert" }).text).equals("Wrong password. Try again. This is the last attempt.")
    h.expect(ui:text()).contains("Caps Lock is on")
    h.expect(ui:text()).contains("Wait 2 s")
    h.advance(2100)
    h.expect(ui:text()).contains("2 more requests are waiting")
end)

test("nothing can be pressed twice while the answer is checked", function(h)
    local ui = mount(h, { phase = "checking" })
    h.expect(ui:text()).contains("Checking")
    h.expect(ui:find({ ref = "field" }).focused).equals(true)
    h.expect(ui:find({ ref = "confirm" }).disabled).equals(true)
    h.expect(ui:find({ ref = "cancel" }).disabled).equals(false)
end)

test("focus starts in the field while the helper is still starting", function(h)
    local ui = mount(h, { phase = "starting", prompt = "" })
    h.expect(ui:find({ ref = "field" }).focused).equals(true)
    h.service("mesh.auth-agent", { phase = "prompt", prompt = "Password: " })
    h.advance(100)
    h.expect(ui:find({ ref = "field" }).focused).equals(true)
end)

test("it speaks Slovak and fits a small screen", function(h)
    local ui = mount(h, {}, {
        settings = { shell = { i18n = { locale = "sk" } } },
        output = { width = 400, height = 560 }, width = 400,
    })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("Prístup správcu")
    local card = ui:find({ class = "card" }).rect
    h.expect(card.x).equals(16)
    h.expect(card.width).equals(368)
end)
