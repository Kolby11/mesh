local test = require("mesh.test")

local function event(h, id, title, hours, extra)
    local record = {
        id = id, title = title, location = "", start = h.now() + hours * 3600,
        finish = h.now() + hours * 3600 + 1800, all_day = false, calendar = "home",
    }
    for key, value in extra or {} do record[key] = value end
    return record
end

local function task(id, title, done, due)
    return { id = id, title = title, done = done == true, due = due or "", created = 0 }
end

local function index_in(list, needle)
    for index, value in list do
        if value == needle then return index end
    end
    return nil
end

local OUTPUT = { width = 1920, height = 1080 }

test("desktop letters respect preview privacy without losing dismissal", function(h)
    local ui = h.mount({ output = OUTPUT, services = {
        ["mesh.notifications"] = { available = true, banner_content = "app", notifications = {
            { id = 15, app_name = "Mail", summary = "Private appointment", body = "Private details" },
        } },
    } })
    h.expect(ui:text()).contains("Mail").lacks("Private appointment")
    h.service("mesh.notifications", { banner_content = "hide" })
    h.expect(ui:text()).contains("Details hidden").lacks("Mail").lacks("Private appointment")
    local button = ui:find({ class = "pp-letter" })
    h.expect(string.find(button.name, "Private", 1, true)).equals(nil)
    button:click()
    h.expect(ui:calls("mesh.notifications")[1].args.id).equals(15)
    h.expect(ui:diagnostics()).count(0)
end)

test("the agenda lists events in start order", function(h)
    local ui = h.mount({
        output = OUTPUT,
        services = {
            ["mesh.calendar"] = { upcoming = {
                event(h, "b", "Proofs to the printer", 52, { location = "Kníhtlač" }),
                event(h, "a", "Tea with Marta", 2),
                event(h, "c", "Day of rest", 80, { all_day = true }),
            } },
            ["mesh.tasks"] = { tasks = {} },
        },
    })
    h.expect(ui:diagnostics()).count(0)
    local text = ui:text()
    local first, second, third = index_in(text, "Tea with Marta"), index_in(text, "Proofs to the printer"), index_in(text, "Day of rest")
    h.expect(first).exists()
    h.expect(second).above(first)
    h.expect(third).above(second)
    h.expect(text).contains("Kníhtlač")
    h.expect(text).contains("all day")
    h.expect(text).lacks("Nothing in the calendar.")
    h.expect(ui:all({ class = "pp-event" })).count(3)
end)

test("an empty calendar and an empty list say so", function(h)
    local ui = h.mount({
        output = OUTPUT,
        services = { ["mesh.calendar"] = { upcoming = {} }, ["mesh.tasks"] = { tasks = {} } },
    })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("Nothing in the calendar.")
    h.expect(ui:text()).contains("Nothing written down yet.")
    h.expect(ui:all({ role = "checkbox" })).count(0)
end)

test("ticking an item toggles it through the task service", function(h)
    local ui = h.mount({
        output = OUTPUT,
        services = { ["mesh.tasks"] = { tasks = { task("3", "Post the letter", false, "2001-01-01"), task("4", "Wind the clock", true) } } },
    })
    h.expect(ui:text()).contains("1 open")
    h.expect(ui:all({ class = "pp-item-late" })).count(1)
    h.expect(ui:find({ role = "checkbox", name = "Wind the clock" }).checked).equals(true)
    ui:find({ role = "checkbox", name = "Post the letter" }):click()
    local calls = ui:calls("mesh.tasks")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("toggle")
    h.expect(calls[1].status).equals("completed")
    h.expect(calls[1].args.id).equals("3")
end)

test("writing, rewording, removing and clearing call the task service", function(h)
    local ui = h.mount({
        output = OUTPUT,
        services = { ["mesh.tasks"] = { tasks = { task("3", "Post the letter"), task("4", "Wind the clock", true) } } },
    })
    ui:find({ ref = "agendaInput" }):type("Buy ink")
    ui:press("Enter")
    h.advance(50)
    h.expect(ui:find({ ref = "agendaInput" }).value).equals("")
    ui:find({ role = "button", name = "Rename Post the letter" }):click()
    h.advance(50)
    local field = ui:find({ ref = "renameInput" })
    field:set_value("")
    field:type("Post both letters")
    ui:press("Enter")
    ui:find({ role = "button", name = "Remove Wind the clock" }):click()
    ui:find({ role = "button", name = "Clear finished items" }):click()
    local calls = ui:calls("mesh.tasks")
    h.expect(calls).count(4)
    h.expect(calls[1].method).equals("add")
    h.expect(calls[1].args.title).equals("Buy ink")
    h.expect(calls[2].method).equals("rename")
    h.expect(calls[2].args).equals({ id = "3", title = "Post both letters" })
    h.expect(calls[3].method).equals("remove")
    h.expect(calls[3].args.id).equals("4")
    h.expect(calls[4].method).equals("clear_done")
end)

