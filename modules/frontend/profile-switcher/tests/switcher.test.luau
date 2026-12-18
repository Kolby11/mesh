local test = require("mesh.test")

-- The private shell installs a single profile, `test`, and makes it active.
-- `mesh.packages` is the real core service, so the profile list cannot be
-- fed, and the promoted menu popup never maps without a compositor.

test("the trigger names the active profile", function(h)
    local ui = h.mount()
    local trigger = ui:find({ ref = "profileButton" })
    h.expect(trigger.role).equals("button")
    h.expect(trigger.name).equals("Switch shell, current Test")
    h.expect(trigger.attrs.title).equals("Shell: Test")
    h.expect(trigger.attrs["aria-haspopup"]).equals("true")
    h.expect(ui:diagnostics()).count(0)
end)

test("the menu lists the active profile as the checked item", function(h)
    local ui = h.mount()
    local rows = ui:all({ role = "menuitemradio", hidden = true })
    h.expect(rows).count(1)
    h.expect(rows[1].ref).equals("profile_test")
    h.expect(rows[1].checked).equals(true)
    h.expect(rows[1].classes).contains("row-active")
end)

test("Enter and Space open the menu from the keyboard, Escape closes it", function(h)
    local ui = h.mount()
    ui:find({ ref = "profileButton" }):press("Enter")
    h.expect(ui:find({ ref = "profileButton" }).expanded).equals(true)
    ui:find({ ref = "profileButton" }):press("Escape")
    h.expect(ui:find({ ref = "profileButton" }).expanded).equals(false)
    ui:find({ ref = "profileButton" }):press(" ")
    h.expect(ui:find({ ref = "profileButton" }).expanded).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("without a label the trigger is a square icon button", function(h)
    local ui = h.mount()
    h.expect(ui:query({ class = "switcher-square" })).exists()
    h.expect(ui:query({ class = "trigger-label" })).missing()
end)

test("a label prop shows beside the icon and widens the trigger", function(h)
    local ui = h.mount({ props = { label = "Shells" } })
    h.expect(ui:query({ class = "switcher-square" })).missing()
    h.expect(ui:find({ class = "trigger-label" }).text).equals("Shells")
    -- Visible text names a control before aria-label (09 §1).
    h.expect(ui:find({ ref = "profileButton" }).name).equals("Shells")
end)

test("the trigger speaks the user's language", function(h)
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" } } } })
    local trigger = ui:find({ ref = "profileButton" })
    h.expect(trigger.name).equals("Prepnúť prostredie, aktuálne: Test")
    h.expect(trigger.attrs.title).equals("Prostredie: Test")
end)

test("tab_index pins the trigger in its host's tab order", function(h)
    local ui = h.mount({ props = { tab_index = 24 } })
    h.expect(ui:find({ ref = "profileButton" }).attrs.tabindex).equals("24")
end)

test("an end side anchors the menu on the trigger's end edge and grows back toward the start", function(h)
    local ui = h.mount({ props = { side = "top-end" } })
    local popover = ui:find({ class = "menu-shell", hidden = true })
    h.expect(popover.attrs.anchor).equals("top-right")
    h.expect(popover.attrs.gravity).equals("top-left")
end)
