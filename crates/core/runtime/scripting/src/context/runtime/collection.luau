local create = ...

local function copy(items, freeze)
    local seen, remaining = {}, 16384
    local function visit(value, depth)
        remaining -= 1
        assert(remaining >= 0 and depth <= 32, "collection exceeds data limit")
        local kind = type(value)
        if kind ~= "table" then
            assert(kind == "string" or kind == "boolean" or
                (kind == "number" and math.abs(value) < math.huge), "collection expects plain data")
            return value
        end
        assert(not seen[value] and getmetatable(value) == nil, "collection expects plain acyclic tables")
        seen[value] = true
        local result, count, highest, strings = {}, 0, 0, false
        for key, child in next, value do
            if type(key) == "string" then
                strings = true
            else
                assert(type(key) == "number" and key >= 1 and key % 1 == 0, "invalid collection index")
                count += 1
                highest = math.max(highest, key)
            end
            result[key] = visit(child, depth + 1)
        end
        seen[value] = nil
        assert(highest == count and (not strings or (depth > 0 and count == 0)), "collection expects a dense array or plain record")
        return if freeze then table.freeze(result) else result
    end
    assert(type(items) == "table", "collection expects an array")
    return visit(items, 0)
end

return function(initial)
    local current = copy(if initial == nil then {} else initial, true)
    local read, invalidate = create(function() return current end)
    local list = {}
    local function commit(items)
        local nextValue = copy(items, true)
        invalidate()
        current = nextValue
    end
    local function check(index)
        assert(type(index) == "number" and index % 1 == 0 and index >= 1 and index <= #current, "collection index out of bounds")
    end
    function list:values()
        return read()
    end
    function list:replace(items)
        commit(items)
    end
    function list:edit(callback)
        local before = current
        local draft = copy(current, false)
        callback(draft)
        assert(current == before, "collection changed during edit")
        commit(draft)
    end
    function list:append(item)
        assert(item ~= nil, "collection item required")
        local draft = table.clone(current)
        table.insert(draft, item)
        commit(draft)
    end
    function list:remove(index)
        check(index)
        local draft = table.clone(current)
        local removed = table.remove(draft, index)
        commit(draft)
        return removed
    end
    function list:move(from, to)
        check(from)
        check(to)
        local draft = table.clone(current)
        table.insert(draft, to, table.remove(draft, from))
        commit(draft)
    end
    return table.freeze(list)
end
