-- The editor's undo history and region rows, apart from the service calls.

local M = {}

function M.copy_nodes(nodes)
    local copy = {}
    for index, node in ipairs(nodes or {}) do
        copy[index] = { id = node.id, use = node.use, props = table.clone(node.props or {}) }
    end
    return copy
end

-- Regions as the editor shows them: which node is first or last, and whether
-- another region accepts the same components.
function M.rows(slots)
    local rows, by_contract = {}, {}
    for index, slot in ipairs(slots or {}) do
        local nodes = M.copy_nodes(slot.nodes)
        for position, node in ipairs(nodes) do
            node.first = position == 1
            node.last = position == #nodes
        end
        rows[index] = {
            key = tostring(slot.root_instance) .. "/" .. tostring(slot.name),
            root_instance = slot.root_instance, name = slot.name, contract = slot.contract, nodes = nodes,
        }
        by_contract[slot.contract] = (by_contract[slot.contract] or 0) + 1
    end
    for _, row in ipairs(rows) do row.has_targets = by_contract[row.contract] > 1 end
    return rows
end

local function with(histories, key, list)
    local copy = table.clone(histories)
    copy[key] = list
    return copy
end

local function pushed(histories, key, nodes)
    local list = table.clone(histories[key] or {})
    list[#list + 1] = M.copy_nodes(nodes)
    return with(histories, key, list)
end

local function counts(histories)
    local result = {}
    for key, list in pairs(histories) do result[key] = #list end
    return result
end

-- A history is never changed in place, so the one from before an edit can be
-- put back when the shell refuses that edit.
M.EMPTY = { undo = {}, redo = {} }

function M.record(history, key, nodes)
    return { undo = pushed(history.undo, key, nodes), redo = with(history.redo, key, {}) }
end

-- Steps back ("undo") or forward ("redo") from `nodes`. Returns the new
-- history and the nodes to apply, or nil when there is nothing to step to.
function M.step(history, direction, key, nodes)
    local other = direction == "undo" and "redo" or "undo"
    local list = table.clone(history[direction][key] or {})
    local target = table.remove(list)
    if not target then return nil end
    return { [direction] = with(history[direction], key, list), [other] = pushed(history[other], key, nodes) }, target
end

function M.counts(history)
    return counts(history.undo), counts(history.redo)
end

function M.display_value(value)
    return value == nil and "" or tostring(value)
end

-- The reason an edit was refused, or nil when the shell stored it.
function M.refusal(completion)
    local result = type(completion) == "table" and completion.result or nil
    if type(result) == "table" and result.ok ~= false then return nil end
    return tostring(type(result) == "table" and result.error or "the shell refused the edit")
end

return M
