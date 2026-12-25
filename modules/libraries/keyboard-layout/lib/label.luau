-- XKB names a layout "Language (Variant)". The languages listed here have an
-- ISO 639-1 code; any other layout keeps its full name.
local LANGUAGE_CODES = {
    Arabic = "ar", Bulgarian = "bg", Croatian = "hr", Czech = "cs", Danish = "da", Dutch = "nl",
    English = "en", Estonian = "et", Finnish = "fi", French = "fr", German = "de", Greek = "el",
    Hebrew = "he", Hungarian = "hu", Italian = "it", Japanese = "ja", Korean = "ko", Latvian = "lv",
    Lithuanian = "lt", Norwegian = "no", Persian = "fa", Polish = "pl", Portuguese = "pt",
    Romanian = "ro", Russian = "ru", Serbian = "sr", Slovak = "sk", Slovenian = "sl",
    Spanish = "es", Swedish = "sv", Turkish = "tr", Ukrainian = "uk",
}

local label = {}

-- "English (US)" -> "en"; "" for an unknown layout.
function label.short(name)
    if type(name) ~= "string" then return "" end
    local language = string.match(name, "^(.-)%s*%(") or name
    return LANGUAGE_CODES[language] or string.lower(name)
end

return label
