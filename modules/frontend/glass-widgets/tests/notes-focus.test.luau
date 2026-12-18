local test = require("mesh.test")

local function focused(ui)
    local found = {}
    for _, el in ui:all({}) do
        if el.focused then found[#found + 1] = el.role .. ":" .. (el.classes[1] or "") end
    end
    return found
end

test("the board starts with focus on its edit button and no notes field", function(h)
    local ui = h.mount()
    h.expect(#ui:all({ role = "text-input" })).equals(0)
    h.expect(focused(ui)).equals({ "button:widget-edit" })
end)

test("a notes field added from the library is not focused until the user clicks it", function(h)
    local ui = h.mount()
    ui:all({ class = "widget-edit" })[1]:click()
    h.advance(300)
    ui:find({ name = "Add Notes" }):click()
    ui:find({ class = "library-done" }):click()
    h.advance(300)
    local input = ui:find({ role = "text-input" })
    h.expect(input.focused).equals(false)
    input:tap()
    h.expect(ui:find({ role = "text-input" }).focused).equals(true)
end)
