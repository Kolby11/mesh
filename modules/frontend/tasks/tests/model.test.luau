local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.tasks@>=1.0" then
            if service == nil then error("service unavailable") end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/tasks/model")
    require = real_require
    assert(ok, result)
    return result
end

local function recorder(state)
    local calls = {}
    for _, name in { "add", "toggle", "remove", "rename", "set_due", "clear_done" } do
        state[name] = function(...)
            calls[#calls + 1] = { name, ... }
        end
    end
    return state, calls
end

test("without a provider the list is empty and actions do nothing", function(h)
    local tasks = load_with(nil)
    local list = tasks.list(h.now())
    h.expect(list.available).equals(false)
    h.expect(list.tasks).count(0)
    h.expect(tasks.add("Buy ink", "")).equals(false)
    h.expect(tasks.toggle("1")).equals(false)
end)

test("list counts open and done tasks and marks overdue ones", function(h)
    local today = os.date("%Y-%m-%d", h.now())
    local tasks = load_with({ available = true, tasks = {
        { id = "1", title = "Late", done = false, due = "2001-02-03" },
        { id = "2", title = "Late but done", done = true, due = "2001-02-03" },
        { id = "3", title = "Today", done = false, due = today },
        { id = "4", title = "Bad date", done = false, due = "soon" },
        "not a task",
    } })
    local list = tasks.list(h.now())
    h.expect(list.tasks).count(4)
    h.expect(list.open).equals(3)
    h.expect(list.done).equals(1)
    h.expect(list.tasks[1].overdue).equals(true)
    h.expect(list.tasks[2].overdue).equals(false)
    h.expect(list.tasks[3].overdue).equals(false)
    h.expect(list.tasks[4].due).equals("")
end)

test("due dates step by local days", function(h)
    local tasks = load_with(nil)
    local today = tasks.date_after(h.now(), 0)
    h.expect(today).equals(os.date("%Y-%m-%d", h.now()))
    local parts = tasks.date_parts(tasks.date_after(h.now(), 7))
    local noon = os.time({ year = parts.year, month = parts.month, day = parts.day, hour = 12 })
    local base = tasks.date_parts(today)
    local base_noon = os.time({ year = base.year, month = base.month, day = base.day, hour = 12 })
    h.expect(math.floor((noon - base_noon) / 86400 + 0.5)).equals(7)
    h.expect(tasks.date_parts("2026-13")).equals(nil)
end)

test("actions trim titles, reject empty ones and drop malformed due dates", function(h)
    local service, calls = recorder({ available = true, tasks = {} })
    local tasks = load_with(service)
    h.expect(tasks.add("   ", "")).equals(false)
    h.expect(tasks.add("  Buy ink ", "tomorrow")).equals(true)
    h.expect(tasks.rename("4", " ")).equals(false)
    h.expect(tasks.rename("4", " Buy red ink")).equals(true)
    h.expect(tasks.set_due("4", "2026-12-31")).equals(true)
    h.expect(tasks.toggle("4")).equals(true)
    h.expect(tasks.remove("4")).equals(true)
    h.expect(tasks.clear_done()).equals(true)
    h.expect(calls).equals({
        { "add", "Buy ink", "" },
        { "rename", "4", "Buy red ink" },
        { "set_due", "4", "2026-12-31" },
        { "toggle", "4" },
        { "remove", "4" },
        { "clear_done" },
    })
end)
