local test = require("mesh.test")

local function notes(ui)
    local found = {}
    for _, el in ui:all({ class = "notes-text" }) do found[#found + 1] = el.text end
    return found
end

test("the notes card follows the list the board owns", function(h)
    local ui = h.mount()
    ui:all({ class = "widget-edit" })[1]:click()
    h.advance(300)
    ui:find({ name = "Add Notes" }):click()
    ui:find({ class = "library-done" }):click()
    h.advance(300)
    h.expect(notes(ui)).equals({})
    for _, text in { "milk", "bread" } do
        ui:find({ role = "text-input" }):type(text)
        ui:find({ class = "notes-add" }):click()
        h.advance(50)
    end
    h.expect(notes(ui)).equals({ "bread", "milk" })
    ui:all({ class = "notes-remove" })[1]:click()
    h.advance(50)
    h.expect(notes(ui)).equals({ "milk" })
end)
