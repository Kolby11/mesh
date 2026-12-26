local test = require("mesh.test")
local provider = "@mesh/freedesktop-notifications"

local function open(h, options)
    options = options or {}
    local settings = options.sk and { shell = { i18n = { locale = "sk" } } } or {}
    settings[provider] = options.saved or {}
    local ui = h.mount({
        width = options.width or 1200, output = { width = 1320, height = 900 },
        settings = settings,
        services = {
            ["mesh.notifications"] = { available = true, notifications = {}, dnd = false },
        },
    })
    h.advance(200)
    ui:find({ role = "tab", name = options.sk and "Oznámenia" or "Notifications" }):click()
    h.advance(300)
    return ui
end

local function last_call(ui)
    local calls = ui:calls("mesh.settings")
    return calls[#calls]
end

test("notification preferences route each policy to the selected provider", function(h)
    local ui = open(h)
    h.expect(ui:find({ role = "radio", name = "Count only" }).checked).equals(true)
    h.expect(ui:find({ role = "radio", name = "Full message" }).checked).equals(true)
    for _, action in {
        { "switch", "Group by app", "group_by_app", true },
        { "radio", "App only", "banner_content", "app" },
        { "radio", "Hide details", "banner_content", "hide" },
        { "radio", "Latest title", "lock_screen_content", "show" },
        { "radio", "Hide", "lock_screen_content", "hide" },
    } do
        ui:find({ role = action[1], name = action[2] }):click()
        h.advance(100)
        local call = last_call(ui)
        h.expect(call.method).equals("set_provider_setting")
        h.expect(call.args).equals({ module_id = provider, field = action[3], value = action[4] })
    end
    h.expect(#ui:calls("mesh.notifications")).equals(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("notification preferences send the corner as a shell layout preference", function(h)
    local ui = open(h)
    ui:find({ role = "radio", name = "Bottom right" }):click()
    h.advance(100)
    local call = last_call(ui)
    h.expect(call.method).equals("set_layout_preference")
    h.expect(call.args).equals({ key = "banner_position", value = "bottom-right", scope = "global" })
end)

test("notification preferences fit a narrow Slovak page and reflect saved choices", function(h)
    local ui = open(h, { width = 620, sk = true, saved = {
        group_by_app = true, lock_screen_content = "hide", banner_content = "app"
    } })
    h.expect(ui:find({ role = "switch", name = "Zoskupiť podľa aplikácie" }).checked).equals(true)
    h.expect(ui:find({ role = "radio", name = "Skryť" }).checked).equals(true)
    h.expect(ui:find({ role = "radio", name = "Iba aplikácia" }).checked).equals(true)
    for _, control in ui:all({ role = "radio" }) do
        h.expect(control.rect.x + control.rect.width <= 621).truthy()
    end
    h.expect(ui:diagnostics()).count(0)
end)
