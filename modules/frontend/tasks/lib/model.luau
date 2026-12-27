-- Model for `mesh.tasks`. It holds no state: every function reads the
-- service when called, so a view stays reactive by calling it in an effect.
-- Due dates are calendar dates (`YYYY-MM-DD`); formatting them is the view's.
local model = {}

local found, tasks = pcall(require, "mesh.tasks@>=1.0")
if not found then
    tasks = nil
end

local function ready()
    return tasks ~= nil and tasks.available == true
end

local function trimmed(value)
    if type(value) ~= "string" then return "" end
    return (value:gsub("^%s+", ""):gsub("%s+$", ""))
end

function model.available()
    return ready()
end

-- `{ year, month, day }` of a due date, or nil when it is unset or malformed.
function model.date_parts(due)
    if type(due) ~= "string" then return nil end
    local year, month, day = due:match("^(%d%d%d%d)-(%d%d)-(%d%d)$")
    if not year then return nil end
    return { year = tonumber(year), month = tonumber(month), day = tonumber(day) }
end

-- The due date `days` after the local day of `now`.
function model.date_after(now, days)
    local today = os.date("*t", now)
    local stamp = os.time({ year = today.year, month = today.month, day = today.day + days, hour = 12 })
    return os.date("!%Y-%m-%d", stamp)
end

-- Tasks in the order they were added, each with `overdue` relative to the
-- local day of `now`, plus `open` and `done` counts.
function model.list(now)
    local result = { tasks = {}, open = 0, done = 0, available = ready() }
    if not ready() or type(tasks.tasks) ~= "table" then return result end
    local today = os.date("%Y-%m-%d", now or os.time())
    for _, task in tasks.tasks do
        if type(task) == "table" and type(task.id) == "string" then
            local done = task.done == true
            local due = model.date_parts(task.due) and task.due or ""
            result.tasks[#result.tasks + 1] = {
                id = task.id,
                title = tostring(task.title or ""),
                done = done,
                due = due,
                overdue = due ~= "" and not done and due < today,
            }
            if done then result.done += 1 else result.open += 1 end
        end
    end
    return result
end

function model.add(title, due)
    local text = trimmed(title)
    if text == "" or not ready() then return false end
    tasks.add(text, model.date_parts(due) and due or "")
    return true
end

function model.toggle(id)
    if type(id) ~= "string" or not ready() then return false end
    tasks.toggle(id)
    return true
end

function model.remove(id)
    if type(id) ~= "string" or not ready() then return false end
    tasks.remove(id)
    return true
end

function model.rename(id, title)
    local text = trimmed(title)
    if type(id) ~= "string" or text == "" or not ready() then return false end
    tasks.rename(id, text)
    return true
end

function model.set_due(id, due)
    if type(id) ~= "string" or not ready() then return false end
    tasks.set_due(id, model.date_parts(due) and due or "")
    return true
end

function model.clear_done()
    if not ready() then return false end
    tasks.clear_done()
    return true
end

return model
