local rank = {}

-- How well `name` answers a lower-case `needle`: a name that starts with it
-- comes first, then a word that does, then any other place. Nil when absent.
function rank.score(name, needle)
    local lower = string.lower(name)
    local at = string.find(lower, needle, 1, true)
    if not at then return nil end
    if at == 1 then return 0 end
    if string.find(" " .. lower, " " .. needle, 1, true) then return at end
    return 1000 + at
end

function rank.before(a, b)
    if a.rank ~= b.rank then return a.rank < b.rank end
    return string.lower(a.name) < string.lower(b.name)
end

return rank
