local test = require("mesh.test")

local function mount(h, locale)
    return h.mount({
        fixture = "bar.mesh",
        output = { width = 1366, height = 768 },
        theme = "@mesh/material",
        settings = { shell = { i18n = { locale = locale or "en" } } },
    })
end

local function trigger(ui)
    return ui:find({ ref = "clockButton" })
end

local function month(ui)
    return ui:find({ class = "clock-month" }).text
end

test("the two-line clock fits a navigation bar and follows the minute", function(h)
    local ui = mount(h)
    local button = trigger(ui)
    h.expect(button.role).equals("button")
    h.expect(button.focusable).truthy()
    h.expect(button.expanded).falsy()
    h.expect(button.attrs["aria-label"]).contains("Calendar").contains(os.date("%Y", h.now()))
    h.expect(button.attrs["aria-haspopup"]).equals("true")
    local time = ui:find({ class = "clock-time" })
    local date = ui:find({ class = "clock-date" })
    h.expect(time.rect.y >= button.rect.y).truthy()
    h.expect(time.rect.y + time.rect.height <= date.rect.y).truthy()
    h.expect(date.rect.y + date.rect.height <= button.rect.y + button.rect.height).truthy()
    h.expect(ui:query({ class = "clock-month" })).missing()
    h.advance(61000)
    h.expect(ui:find({ class = "clock-time" }).text).differs(time.text)
    h.expect(trigger(ui).name).differs(button.name)
    h.expect(ui:diagnostics()).count(0)
end)

