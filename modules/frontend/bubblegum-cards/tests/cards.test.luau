local test = require("mesh.test")

local BUBBLEGUM = "@bubblegum/theme"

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

test("events render in start order with the nearest three", function(h)
    local ui = h.mount({
        theme = BUBBLEGUM,
        services = {
            ["mesh.calendar"] = { upcoming = {
                event(h, "c", "Dentist", 50),
                event(h, "a", "Stand-up", 1, { location = "Room 4" }),
                event(h, "d", "Far away", 90),
                event(h, "b", "Lunch with Ema", 3),
            } },
            ["mesh.tasks"] = { tasks = {} },
        },
    })
    h.expect(ui:diagnostics()).count(0)
    local text = ui:text()
    local first, second, third = index_in(text, "Stand-up"), index_in(text, "Lunch with Ema"), index_in(text, "Dentist")
    h.expect(first).exists()
    h.expect(second).above(first)
    h.expect(third).above(second)
    h.expect(text).lacks("Far away")
    h.expect(text).contains("Room 4")
    h.expect(text).lacks("nothing planned")
    h.expect(ui:all({ class = "bc-event" })).count(3)
    h.expect(ui:all({ class = "bc-day-today" })).count(1)
    h.expect(#ui:all({ class = "bc-dot-on" })).above(0)
end)

test("an all-day event says so and a finished event is left out", function(h)
    local ui = h.mount({
        theme = BUBBLEGUM,
        services = { ["mesh.calendar"] = { upcoming = {
            event(h, "old", "Already over", -5),
            event(h, "day", "Day off", 30, { all_day = true, finish = h.now() + 30 * 3600 + 86400 }),
        } } },
    })
    h.expect(ui:text()).contains("Day off")
    h.expect(ui:text()).contains("all day")
    h.expect(ui:text()).lacks("Already over")
end)

test("no events and no tasks show both empty states", function(h)
    local ui = h.mount({
        theme = BUBBLEGUM,
        services = { ["mesh.calendar"] = { upcoming = {} }, ["mesh.tasks"] = { tasks = {} } },
    })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("nothing planned")
    h.expect(ui:text()).contains("nothing yet")
    h.expect(ui:text()).contains("add your first task below")
    h.expect(ui:all({ class = "bc-event" })).count(0)
    h.expect(ui:all({ role = "checkbox" })).count(0)
end)

test("the month buttons browse and return", function(h)
    local ui = h.mount({ theme = BUBBLEGUM })
    local month = ui:find({ class = "bc-band-month" }).text
    ui:find({ role = "button", name = "Next month" }):click()
    h.expect(ui:find({ class = "bc-band-month" }).text).differs(month)
    h.expect(ui:all({ class = "bc-day-today" })).count(0)
    ui:find({ role = "button", name = "Back to this month" }):click()
    h.expect(ui:find({ class = "bc-band-month" }).text).equals(month)
end)

test("toggling a task calls the service", function(h)
    local ui = h.mount({
        theme = BUBBLEGUM,
        services = { ["mesh.tasks"] = { tasks = { task("1", "Water the plants"), task("2", "Send invoice", true) } } },
    })
    h.expect(ui:text()).contains("1 to do")
    local box = ui:find({ role = "checkbox", name = "Water the plants" })
    h.expect(box.checked).equals(false)
    h.expect(ui:find({ role = "checkbox", name = "Send invoice" }).checked).equals(true)
    box:click()
    local calls = ui:calls("mesh.tasks")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("toggle")
    h.expect(calls[1].status).equals("completed")
    h.expect(calls[1].args.id).equals("1")
end)

test("typing a task and pressing Enter adds it and clears the field", function(h)
    local ui = h.mount({ theme = BUBBLEGUM, services = { ["mesh.tasks"] = { tasks = {} } } })
    local input = ui:find({ ref = "taskInput" })
    input:type("  Buy stamps ")
    ui:press("Enter")
    local calls = ui:calls("mesh.tasks")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("add")
    h.expect(calls[1].args.title).equals("Buy stamps")
    h.expect(calls[1].args.due).equals("")
    h.advance(50)
    h.expect(ui:find({ ref = "taskInput" }).value).equals("")
    ui:find({ ref = "addButton" }):click()
    h.expect(ui:calls("mesh.tasks")).count(1)
end)

test("remove, rename, due date and clear call their methods", function(h)
    local ui = h.mount({
        theme = BUBBLEGUM,
        services = { ["mesh.tasks"] = { tasks = { task("7", "Call Jana"), task("8", "Old", true) } } },
    })
    ui:find({ role = "button", name = "Due date of Call Jana: none. Change" }):click()
    ui:find({ role = "button", name = "Rename Call Jana" }):click()
    h.advance(50)
    local field = ui:find({ ref = "renameInput" })
    field:set_value("")
    field:type("Call Jana back")
    ui:press("Enter")
    ui:find({ role = "button", name = "Remove Old" }):click()
    ui:find({ role = "button", name = "Clear finished" }):click()
    h.advance(300)
    ui:find({ ref = "clearTasksConfirm" }):click()
    local calls = ui:calls("mesh.tasks")
    h.expect(calls).count(4)
    h.expect(calls[1].method).equals("set_due")
    h.expect(calls[1].args.due).matches("^%d%d%d%d%-%d%d%-%d%d$")
    h.expect(calls[2].method).equals("rename")
    h.expect(calls[2].args.id).equals("7")
    h.expect(calls[2].args.title).equals("Call Jana back")
    h.expect(calls[3].method).equals("remove")
    h.expect(calls[3].args.id).equals("8")
    h.expect(calls[4].method).equals("clear_done")
end)

test("an overdue task is marked and Slovak strings are used", function(h)
    local ui = h.mount({
        theme = BUBBLEGUM,
        settings = { shell = { i18n = { locale = "sk" } } },
        services = {
            ["mesh.calendar"] = { upcoming = {} },
            ["mesh.tasks"] = { tasks = { task("1", "Daňové priznanie", false, "2001-01-01") } },
        },
    })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("Úlohy")
    h.expect(ui:text()).contains("nič v pláne")
    h.expect(ui:text()).contains("zostáva 1")
    h.expect(ui:all({ class = "bc-due-late" })).count(1)
    h.expect(ui:find({ role = "button", name = "Odstrániť Daňové priznanie" })).exists()
end)

local function full_cards(h, width, height, reserved)
    local tasks = {}
    for i = 1, 12 do tasks[i] = task(tostring(i), "Task " .. i) end
    return h.mount({
        theme = BUBBLEGUM,
        output = { width = width, height = height },
        safe_area = { top = reserved },
        services = {
            ["mesh.calendar"] = { upcoming = {
                event(h, "a", "Stand-up", 1, { location = "Studio" }),
                event(h, "b", "Planning", 2, { location = "Office" }),
                event(h, "c", "Meet-up", 3, { location = "Cafe" }),
            } },
            ["mesh.tasks"] = { tasks = tasks },
        },
    })
end

for _, size in { { 1366, 768, 0 }, { 1920, 1080, 52 } } do
    test("three events fit below the desktop widgets at " .. size[2] .. " px", function(h)
        local ui = full_cards(h, size[1], size[2], size[3])
        h.advance(300)
        local function check()
            local cards = ui:all({ class = "bc-card" })
            local calendar, tasks = cards[1].rect, cards[2].rect
            local last = ui:all({ class = "bc-event" })[3].rect
            h.expect(calendar.y >= 310).truthy()
            h.expect(last.y + last.height <= calendar.y + calendar.height).truthy()
            h.expect(calendar.y + calendar.height <= size[2] - size[3]).truthy()
            h.expect(tasks.y + tasks.height <= size[2] - size[3]).truthy()
        end
        check()
        ui:find({ role = "button", name = "Next month" }):tap()
        h.advance(300)
        check()
        ui:find({ role = "button", name = "Back to this month" }):tap()
        h.expect(ui:all({ class = "bc-day-today" })).count(1)
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("short calendars scroll to the agenda and the return button", function(h)
    local ui = full_cards(h, 1366, 600, 0)
    h.advance(300)
    ui:find({ role = "button", name = "Next month" }):tap()
    h.advance(300)
    local calendar = ui:find({ class = "bc-calendar" })
    local bottom = calendar.rect.y + calendar.rect.height
    local back = ui:find({ role = "button", name = "Back to this month" })
    h.expect(bottom <= 600).truthy()
    h.expect(back.rect.y + back.rect.height / 2).above(bottom)
    calendar:wheel(-300)
    h.advance(500)
    local last = ui:all({ class = "bc-event" })[3].rect
    h.expect(last.y + last.height <= bottom).truthy()
    back:tap()
    h.expect(ui:all({ class = "bc-day-today" })).count(1)
    h.expect(ui:diagnostics()).count(0)
end)

test("a narrow output wraps the desktop cards and scrolls to the add field", function(h)
    local ui = full_cards(h, 800, 600, 0)
    h.advance(300)
    local root = ui:find({ class = "bc" }).rect
    local cards = ui:all({ class = "bc-card" })
    local input = ui:find({ ref = "taskInput" }).rect
    local task = cards[2].rect
    local bottom = root.y + root.height
    local y = input.y + input.height / 2
    h.expect(task.x).equals(cards[1].rect.x)
    h.expect(task.y).above(cards[1].rect.y)
    h.expect(y).above(bottom)
    local padding = task.x - root.x
    ui:wheel(root.x + padding / 2, root.y + root.height / 2, -300)
    h.advance(500)
    local field = ui:find({ ref = "taskInput" })
    h.expect(field.rect.y + field.rect.height / 2).below(bottom)
    field:tap()
    h.expect(ui:find({ ref = "taskInput" }).focused).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

for _, height in { 1080, 768 } do
    test("both cards stay on a " .. height .. " px tall screen", function(h)
        local ui = h.mount({ theme = BUBBLEGUM, output = { width = height == 768 and 1366 or 1920, height = height } })
        h.advance(300)
        local cards = ui:all({ class = "bc-card" })
        h.expect(cards).count(2)
        local calendar, tasks = cards[1].rect, cards[2].rect
        h.expect(calendar.y + calendar.height <= height).truthy()
        h.expect(tasks.y + tasks.height <= height).truthy()
        if height == 768 then
            h.expect(tasks.x >= calendar.x + calendar.width).truthy()
        else
            h.expect(tasks.y >= calendar.y + calendar.height).truthy()
        end
        h.expect(ui:diagnostics()).count(0)
    end)
end

for _, size in { { 1920, 1080 }, { 1366, 768 } } do
    test("tasks added later stay inside the surface at " .. size[2] .. " px", function(h)
        local ui = h.mount({
            theme = BUBBLEGUM,
            output = { width = size[1], height = size[2] },
            services = { ["mesh.calendar"] = { upcoming = { event(h, "a", "Stand-up", 1) } }, ["mesh.tasks"] = { tasks = {} } },
        })
        h.advance(300)
        local list = {}
        for index = 1, 12 do
            list[index] = task(tostring(index), "Task " .. index)
            h.service("mesh.tasks", { tasks = list })
            h.advance(100)
        end
        h.expect(ui:all({ class = "bc-task" })).count(12)
        local root = ui:find({ class = "bc" }).rect
        local cards = ui:all({ class = "bc-card" })
        local list = ui:find({ class = "bc-tasks" }).rect
        h.expect(list.y + list.height <= ui:find({ class = "bc-add" }).rect.y).truthy()
        h.expect(cards[2].rect.y + cards[2].rect.height <= root.y + root.height).truthy()
        if size[2] == 768 then
            h.expect(cards[2].rect.x >= cards[1].rect.x + cards[1].rect.width).truthy()
        else
            h.expect(cards[2].rect.y >= cards[1].rect.y + cards[1].rect.height).truthy()
        end
    end)
end

test("calendar busy marks and weekend colors follow the first weekday", function(h)
    local ui = h.mount({
        theme = BUBBLEGUM,
        settings = { shell = { i18n = { first_day = "sunday" } } },
        services = {
            ["mesh.calendar"] = { upcoming = { event(h, "a", "Workshop", 0, { finish = h.now() + 1 }) } },
            ["mesh.tasks"] = { tasks = {} },
        },
    })
    local names = ui:all({ class = "bc-weekday", hidden = true })
    h.expect(names[1].attrs.content).equals("Sun")
    h.expect(names[1].classes).contains("bc-weekend")
    h.expect(names[2].classes).lacks("bc-weekend")
    h.expect(names[7].classes).contains("bc-weekend")
    local today = ui:find({ class = "bc-day-today" }).rect
    local dot = ui:find({ class = "bc-dot-on" }).rect
    h.expect(dot.x >= today.x and dot.x + dot.width <= today.x + today.width).truthy()
    h.expect(dot.y >= today.y and dot.y + dot.height <= today.y + today.height).truthy()
    h.expect(ui:diagnostics()).count(0)
end)
