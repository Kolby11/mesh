local test = require("mesh.test")

local function displayed(ui)
    for _, text in ui:text() do
        if string.match(text, "^%d%d%d%d%-%d%d%-%d%d$") then return text end
    end
    error("missing lunar date")
end

test("the lunar date follows local midnight until a day is selected", function(h)
    local ui = h.mount({ fixture = "almanac.mesh" })
    local date = displayed(ui)
    h.expect(date).equals(os.date("%Y-%m-%d", h.now()))
    h.advance(25 * 60 * 60 * 1000)
    h.expect(displayed(ui)).differs(date)
    h.expect(displayed(ui)).equals(os.date("%Y-%m-%d", h.now()))
    ui:find({ ref = "nextLunarDay" }):press("Enter")
    local selected = displayed(ui)
    h.expect(selected > os.date("%Y-%m-%d", h.now())).truthy()
    h.advance(25 * 60 * 60 * 1000)
    h.expect(displayed(ui)).equals(selected)
    ui:find({ role = "button", name = "Today" }):click()
    h.expect(displayed(ui)).equals(os.date("%Y-%m-%d", h.now()))
    h.advance(25 * 60 * 60 * 1000)
    h.expect(displayed(ui)).differs(selected)
    h.expect(displayed(ui)).equals(os.date("%Y-%m-%d", h.now()))
    h.expect(ui:diagnostics()).count(0)
end)
