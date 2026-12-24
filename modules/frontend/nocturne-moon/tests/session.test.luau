local test = require("mesh.test")

local SESSION = "mesh.session"

local function open_popups(ui)
    local count = 0
    for _, popup in ui:popups() do
        if not popup.closing then count += 1 end
    end
    return count
end

local function focused_ref(ui)
    for _, element in ui:all({ role = "button" }) do
        if element.focused then return element.ref end
    end
    return nil
end

local function ask(h, name, options)
    options = options or {}
    options.services = { [SESSION] = { available = true } }
    local ui = h.mount(options)
    h.advance(1000)
    ui:find({ ref = "nocturneMoon" }):tap()
    h.advance(600)
    ui:find({ role = "button", name = name }):tap()
    h.advance(900)
    return ui
end

for name, method in { ["Shut down"] = "poweroff", Restart = "reboot", Sleep = "suspend" } do
    test(name .. " asks first with the safe choice focused, then acts once", function(h)
        local ui = ask(h, name)
        h.expect(ui:calls(SESSION)).count(0)
        h.expect(open_popups(ui)).equals(1)
        h.expect(focused_ref(ui)).equals("moonSessionCancel")
        h.expect(ui:find({ class = "ok-dialog" }).rect.width).equals(360)
        local confirm = ui:find({ ref = "moonSessionConfirm" })
        h.expect(confirm.name).equals(name)
        confirm:click()
        confirm:click()
        h.advance(20)
        confirm:click()
        h.advance(600)
        local calls = ui:calls(SESSION)
        h.expect(calls).count(1)
        h.expect(calls[1].method).equals(method)
        h.expect(open_popups(ui)).equals(0)
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("Escape, Enter on the safe choice and a press outside leave the session alone", function(h)
    for _, leave in {
        function(ui) ui:press("Escape") end,
        function(ui) ui:press("Enter") end,
        function(ui) ui:tap(20, 400) end,
    } do
        local ui = ask(h, "Shut down")
        leave(ui)
        h.advance(600)
        h.expect(open_popups(ui)).equals(0)
        h.expect(ui:calls(SESSION)).count(0)
    end
end)

test("Escape returns focus to the moon", function(h)
    local ui = ask(h, "Restart")
    ui:press("Escape")
    h.advance(600)
    h.expect(focused_ref(ui)).equals("nocturneMoon")
end)

test("a refused action is explained in the dialog and can be tried again", function(h)
    local ui = ask(h, "Shut down")
    h.reply(SESSION, "poweroff", { ok = false, error = "Interactive authentication required." })
    ui:find({ ref = "moonSessionConfirm" }):click()
    h.advance(300)
    h.expect(open_popups(ui)).equals(1)
    h.expect(ui:find({ role = "alert" }).text).equals("That didn't work. Try again.")
    ui:press("Escape")
    h.advance(600)
    h.expect(ui:calls(SESSION)).count(1)
end)

test("the question reads in Slovak", function(h)
    local ui = ask(h, "Vypnúť", { settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:text()).contains("Vypnúť teraz?").contains("Ešte nie")
end)
