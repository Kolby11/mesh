-- A small arithmetic evaluator for the search panel: numbers, + - * / % ^,
-- parentheses and unary minus. It never runs the input as code.
local calc = {}

local function tokenize(text)
    local tokens = {}
    local index = 1
    while index <= #text do
        local char = string.sub(text, index, index)
        if string.find(char, "%s") then
            index += 1
        elseif string.find(char, "[%d%.]") then
            local number = string.match(text, "^%d*%.?%d+", index) or string.match(text, "^%d+%.?", index)
            if not number then return nil end
            table.insert(tokens, { kind = "number", value = tonumber(number) })
            index += #number
        elseif string.find(char, "[%+%-%*/%%%^%(%)]") then
            table.insert(tokens, { kind = char })
            index += 1
        else
            return nil
        end
    end
    return tokens
end

function calc.evaluate(text)
    if type(text) ~= "string" or not string.find(text, "[%+%-%*/%%%^]") then return nil end
    local tokens = tokenize(text)
    if not tokens or #tokens == 0 then return nil end
    local position = 1
    local function peek() return tokens[position] end
    local function take() position += 1; return tokens[position - 1] end
    local expression

    local function primary()
        local token = take()
        if not token then error("end") end
        if token.kind == "number" then return token.value end
        if token.kind == "-" then return -primary() end
        if token.kind == "(" then
            local value = expression()
            local close = take()
            if not close or close.kind ~= ")" then error("paren") end
            return value
        end
        error("token")
    end

    local function power()
        local base = primary()
        local token = peek()
        if token and token.kind == "^" then
            take()
            return base ^ power()
        end
        return base
    end

    local function term()
        local value = power()
        while true do
            local token = peek()
            if not token or (token.kind ~= "*" and token.kind ~= "/" and token.kind ~= "%") then return value end
            take()
            local right = power()
            if token.kind == "*" then
                value *= right
            elseif token.kind == "/" then
                value /= right
            else
                value %= right
            end
        end
    end

    function expression()
        local value = term()
        while true do
            local token = peek()
            if not token or (token.kind ~= "+" and token.kind ~= "-") then return value end
            take()
            if token.kind == "+" then value += term() else value -= term() end
        end
    end

    local ok, result = pcall(expression)
    if not ok or position <= #tokens or result ~= result or result == math.huge or result == -math.huge then
        return nil
    end
    return result
end

function calc.format(value)
    if value == math.floor(value) and math.abs(value) < 1e15 then
        return string.format("%d", value)
    end
    return (string.gsub(string.format("%.6f", value), "%.?0+$", ""))
end

return calc
