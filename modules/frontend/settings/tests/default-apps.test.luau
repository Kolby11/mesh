local test = require("mesh.test")

local function services()
    return {
        ["mesh.default-apps"] = {
            available = true,
            categories = {
                { id = "browser", mime = "x-scheme-handler/http", current = "firefox", candidates = {
                    { id = "chromium", name = "Chromium", icon = "chromium" },
                    { id = "firefox", name = "Firefox", icon = "firefox" },
                } },
                { id = "mail", mime = "x-scheme-handler/mailto", current = "", candidates = {
                    { id = "thunderbird", name = "Thunderbird", icon = "thunderbird" },
                } },
                { id = "terminal", mime = "x-scheme-handler/terminal", current = "", candidates = {} },
            },
        },
    }
end

local function mount(h, options)
    options = options or {}
    local ui = h.mount({ services = options.services or services(), settings = options.settings, width = 1200, output = { width = 1320, height = 900 } })
    h.advance(200)
    ui:find({ role = "tab", name = options.tab or "Default apps" }):click()
    h.advance(300)
    return ui
end

local function calls(ui, method)
    local found = {}
    for _, call in ui:calls("mesh.default-apps") do
        if call.method == method then found[#found + 1] = call end
    end
    return found
end

test("the page lists each category with its handlers and marks the current one", function(h)
    local ui = mount(h)
    h.expect(ui:text()).contains("Web browser")
    h.expect(ui:text()).contains("Opens with Firefox")
    h.expect(ui:text()).contains("No default chosen")
    h.expect(ui:text()).contains("No installed app can open this.")
    h.expect(ui:all({ role = "radiogroup" })).count(2)
    h.expect(ui:find({ role = "radio", name = "Firefox" }).checked).equals(true)
    h.expect(ui:find({ role = "radio", name = "Chromium" }).checked).equals(false)
    local icons = {}
    for _, node in ui:all({ tag = "icon", hidden = true }) do icons[#icons + 1] = node.attrs.name end
    h.expect(icons).contains("emblem-mail").contains("utilities-terminal")
    h.expect(calls(ui, "refresh")).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

test("choosing a handler sets the category's default", function(h)
    local ui = mount(h)
    ui:find({ role = "radio", name = "Chromium" }):click()
    h.advance(100)
    local set = calls(ui, "set_default")
    h.expect(set).count(1)
    h.expect(set[1].status).equals("completed")
    h.expect(set[1].args).equals({ category = "browser", app = "chromium" })

    local state = services()["mesh.default-apps"]
    state.categories[1].current = "chromium"
    h.service("mesh.default-apps", state)
    h.advance(100)
    h.expect(ui:find({ role = "radio", name = "Chromium" }).checked).equals(true)
    h.expect(ui:text()).contains("Opens with Chromium")
end)

test("a refused change is reported", function(h)
    local ui = mount(h)
    h.reply("mesh.default-apps", "set_default", { ok = false, error = "denied" })
    ui:find({ role = "radio", name = "Thunderbird" }):click()
    h.advance(100)
    h.expect(ui:text()).contains("The default app could not be changed.")
end)

test("without a provider the page says so, and it is localized", function(h)
    local ui = mount(h, { services = {}, tab = "Predvolené aplikácie", settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:text()).contains("Služba predvolených aplikácií nie je dostupná.")
    h.expect(ui:all({ role = "radiogroup" })).count(0)
    h.expect(ui:diagnostics()).count(0)
end)
