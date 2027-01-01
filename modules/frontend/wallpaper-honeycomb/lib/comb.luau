-- Geometry of a comb of flat-topped regular hexagons, and the colour families
-- its pictures are sorted into.
local comb = {}

local HEIGHT_PER_WIDTH = math.sqrt(3) / 2
-- Part of a row that a full comb lets run off the top edge of the screen.
local BLEED = 0.2
-- Height of the outline of a small comb against its width, in tiles.
local SMALL_SHAPE = 0.6
-- Averages closer to grey than this carry no colour one would name.
local GREY_CHROMA = 0.08

comb.FAMILIES = {
    { id = "red", below = 14, swatch = "#d32f2f" },
    { id = "orange", below = 38, swatch = "#ef6c00" },
    { id = "yellow", below = 66, swatch = "#d4b106" },
    { id = "lime", below = 92, swatch = "#7cb305" },
    { id = "green", below = 145, swatch = "#2e9e3f" },
    { id = "mint", below = 170, swatch = "#12a87b" },
    { id = "cyan", below = 192, swatch = "#13a8b5" },
    { id = "azure", below = 214, swatch = "#1e88e5" },
    { id = "blue", below = 246, swatch = "#3949d8" },
    { id = "purple", below = 280, swatch = "#7b3fe4" },
    { id = "magenta", below = 318, swatch = "#c22ed0" },
    { id = "pink", below = 346, swatch = "#e0407b" },
    { id = "grey", below = -1, swatch = "#8a8a90" },
}

-- The family of a "#rrggbb" colour, or nil for anything else.
function comb.family(color)
    local r, g, b = string.match(color or "", "^#(%x%x)(%x%x)(%x%x)$")
    if not r then return nil end
    r, g, b = tonumber(r, 16) / 255, tonumber(g, 16) / 255, tonumber(b, 16) / 255
    local high, low = math.max(r, g, b), math.min(r, g, b)
    local chroma = high - low
    if chroma < GREY_CHROMA then return "grey" end
    local hue
    if high == r then
        hue = ((g - b) / chroma) % 6
    elseif high == g then
        hue = (b - r) / chroma + 2
    else
        hue = (r - g) / chroma + 4
    end
    hue *= 60
    for _, family in comb.FAMILIES do
        if hue < family.below then return family.id end
    end
    return "red"
end

-- Places `count` tiles, filling column after column. A comb that covers the
-- screen has `rows` tiles in a column and runs off its top and bottom edge; a
-- smaller one is centred and roughly as wide as it is high.
function comb.arrange(count, width, height, rows)
    -- Even, so that the half-row step of every other column is whole.
    local pitch_y = 2 * math.floor(height / (rows - BLEED) / 2 + 0.5)
    local gap = math.max(4, math.floor(pitch_y * 0.026 + 0.5))
    local tile_h = pitch_y - gap
    local tile_w = math.floor(tile_h / HEIGHT_PER_WIDTH + 0.5)
    local pitch_x = math.floor(pitch_y * HEIGHT_PER_WIDTH + 0.5)
    local margin = math.floor(tile_w * 0.25)
    local fitting = math.max(1, math.floor((width - 2 * margin - tile_w) / pitch_x) + 1)

    local column, top = rows, -math.floor(pitch_y * BLEED)
    if count <= fitting * (rows - 1) then
        column = math.clamp(math.ceil(math.sqrt(count * SMALL_SHAPE)), 1, rows - 1)
        while math.ceil(count / column) > fitting do column += 1 end
        top = math.floor((height - column * pitch_y - (count > column and pitch_y / 2 or 0) + gap) / 2)
    end
    local columns = math.ceil(count / column)
    local span = (columns - 1) * pitch_x + tile_w
    local left = math.max(margin, math.floor((width - span) / 2))
    return {
        tile_w = tile_w, tile_h = tile_h, pitch_x = pitch_x, pitch_y = pitch_y,
        column = column, columns = columns, top = top, left = left,
        width = math.max(width, span + 2 * left),
    }
end

-- Offset of row `row` in column `column`, both counted from zero.
function comb.row_top(layout, column, row)
    return layout.top + row * layout.pitch_y + (column % 2 == 1 and layout.pitch_y / 2 or 0)
end

return comb