test("Enter opens a six-week month and Escape returns focus to the clock", function(h)
    local ui = mount(h)
    trigger(ui):press("Enter")
    h.advance(300)
    h.expect(ui:popups()).count(1)
    h.expect(trigger(ui).expanded).truthy()
    h.expect(ui:all({ class = "clock-weekday", hidden = true })).count(7)
    h.expect(ui:all({ class = "clock-day" })).count(42)
    local today = ui:find({ class = "clock-current" })
    h.expect(today.text).equals(tostring(os.date("*t", h.now()).day))
    h.expect(today.attrs["aria-label"]).contains(os.date("%Y", h.now()))
    h.expect(month(ui)).contains(os.date("%Y", h.now()))
    h.expect(ui:accessibility_issues()).count(0)
    ui:press("Escape")
    h.advance(300)
    h.expect(ui:popups()).count(0)
    h.expect(trigger(ui).expanded).falsy()
    h.expect(trigger(ui).focused).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("paging the open calendar leaves the displayed date alone", function(h)
    local ui = mount(h)
    trigger(ui):tap()
    h.advance(300)
    local current = month(ui)
    local label = trigger(ui).name
    ui:find({ role = "button", name = "Previous month" }):click()
    h.expect(month(ui)).differs(current)
    ui:find({ role = "button", name = "Next month" }):click()
    h.expect(month(ui)).equals(current)
    ui:press("PageDown")
    h.expect(month(ui)).differs(current)
    ui:press("PageUp")
    h.expect(month(ui)).equals(current)
    ui:press("PageDown")
    ui:press("PageDown")
    h.expect(ui:query({ class = "clock-current" })).missing()
    ui:press("Home")
    h.expect(month(ui)).equals(current)
    h.expect(trigger(ui).name).equals(label)
    h.expect(ui:diagnostics()).count(0)
end)

test("a fresh Slovak calendar returns to this month after dismissal", function(h)
    local ui = mount(h, "sk")
    h.expect(trigger(ui).attrs["aria-label"]).contains("Kalendár")
    trigger(ui):tap()
    h.advance(300)
    local current = month(ui)
    ui:find({ role = "button", name = "Nasledujúci mesiac" }):click()
    h.expect(month(ui)).differs(current)
    ui:find({ role = "button", name = "Dnes" }):click()
    h.expect(month(ui)).equals(current)
    ui:find({ role = "button", name = "Predchádzajúci mesiac" }):click()
    ui:press("Escape")
    h.advance(300)
    trigger(ui):tap()
    h.advance(300)
    h.expect(month(ui)).equals(current)
    h.expect(ui:diagnostics()).count(0)
end)

for edge, side in { top = "bottom", bottom = "top", right = "left", left = "right" } do
    test("the calendar opens inward from " .. edge, function(h)
        local ui = h.mount({
            settings = { ["@mesh/clock-widget#test"] = { surface = { anchor = edge } } },
        })
        local popup = ui:find({ class = "clock-popover", hidden = true }).attrs
        h.expect(popup.anchor).equals(side)
        h.expect(popup.gravity).equals(side)
        h.expect(tonumber(popup["offset-x"])).equals(edge == "left" and 8 or edge == "right" and -8 or 0)
        h.expect(tonumber(popup["offset-y"])).equals(edge == "top" and 8 or edge == "bottom" and -8 or 0)
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("the localized month and date fit between light theme controls", function(h)
    local ui = h.mount({
        fixture = "bar.mesh",
        theme = "@mesh/material",
        settings = { shell = { i18n = { locale = "sk" }, theme = { mode = "light" } } },
    })
    trigger(ui):tap()
    h.advance(300)
    for _ = 1, 12 do
        local steps = ui:all({ class = "clock-step" })
        local title = ui:find({ class = "clock-month" }).rect
        h.expect(title.x >= steps[1].rect.x + steps[1].rect.width).truthy()
        h.expect(title.x + title.width <= steps[2].rect.x).truthy()
        steps[2]:click()
    end
    local long = ui:find({ class = "clock-long-date" }).rect
    h.expect(long.x + long.width <= ui:find({ class = "clock-today" }).rect.x).truthy()
    h.expect(ui:accessibility_issues()).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("the calendar follows the first weekday across locales and a saved legacy value", function(h)
    for _, case in {
        { locale = "en", value = "saturday", first = "Sat", wday = 7 },
        { locale = "sk", value = "sunday", first = "ne", wday = 1 },
        { locale = "en", value = "monday", first = "Mon", wday = 2 },
        { locale = "en", first = "Sun", wday = 1 },
    } do
        local ui = h.mount({
            fixture = "bar.mesh",
            settings = {
                shell = { i18n = { locale = case.locale, first_day = case.value } },
                ["@mesh/settings"] = { props = { global = { first_day = "sunday" } } },
            },
        })
        trigger(ui):tap()
        h.advance(300)
        local names = ui:all({ class = "clock-weekday", hidden = true })
        h.expect(names[1].attrs.content).equals(case.first)
        local column = (os.date("*t", h.now()).wday - case.wday) % 7 + 1
        local date = ui:find({ class = "clock-current" }).rect
        local heading = names[column].rect
        h.expect(math.abs(date.x + date.width / 2 - heading.x - heading.width / 2)).below(2)
        h.expect(ui:diagnostics()).count(0)
    end
end)

test("the calendar keeps Today reachable on a short and narrow screen", function(h)
    local ui = h.mount({
        fixture = "bar.mesh",
        output = { width = 260, height = 260 },
        safe_area = { top = 40, bottom = 16 },
        theme = "@mesh/material",
    })
    trigger(ui):tap()
    h.advance(300)
    local panel = ui:find({ class = "clock-calendar" })
    h.expect(panel.rect.width).below(261)
    h.expect(panel.rect.height).below(205)
    local title = month(ui)
    ui:find({ role = "button", name = "Next month" }):click()
    h.expect(month(ui)).differs(title)
    local reset = ui:find({ class = "clock-today" }).rect
    local offset = reset.y + reset.height - panel.rect.y - panel.rect.height + 8
    h.expect(offset).above(0)
    panel:scroll_to(offset)
    h.advance(400)
    local today = ui:find({ class = "clock-today" })
    h.expect(today.surface).equals(panel.surface)
    h.expect(today.rect.y + today.rect.height / 2).below(panel.rect.y + panel.rect.height)
    today:tap()
    h.expect(month(ui)).equals(title)
    h.expect(ui:diagnostics()).count(0)
end)
