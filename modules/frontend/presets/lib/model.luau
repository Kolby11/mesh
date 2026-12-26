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
    ["@mesh/aero"] = {"Start menu and taskbar", "Štart a panel úloh"},
    ["@mesh/amber-crt-desktop"] = {"Terminal dashboard", "Terminálový prehľad"},
    ["@mesh/anserin"] = {"Twin panels and player", "Dva panely a prehrávač"},
    ["@mesh/blackbox"] = {"Toolbar and utilities", "Lišta a nástroje"},
    ["@mesh/bnsplit"] = {"Edge bar and clock", "Lišta a hodiny v rohu"},
    ["@mesh/bubblegum-desktop"] = {"App sidebar", "Bočný panel aplikácií"},
    ["@mesh/cyanotype-desktop"] = {"Blueprint sheet", "Technický výkres"},
    ["@mesh/cyberpunk"] = {"Command list and spectrum", "Príkazy a spektrum"},
    ["@mesh/dark-modern"] = {"Media bar and cards", "Médiá a karty"},
    ["@mesh/desk"] = {"Top navigation bar", "Horná navigácia"},
    ["@mesh/draftboard-desktop"] = {"Ruler and notes", "Pravítko a poznámky"},
    ["@mesh/drift"] = {"Media pill and dock", "Prehrávač a dok"},
    ["@mesh/eidos"] = {"Expandable top bar", "Rozbaľovacia lišta"},
    ["@mesh/folio-desktop"] = {"Two-page spread", "Dvojstrana"},
    ["@mesh/forest"] = {"Split status bar", "Delená stavová lišta"},
    ["@mesh/frost-desktop"] = {"Start menu and taskbar", "Štart a panel úloh"},
    ["@mesh/glass"] = {"Floating bar and dock", "Plávajúca lišta a dok"},
    ["@mesh/glass-chooser"] = {"Preset chooser", "Výber predvoľby"},
    ["@mesh/graphite-desktop"] = {"Notebook cards", "Karty v zápisníku"},
    ["@mesh/halo"] = {"Radial launcher", "Kruhový spúšťač"},
    ["@mesh/island"] = {"Expanding island", "Rozbaľovací ostrovček"},
    ["@mesh/kiln-desktop"] = {"Tiles and shelf", "Dlaždice a polica"},
    ["@mesh/ledger-desktop"] = {"Ledger and tabs", "Záznamy a karty"},
    ["@mesh/lickintosh"] = {"Menu bar and calendar", "Lišta a kalendár"},
    ["@mesh/liquid-glass-desktop"] = {"Top panel and app shelf", "Horný panel a aplikácie"},
    ["@mesh/macshell"] = {"Menu bar and music dock", "Lišta a hudobný dok"},
    ["@mesh/material-desktop"] = {"Card grid and dock", "Mriežka kariet a dok"},
    ["@mesh/meridian-desktop"] = {"Ribbon and side rail", "Pás a bočný panel"},
    ["@mesh/minimal"] = {"Clock and quick controls", "Hodiny a rýchle voľby"},
    ["@mesh/nocturne-desktop"] = {"Moon clock", "Mesačné hodiny"},
    ["@mesh/observatory-desktop"] = {"Instruments and dock", "Prístroje a dok"},
    ["@mesh/orbit"] = {"Island and cards", "Ostrovček a karty"},
    ["@mesh/paper-desktop"] = {"Clock and agenda", "Hodiny a program"},
    ["@mesh/phosphor-desktop"] = {"Gauges and charts", "Meradlá a grafy"},
    ["@mesh/pocket-desktop"] = {"Clock and notifications", "Hodiny a upozornenia"},
    ["@mesh/pocket-dots"] = {"Pixel clock", "Pixelové hodiny"},
    ["@mesh/prism-desktop"] = {"Bottom control bar", "Dolná ovládacia lišta"},
    ["@mesh/prompt-desktop"] = {"Two-pane console", "Dvojpanelová konzola"},
    ["@mesh/prose-desktop"] = {"Text launcher", "Textový spúšťač"},
    ["@mesh/rammi"] = {"Clock and system cards", "Hodiny a systémové karty"},
    ["@mesh/sorbet-desktop"] = {"Clock and app bubbles", "Hodiny a bubliny aplikácií"},
    ["@mesh/tapedeck-desktop"] = {"Bottom media deck", "Dolný prehrávač"},
    ["@mesh/vector"] = {"Angled launcher and dock", "Šikmý spúšťač a dok"},
    ["@mesh/wayhorn"] = {"Clock and taskbar", "Hodiny a panel úloh"},
    ["@mesh/windows-xp-desktop"] = {"Start menu and window buttons", "Štart a tlačidlá okien"},
    ["@mesh/workbench-desktop"] = {"Widget board", "Nástenka miniaplikácií"},
    ["@mesh/zenith-desktop"] = {"Frame and side rail", "Rám a bočný panel"},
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
