-- Case- and accent-insensitive text for matching: "Čísla" is found by "cis".
local BASE = {
    a = "áàâãäåā", c = "çćč", d = "ďđ", e = "éèêëēęě", i = "íìîïī", l = "ĺľł", n = "ñńň", o = "óòôõöőō",
    r = "ŕř", s = "śšş", t = "ťţ", u = "úùûüűūů", y = "ýÿ", z = "źžż",
}
local UPPER = {
    a = "ÁÀÂÃÄÅĀ", c = "ÇĆČ", d = "ĎĐ", e = "ÉÈÊËĒĘĚ", i = "ÍÌÎÏĪ", l = "ĹĽŁ", n = "ÑŃŇ", o = "ÓÒÔÕÖŐŌ",
    r = "ŔŘ", s = "ŚŠŞ", t = "ŤŢ", u = "ÚÙÛÜŰŪŮ", y = "ÝŸ", z = "ŹŽŻ",
}
local PLAIN = {}
for _, groups in { BASE, UPPER } do
    for plain, letters in groups do
        for letter in string.gmatch(letters, "[\xC2-\xDF][\x80-\xBF]") do
            PLAIN[letter] = plain
        end
    end
end

local search = {}

function search.fold(text)
    local folded = string.gsub(tostring(text or ""), "[\xC2-\xDF][\x80-\xBF]", PLAIN)
    return string.lower(folded)
end

-- `needle` is already folded, so a long list folds the query once.
function search.matches(text, needle)
    return needle == "" or string.find(search.fold(text), needle, 1, true) ~= nil
end

return search
