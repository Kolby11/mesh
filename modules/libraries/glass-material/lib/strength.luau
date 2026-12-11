-- Liquid strength bends through a round, liquid-drop bezel (`circle`) that
-- mirrors its surroundings, up to `reflection(0.7)`.
local REFLECTION = 0.7
local TIERS = {
    pill = { blur = 16, depth = 10, edge = 10, dispersion = 2 },
    card = { blur = 24, depth = 18, edge = 18, dispersion = 2.5 },
    dock = { blur = 20, depth = 22, edge = 22, dispersion = 2.5 },
    panel = { blur = 32, depth = 22, edge = 22, dispersion = 2.5 },
    -- A flat bezel: no bending, but the same tone as the shelf it continues.
    flare = { blur = 20, depth = 0, edge = 1, dispersion = 0 },
    lens = { blur = 0, depth = 14, edge = 12, dispersion = 2 },
}

local function length(value)
    return string.format("%gpx", math.floor(value * 10 + 0.5) / 10)
end

local function backdrop_filter(tier, blur, liquid)
    local parts = {}
    if tier.blur > 0 then
        parts[#parts + 1] = "blur(" .. length(tier.blur * blur / 100) .. ")"
    end
    local edge = tier.edge * liquid / 100
    parts[#parts + 1] = "refract(" .. length(tier.depth * liquid / 100) .. " "
        .. length(edge) .. (edge > 0 and " circle" or "") .. ")"
    if tier.dispersion > 0 and liquid > 0 then
        parts[#parts + 1] = "dispersion(" .. length(tier.dispersion * liquid / 100) .. ")"
    end
    if edge > 0 then
        parts[#parts + 1] = string.format("reflection(%g)", math.floor(REFLECTION * liquid + 0.5) / 100)
    end
    return table.concat(parts, " ")
end

return function(blur, liquid, fallback)
    local tokens = {}
    for name, tier in pairs(TIERS) do
        tokens["@mesh/glass-material.glass.backdrop." .. name] =
            (blur ~= nil and liquid ~= nil) and backdrop_filter(tier, blur, liquid) or fallback
    end
    return tokens
end
