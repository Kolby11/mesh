local presets = {}
local acronyms = { crt = "CRT", ui = "UI", os = "OS", xp = "XP", macshell = "MacShell", bnsplit = "BNsplit" }

function presets.name(id)
    local words = {}
    for word in string.gmatch(id, "[^-_%s]+") do
        table.insert(words, acronyms[word] or (string.upper(string.sub(word, 1, 1)) .. string.sub(word, 2)))
    end
    return #words > 0 and table.concat(words, " ") or id
end

-- Key by composition so renamed profiles and multiple presets can share a layout.
local layouts = {
    ["@aero/desktop"] = {"Start menu and taskbar", "Štart a panel úloh"},
    ["@amber/desktop"] = {"Terminal dashboard", "Terminálový prehľad"},
    ["@anserin/desktop"] = {"Twin panels and player", "Dva panely a prehrávač"},
    ["@blackbox/desktop"] = {"Toolbar and utilities", "Lišta a nástroje"},
    ["@bnsplit/desktop"] = {"Edge bar and clock", "Lišta a hodiny v rohu"},
    ["@bubblegum/desktop"] = {"App sidebar", "Bočný panel aplikácií"},
    ["@cyanotype/desktop"] = {"Blueprint sheet", "Technický výkres"},
    ["@cyberpunk/desktop"] = {"Command list and spectrum", "Príkazy a spektrum"},
    ["@modern/desktop"] = {"Media bar and cards", "Médiá a karty"},
    ["@mesh/desk"] = {"Top navigation bar", "Horná navigácia"},
    ["@draftboard/desktop"] = {"Ruler and notes", "Pravítko a poznámky"},
    ["@drift/desktop"] = {"Media pill and dock", "Prehrávač a dok"},
    ["@eidos/desktop"] = {"Expandable top bar", "Rozbaľovacia lišta"},
    ["@folio/desktop"] = {"Two-page spread", "Dvojstrana"},
    ["@forest/desktop"] = {"Split status bar", "Delená stavová lišta"},
    ["@frost/desktop"] = {"Start menu and taskbar", "Štart a panel úloh"},
    ["@glass/desktop"] = {"Floating bar and dock", "Plávajúca lišta a dok"},
    ["@glass/chooser"] = {"Preset chooser", "Výber predvoľby"},
    ["@graphite/desktop"] = {"Notebook cards", "Karty v zápisníku"},
    ["@halo/desktop"] = {"Radial launcher", "Kruhový spúšťač"},
    ["@island/desktop"] = {"Expanding island", "Rozbaľovací ostrovček"},
    ["@kiln/desktop"] = {"Tiles and shelf", "Dlaždice a polica"},
    ["@ledger/desktop"] = {"Ledger and tabs", "Záznamy a karty"},
    ["@lickintosh/desktop"] = {"Menu bar and calendar", "Lišta a kalendár"},
    ["@glass/liquid-desktop"] = {"Top panel and app shelf", "Horný panel a aplikácie"},
    ["@macshell/desktop"] = {"Menu bar and music dock", "Lišta a hudobný dok"},
    ["@material/desktop"] = {"Card grid and dock", "Mriežka kariet a dok"},
    ["@meridian/desktop"] = {"Ribbon and side rail", "Pás a bočný panel"},
    ["@mesh/minimal"] = {"Clock and quick controls", "Hodiny a rýchle voľby"},
    ["@nocturne/desktop"] = {"Moon clock", "Mesačné hodiny"},
    ["@observatory/desktop"] = {"Instruments and dock", "Prístroje a dok"},
    ["@orbit/desktop"] = {"Island and cards", "Ostrovček a karty"},
    ["@paper/desktop"] = {"Clock and agenda", "Hodiny a program"},
    ["@phosphor/desktop"] = {"Gauges and charts", "Meradlá a grafy"},
    ["@pocket/desktop"] = {"Clock and notifications", "Hodiny a upozornenia"},
    ["@pocket/dots"] = {"Pixel clock", "Pixelové hodiny"},
    ["@prism/desktop"] = {"Bottom control bar", "Dolná ovládacia lišta"},
    ["@prompt/desktop"] = {"Two-pane console", "Dvojpanelová konzola"},
    ["@prose/desktop"] = {"Text launcher", "Textový spúšťač"},
    ["@rammi/desktop"] = {"Clock and system cards", "Hodiny a systémové karty"},
    ["@sorbet/desktop"] = {"Clock and app bubbles", "Hodiny a bubliny aplikácií"},
    ["@tapedeck/desktop"] = {"Bottom media deck", "Dolný prehrávač"},
    ["@vector/desktop"] = {"Angled launcher and dock", "Šikmý spúšťač a dok"},
    ["@wayhorn/desktop"] = {"Clock and taskbar", "Hodiny a panel úloh"},
    ["@xp/desktop"] = {"Start menu and window buttons", "Štart a tlačidlá okien"},
    ["@workbench/desktop"] = {"Widget board", "Nástenka miniaplikácií"},
    ["@zenith/desktop"] = {"Frame and side rail", "Rám a bočný panel"},
}

function presets.describe(detail)
    if type(detail) ~= "table" then return "", "" end
    local composition = detail.composition
    local layout = ""
    if type(composition) == "string" then
        local pair = layouts[composition]
        layout = pair and pair[mesh.locale.is("sk") and 2 or 1] or presets.name(composition:match("[^/]+$") or composition)
    end
    local theme = detail.theme_label
    if type(theme) ~= "string" or theme == "" then
        theme = type(detail.theme) == "string" and presets.name(detail.theme:match("[^:/]+$") or detail.theme) or ""
    end
    return layout, theme
end

-- A profile can have several roots on an edge. A single mark per role
-- keeps small thumbnails legible and reflects the placed, possibly mirrored side.
function presets.edges(detail)
    local marks = {}
    if type(detail) ~= "table" or type(detail.roots) ~= "table" then return marks end
    local seen = {}
    for _, root in ipairs(detail.roots) do
        if type(root) == "table" and root.active ~= false and (root.role == "panel" or root.role == "dock") then
            local edge = root.anchor
            if edge == "top" or edge == "bottom" or edge == "left" or edge == "right" then
                local id = root.role .. "-" .. edge
                if not seen[id] then
                    seen[id] = true
                    table.insert(marks, { id = id, role = root.role, edge = edge })
                end
            end
        end
    end
    return marks
end

function presets.summary(detail)
    local layout, theme = presets.describe(detail)
    return layout ~= "" and theme ~= "" and layout .. " · " .. theme or layout .. theme
end

return presets
