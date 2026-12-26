local test = require("mesh.test")

test("typing in the search filters the rows", function(h)
    local ui = h.mount()
    h.expect(#ui:all({ class = "row" })).above(1)
    ui:find({ ref = "search" }):type("close")
    local rows = ui:all({ class = "row" })
    h.expect(rows).count(1)
    h.expect(ui:text()).contains("Close help")
end)

test("a search with no match says so", function(h)
    local ui = h.mount()
    ui:find({ ref = "search" }):type("zzzz")
    h.expect(ui:all({ class = "row" })).count(0)
    h.expect(ui:query({ class = "empty" })).exists()
end)

test("the next key pressed on a capturing row becomes its binding", function(h)
    local ui = h.mount()
    ui:find({ ref = "search" }):type("close")
    ui:find({ class = "row" }):click()
    h.expect(ui:text()).contains("Press a key…")
    ui:find({ class = "row" }):press("q")
    -- The binding returns through the settings store, which writes on a worker.
    for _ = 1, 100 do
        if ui:find({ class = "keycap" }).text == "Q" then break end
        h.advance(50)
    end
    h.expect(ui:text()).lacks("Press a key…")
    h.expect(ui:find({ class = "keycap" }).text).equals("Q")
end)
