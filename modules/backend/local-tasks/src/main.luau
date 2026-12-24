-- A task list in `self.storage`. Due dates are calendar dates
-- (`YYYY-MM-DD`), not instants, so they mean the same day in every time zone.

local MAX_TASKS = 500
local MAX_TITLE_LENGTH = 300
local MONTH_DAYS = { 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31 }

state = { available = false, tasks = {} }

local next_id = 1

-- Whole characters only: a cut inside one leaves text no snapshot can carry.
local function shorten(text, limit)
    if #text <= limit then return text end
    while limit > 0 do
        local next_byte = string.byte(text, limit + 1)
        if next_byte < 0x80 or next_byte >= 0xC0 then break end
        limit -= 1
    end
    return string.sub(text, 1, limit)
end

local function clean_title(value)
    if type(value) ~= "string" then return nil end
    local title = value:gsub("[%c]+", " "):gsub("^%s+", ""):gsub("%s+$", "")
    if title == "" or not utf8.len(title) then return nil end
    return shorten(title, MAX_TITLE_LENGTH)
end

local function clean_due(value)
    if type(value) ~= "string" then return "" end
    local year, month, day = value:match("^(%d%d%d%d)-(%d%d)-(%d%d)$")
    year, month, day = tonumber(year), tonumber(month), tonumber(day)
    if not year or month < 1 or month > 12 or day < 1 then return "" end
    local leap = year % 4 == 0 and (year % 100 ~= 0 or year % 400 == 0)
    if day > (month == 2 and leap and 29 or MONTH_DAYS[month]) then return "" end
    return value
end

local function publish(self, tasks)
    state = { available = true, tasks = tasks }
    self.storage.tasks = tasks
    self.storage.next_id = next_id
end

local function index_of(id)
    for index, task in state.tasks do
        if task.id == id then return index end
    end
    return nil
end

local function change(self, edit)
    local id = mesh.service.payload().id
    local index = index_of(id)
    if not index then return { ok = false, error = "unknown_task" } end
    local tasks = table.clone(state.tasks)
    local task = table.clone(tasks[index])
    local failure = edit(task)
    if failure then return { ok = false, error = failure } end
    tasks[index] = task
    publish(self, tasks)
    return { ok = true }
end

function start(self)
    local saved = self.storage
    local tasks, taken = {}, {}
    next_id = math.max(math.floor(tonumber(saved.next_id) or 1), 1)
    if type(saved.tasks) == "table" then
        for _, record in saved.tasks do
            local number = type(record) == "table" and tonumber(record.id)
            if number and number < 2 ^ 53 then next_id = math.max(next_id, math.floor(number) + 1) end
        end
        for _, record in saved.tasks do
            local title = type(record) == "table" and clean_title(record.title)
            if title and #tasks < MAX_TASKS then
                local id = record.id ~= nil and tostring(record.id)
                if not id or taken[id] then
                    id = tostring(next_id)
                    next_id += 1
                end
                taken[id] = true
                tasks[#tasks + 1] = {
                    id = id,
                    title = title,
                    done = record.done == true,
                    due = clean_due(record.due),
                    created = tonumber(record.created) or 0,
                }
            end
        end
    end
    state = { available = true, tasks = tasks }
end

function on_command_add(self)
    local payload = mesh.service.payload()
    local title = clean_title(payload.title)
    if not title then return { ok = false, error = "empty_title" } end
    if #state.tasks >= MAX_TASKS then return { ok = false, error = "task_limit" } end
    local tasks = table.clone(state.tasks)
    tasks[#tasks + 1] = {
        id = tostring(next_id),
        title = title,
        done = false,
        due = clean_due(payload.due),
        created = os.time(),
    }
    next_id += 1
    publish(self, tasks)
    return { ok = true }
end

function on_command_toggle(self)
    return change(self, function(task)
        task.done = not task.done
    end)
end

function on_command_rename(self)
    local title = clean_title(mesh.service.payload().title)
    return change(self, function(task)
        if not title then return "empty_title" end
        task.title = title
    end)
end

function on_command_set_due(self)
    local due = clean_due(mesh.service.payload().due)
    return change(self, function(task)
        task.due = due
    end)
end

function on_command_remove(self)
    local index = index_of(mesh.service.payload().id)
    if not index then return { ok = false, error = "unknown_task" } end
    local tasks = table.clone(state.tasks)
    table.remove(tasks, index)
    publish(self, tasks)
    return { ok = true }
end

function on_command_clear_done(self)
    local tasks = {}
    for _, task in state.tasks do
        if not task.done then tasks[#tasks + 1] = task end
    end
    publish(self, tasks)
    return { ok = true }
end
