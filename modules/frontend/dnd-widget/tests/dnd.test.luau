local test = require("mesh.test")

local function inbox(extra)
    local state = { notifications = {
        { id = 7, app_name = "Mail", summary = "Lunch at noon", body = "Bring the drawings" },
        { id = 8, app_name = "", summary = "Backup finished", body = "" },
    } }
    for key, value in extra or {} do
        state[key] = value
    end
    return { ["mesh.notifications"] = state }
end

local function slovak()
    return { shell = { i18n = { locale = "sk" } } }
end

local function open_panel(h, options)
    options = options or {}
    options.props = { panel = true }
    local ui = h.mount(options)
    h.advance(600)
    ui:find({ ref = "dndButton" }):tap()
    return ui
end

test("the button says whether notifications pop up and switches do not disturb", function(h)
    local ui = h.mount({ services = inbox({ notifications = {} }) })
    local button = ui:find({ class = "dnd-button" })
    h.expect(button.name).equals("Notifications on. Turn on do not disturb")
    h.expect(button.pressed).falsy()
    button:click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_dnd")
    h.expect(calls[1].args.enabled).equals(true)
    h.service("mesh.notifications", { dnd = true })
    button = ui:find({ class = "dnd-button" })
    h.expect(button.name).equals("Do not disturb is on: popups are held. Turn off do not disturb")
    h.expect(button.pressed).truthy()
    h.expect(ui:find({ class = "dnd-icon" }).attrs.name).equals("notifications-disabled")
    button:click()
    h.expect(ui:calls("mesh.notifications")[2].args.enabled).equals(false)
    h.expect(ui:diagnostics()).count(0)
end)

test("the button counts the notifications that wait", function(h)
    local ui = h.mount({ services = inbox() })
    h.expect(ui:find({ class = "dnd-count", hidden = true }).attrs.content).equals("2")
    h.expect(ui:find({ class = "dnd-button" }).attrs["aria-label"])
        .equals("Notifications on · 2 waiting. Turn on do not disturb")
    local many = {}
    for index = 1, 120 do
        many[index] = { id = index, app_name = "Mail", summary = "Letter", body = "" }
    end
    h.service("mesh.notifications", { notifications = many })
    h.expect(ui:find({ class = "dnd-count", hidden = true }).attrs.content).equals("99+")
end)

test("the button keeps its name when notifications are waiting", function(h)
    local ui = h.mount({ services = inbox() })
    h.expect(ui:find({ class = "dnd-button" }).name).equals("Notifications on · 2 waiting. Turn on do not disturb")
end)

test("without a notification service the button is disabled and says why", function(h)
    local ui = h.mount()
    local button = ui:find({ class = "dnd-button" })
    h.expect(button.name).equals("Notifications unavailable")
    h.expect(button.disabled).truthy()
    button:click()
    h.expect(ui:calls()).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("the panel lists notifications, dismisses one and clears all", function(h)
    local ui = open_panel(h, { services = inbox() })
    h.expect(ui:find({ ref = "dndButton" }).attrs["aria-label"]).equals("Notifications. Notifications on · 2 waiting")
    h.expect(ui:all({ class = "dnd-item" })).count(2)
    h.expect(ui:text()).contains("Lunch at noon").contains("Bring the drawings").contains("Mail").contains("Backup finished")
        .contains("New notifications pop up")
    ui:all({ role = "button", name = "Dismiss" })[1]:click()
    ui:find({ role = "button", name = "Clear all" }):click()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(2)
    h.expect(calls[1].method).equals("dismiss")
    h.expect(calls[1].args.id).equals(7)
    h.expect(calls[2].method).equals("clear")
    h.expect(ui:diagnostics()).count(0)
end)

test("the panel's switch turns do not disturb on and off", function(h)
    local ui = open_panel(h, { services = inbox() })
    local switch = ui:find({ role = "switch", name = "Do not disturb" })
    h.expect(switch.checked).falsy()
    switch:tap()
    local calls = ui:calls("mesh.notifications")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_dnd")
    h.expect(calls[1].args.enabled).equals(true)
    h.service("mesh.notifications", { dnd = true })
    h.expect(ui:find({ role = "switch", name = "Do not disturb" }).checked).truthy()
    h.expect(ui:text()).contains("Popups are held until you turn it off")
    ui:find({ role = "switch", name = "Do not disturb" }):tap()
    h.expect(ui:calls("mesh.notifications")[2].args.enabled).equals(false)
end)

test("an empty panel says so and has nothing to clear", function(h)
    local ui = open_panel(h, { services = inbox({ notifications = {} }) })
    h.expect(ui:text()).contains("No notifications")
    h.expect(ui:find({ role = "button", name = "Clear all" }).disabled).truthy()
    h.expect(ui:query({ class = "dnd-item" })).missing()
end)

test("the panel explains a missing notification service", function(h)
    local ui = open_panel(h)
    h.expect(ui:find({ ref = "dndButton" }).attrs["aria-label"]).equals("Notifications unavailable")
    h.expect(ui:text()).contains("Notifications unavailable").lacks("No notifications")
    h.expect(ui:find({ role = "switch", name = "Do not disturb" }).disabled).truthy()
    h.expect(ui:find({ role = "button", name = "Clear all" }).disabled).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the widget reads in Slovak", function(h)
    local ui = h.mount({ services = inbox(), settings = slovak() })
    h.expect(ui:find({ class = "dnd-button" }).attrs["aria-label"])
        .equals("Upozornenia zapnuté · Čaká: 2. Zapnúť režim nerušiť")
    ui = open_panel(h, { services = inbox(), settings = slovak() })
    h.expect(ui:text()).contains("Upozornenia").contains("Nové upozornenia sa zobrazia")
    h.expect(ui:find({ role = "button", name = "Vymazať všetko" })).exists()
    h.expect(ui:find({ role = "switch", name = "Nerušiť" })).exists()
    h.expect(ui:diagnostics()).count(0)
end)