test("the agenda is translated to Slovak", function(h)
    local ui = h.mount({
        output = OUTPUT,
        settings = { shell = { i18n = { locale = "sk" } } },
        services = { ["mesh.calendar"] = { upcoming = {} }, ["mesh.tasks"] = { tasks = { task("1", "Kúpiť atrament") } } },
    })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("V kalendári nič nie je.")
    h.expect(ui:text()).contains("ÚLOHY")
    h.expect(ui:find({ role = "button", name = "Premenovať Kúpiť atrament" })).exists()
end)

test("the calendar distinguishes an unavailable source from an empty one", function(h)
    local ui = h.mount({ output = OUTPUT })
    h.expect(ui:text()).contains("Calendar unavailable.").lacks("Nothing in the calendar.")
    h.service("mesh.calendar", { available = true, upcoming = {} })
    h.expect(ui:text()).contains("Nothing in the calendar.").lacks("Calendar unavailable.")
    h.service("mesh.calendar", { upcoming = { event(h, "a", "Workshop", 1) } })
    h.expect(ui:text()).contains("Workshop").lacks("Calendar unavailable.")
    h.service("mesh.calendar", { available = false })
    h.expect(ui:text()).contains("Calendar unavailable.").lacks("Workshop")
    h.expect(ui:diagnostics()).count(0)
end)

for _, locale in { "en", "sk" } do
    test("distant event dates and times stay legible in " .. locale, function(h)
        local ui = h.mount({
            output = { width = 1366, height = 768 },
            settings = { shell = { i18n = { locale = locale } } },
            services = { ["mesh.calendar"] = { upcoming = {
                event(h, "a", "Workshop", 118, { location = "Studio" }),
                event(h, "b", "Conference", 160, { all_day = true }),
            } } },
        })
        local days = ui:all({ class = "pp-event-day" })
        local times = ui:all({ class = "pp-event-time" })
        h.expect(days).count(2)
        h.expect(times).count(2)
        h.expect(times[1].attrs.content).contains(":")
        h.expect(times[2].attrs.content).equals(locale == "sk" and "celý deň" or "all day")
        for index, row in ui:all({ class = "pp-event" }) do
            local day, time = days[index].rect, times[index].rect
            h.expect(day.y + day.height <= time.y).truthy()
            h.expect(time.y + time.height <= row.rect.y + row.rect.height).truthy()
            h.expect(time.height).above(12)
            h.expect(row.name).contains(times[index].attrs.content)
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("a full day leaves the task input reachable on a short display", function(h)
    local events, tasks = {}, {}
    for i = 1, 5 do events[i] = event(h, "e" .. i, "Meeting " .. i, 50 + i, { location = "Studio" }) end
    for i = 1, 12 do tasks[i] = task("t" .. i, "Follow up " .. i) end
    local ui = h.mount({
        output = { width = 1366, height = 768 },
        services = {
            ["mesh.calendar"] = { upcoming = events },
            ["mesh.tasks"] = { tasks = tasks },
        },
    })
    local agenda = ui:find({ class = "pp-agenda" })
    local input = ui:find({ ref = "agendaInput" }).rect
    local last = ui:find({ class = "pp-listening" }).rect
    local bottom = agenda.rect.y + agenda.rect.height
    h.expect(input.y).above(bottom)
    local distance = input.y + input.height - bottom + 42
    h.expect(last.y - input.y).above(input.height + 42)
    agenda:scroll_to(distance)
    h.advance(500)
    local revealed = ui:find({ ref = "agendaInput" })
    h.expect(revealed.rect.y + revealed.rect.height).below(bottom)
    revealed:tap()
    h.expect(ui:find({ ref = "agendaInput" }).focused).truthy()
    h.expect(ui:diagnostics()).count(0)
end)
