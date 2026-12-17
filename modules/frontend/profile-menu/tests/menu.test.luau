local test = require("mesh.test")

-- mesh.packages is the shell's own service over the private config, which
-- holds exactly one profile, `test`; switching between profiles and the
-- filter shown for more than six cannot be reached from here.

test("the active profile is a checked, labelled row", function(h)
    local ui = h.mount()
    h.expect(ui:text()).contains("Switch shell")
    local row = ui:find({ role = "menuitemradio" })
    h.expect(row.name).equals("Test")
    h.expect(row.attrs["aria-checked"]).equals("true")
    h.expect(row.classes).contains("row-active")
    h.expect(ui:find({ class = "row-check" }).visible).truthy()
    h.expect(ui:find({ class = "rows" }).attrs["aria-label"]).equals("Profiles")
    -- Fewer than seven profiles need no filter.
    h.expect(ui:query({ ref = "profileFilter" })).missing()
    h.expect(ui:query({ class = "empty" })).missing()
end)

test("the list is as tall as its rows", function(h)
    local ui = h.mount()
    h.expect(ui:find({ class = "results" }).rect.height).equals(40)
end)

test("choosing the active profile starts no switch", function(h)
    local ui = h.mount()
    ui:find({ role = "menuitemradio" }):click()
    h.advance(100)
    ui:find({ role = "menuitemradio" }):press("Enter")
    h.advance(100)
    h.expect(ui:text()).lacks("Switching")
    h.expect(ui:query({ role = "status" })).missing()
    h.expect(ui:find({ role = "menuitemradio" }).attrs["aria-checked"]).equals("true")
    h.expect(ui:diagnostics()).count(0)
end)

test("labels follow the shell's language", function(h)
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:text()).contains("Prepnúť prostredie").lacks("Switch shell")
    h.expect(ui:find({ role = "menuitemradio" }).name).equals("Test")
end)
