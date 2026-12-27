-- Large fields of `mesh.theme`. The service leaves them out of a snapshot that
-- would exceed its inline limit, and they are then read from the snapshot's
-- details (04, "Bounded service snapshots and details").
local catalog = {}

-- Compare requests by identity. A switch back to the same theme can put
-- the original key in use again while its older pages are still pending.
local current = nil

local PAGE = 4096
-- Each answer takes a turn of the shell loop, so pages are asked for together.
local BATCH = 12

-- The text of the state `revision` describes, or nil when it has changed.
local function read_text(theme, revision)
    local parts, offset = {}, 0
    while true do
        local reads = {}
        for index = 0, BATCH - 1 do
            local read = theme.read_details(revision, offset + index * PAGE, PAGE)
            if not read then return nil end
            reads[index + 1] = read
        end
        local expected = offset
        for _, read in reads do
            local completion = read:await()
            local page = completion and completion.result or {}
            -- A page may end early, between two characters; the pages asked for
            -- past it then start at the wrong byte and are read again.
            if offset == expected then
                if page.ok ~= true or type(page.data) ~= "string" then return nil end
                if page.revision ~= nil and page.revision ~= revision then return nil end
                parts[#parts + 1] = page.data
                local finish = offset + #page.data
                if page.next_offset == nil or page.next_offset == mesh.json.null then
                    if page.total_bytes ~= nil and finish ~= page.total_bytes then return nil end
                    return table.concat(parts)
                end
                if finish <= offset or page.next_offset ~= finish then return nil end
                offset = page.next_offset
                expected += PAGE
            end
        end
    end
end

-- The complete state `revision` describes, or the newest one when the state
-- changes during the read. Waits for the service, so call it from a task.
function catalog.read_state(theme, revision)
    for _ = 1, 3 do
        local text = read_text(theme, revision)
        if text ~= nil then
            local decoded, full = pcall(mesh.json.decode, text)
            return decoded and type(full) == "table" and full or nil
        end
        local descriptor = theme.details
        if descriptor == nil or descriptor.revision == revision then return nil end
        revision = descriptor.revision
    end
    return nil
end

-- The installed themes, or nil while they are still being read; `onready`
-- then runs once they are here. Details are read again only when the set of
-- installed themes or the active one changes, not with every token edit.
function catalog.themes(theme, onready)
    local inline = theme.themes
    if inline ~= nil then
        current = nil
        return inline
    end
    local revision = theme.details and theme.details.revision
    if revision == nil then
        current = nil
        return nil
    end
    local available = theme.available
    local installed = type(available) == "table" and table.concat(available, "\n") or revision
    local key = tostring(theme.theme_id) .. "\n" .. tostring(theme.mode) .. "\n" .. installed
    if current == nil or key ~= current.key then
        local request = { key = key }
        current = request
        task.spawn(function()
            if current ~= request then return end
            local full = catalog.read_state(theme, revision)
            if current ~= request then return end
            if full == nil or type(full.themes) ~= "table" then
                current = nil
                return
            end
            request.themes = full.themes
            onready()
        end)
    end
    return current and current.themes
end

return catalog
