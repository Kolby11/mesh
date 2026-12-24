local test = require("mesh.test")

local function label(ui)
    return ui:find({ class = "chronograph" }).attrs["aria-label"]
end

test("the clock draws the weekday and time and follows the minute", function(h)
    local ui = h.mount()
    h.expect(ui:all({ class = "letter", hidden = true })).count(3)
    h.expect(ui:all({ class = "digit", hidden = true })).count(5)
    h.expect(label(ui)).contains(os.date("%M", h.now()))
    local before = label(ui)
    h.advance(60000)
    h.expect(label(ui)).differs(before).contains(os.date("%M", h.now()))
    h.expect(ui:diagnostics()).count(0)
end)

test("the date is upper case and localized", function(h)
    local days = { "nedeľa", "pondelok", "utorok", "streda", "štvrtok", "piatok", "sobota" }
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(label(ui)).contains(days[os.date("*t", h.now()).wday])
    local date = ui:find({ class = "date" }).text
    h.expect(date).equals(string.upper(date)).contains(tostring(os.date("*t", h.now()).year))
end)

test("the board scale sizes the date text", function(h)
    local ui = h.mount({ props = { board_scale = 0.5 } })
    h.expect(ui:find({ class = "date" }).attrs.style).contains("26px")
end)
