-- The `mesh.test` library: test registration and `expect`. The host adds
-- `mount`, `service`, `emit`, `reply` and `advance` to the harness table each
-- test receives.
local tests = {}

local function show(value, depth)
    depth = depth or 0
    if type(value) == "string" then
        return string.format("%q", value)
    end
    if type(value) ~= "table" then
        return tostring(value)
    end
    if depth > 2 then
        return "{…}"
    end
    local parts = {}
    local count = 0
    for key, item in value do
        count += 1
        if count > 8 then
            table.insert(parts, "…")
            break
        end
        if type(key) == "number" then
            table.insert(parts, show(item, depth + 1))
        else
            table.insert(parts, tostring(key) .. " = " .. show(item, depth + 1))
        end
    end
    return "{ " .. table.concat(parts, ", ") .. " }"
end

local function deep_equal(left, right)
    if left == right then
        return true
    end
    if type(left) ~= "table" or type(right) ~= "table" then
        return false
    end
    for key, item in left do
        if not deep_equal(item, right[key]) then
            return false
        end
    end
    for key in right do
        if left[key] == nil then
            return false
        end
    end
    return true
end

local function contains(haystack, needle)
    if type(haystack) == "string" then
        return type(needle) == "string" and string.find(haystack, needle, 1, true) ~= nil
    end
    if type(haystack) == "table" then
        for _, item in haystack do
            if deep_equal(item, needle) then
                return true
            end
            if type(item) == "string" and type(needle) == "string"
                and string.find(item, needle, 1, true) ~= nil then
                return true
            end
        end
    end
    return false
end

local function expect(actual)
    local expectation = {}
    local function check(ok, message)
        if not ok then
            error(message, 3)
        end
        return expectation
    end
    function expectation.equals(expected)
        return check(deep_equal(actual, expected),
            "expected " .. show(expected) .. ", got " .. show(actual))
    end
    function expectation.differs(unexpected)
        return check(not deep_equal(actual, unexpected),
            "expected anything but " .. show(unexpected))
    end
    function expectation.contains(needle)
        return check(contains(actual, needle),
            "expected " .. show(actual) .. " to contain " .. show(needle))
    end
    function expectation.lacks(needle)
        return check(not contains(actual, needle),
            "expected " .. show(actual) .. " not to contain " .. show(needle))
    end
    function expectation.count(expected)
        local size = if type(actual) == "table" or type(actual) == "string" then #actual else nil
        return check(size == expected,
            "expected " .. tostring(expected) .. " items, got " .. tostring(size) .. ": " .. show(actual))
    end
    function expectation.exists()
        return check(actual ~= nil, "expected a value, got nil")
    end
    function expectation.missing()
        return check(actual == nil, "expected nil, got " .. show(actual))
    end
    function expectation.truthy()
        return check(not not actual, "expected a truthy value, got " .. show(actual))
    end
    function expectation.falsy()
        return check(not actual, "expected a falsy value, got " .. show(actual))
    end
    function expectation.above(limit)
        return check(type(actual) == "number" and actual > limit,
            "expected more than " .. tostring(limit) .. ", got " .. show(actual))
    end
    function expectation.below(limit)
        return check(type(actual) == "number" and actual < limit,
            "expected less than " .. tostring(limit) .. ", got " .. show(actual))
    end
    function expectation.matches(pattern)
        return check(type(actual) == "string" and string.find(actual, pattern) ~= nil,
            "expected " .. show(actual) .. " to match " .. show(pattern))
    end
    return expectation
end

local library = setmetatable({ expect = expect, tests = tests }, {
    __call = function(_, name, body)
        assert(type(name) == "string", "test(name, fn): name must be a string")
        assert(type(body) == "function", "test(name, fn): fn must be a function")
        table.insert(tests, { name = name, body = body })
    end,
})

return library
