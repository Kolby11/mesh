local test = require("mesh.test")
test("pages and search cover the installed catalog", function(h)
    local list = {}
    for i = 1, 80 do
        list[i] = { id = "app" .. i, name = "Program " .. tostring(100 + i), icon = "", running = false, pinned = false, windows = 0, focused = false }
    end
    local ui = h.mount({ services = { ["mesh.apps"] = { installed = list } } })
    h.expect(ui:text()).contains("Program 101").lacks("Program 180")
    ui:find({ ref = "next" }):click()
    h.expect(ui:text()).lacks("Program 101")
    ui:find({ ref = "search" }):type("180")
    h.expect(ui:all({ class = "tile" })).count(1)
    ui:find({ ref = "search" }):press("Enter")
    h.expect(ui:calls("mesh.apps")[1].args).equals({ id = "app80" })
    h.expect(ui:diagnostics()).count(0)
end)

local function searchGrid(h, names)
    local list = {}
    for i, name in names do
        list[i] = { id = "app" .. i, name = name, icon = "", running = false, pinned = false, windows = 0, focused = false }
    end
    return h.mount({ services = { ["mesh.apps"] = { installed = list } } })
end

test("word starts and short app names outrank mid-word matches", function(h)
    local ui = searchGrid(h, { "Help Center", "XTerm", "Bluetooth Adapters", "Info Center", "LibreOffice Writer" })
    ui:find({ ref = "search" }):type("ter")
    h.expect(ui:all({ class = "tile" })[1].name).equals("XTerm")
    ui:press("Enter")
    h.expect(ui:calls("mesh.apps")[1].args).equals({ id = "app2" })
end)

test("typing from a tile and pager returns to search without losing the first letter", function(h)
    local ui = searchGrid(h, { "Help Center", "XTerm", "Text Editor" })
    ui:all({ class = "tile" })[1]:focus()
    ui:press("t")
    ui:type("e")
    ui:find({ ref = "next" }):focus()
    ui:press("r")
    ui:type("m")
    h.expect(ui:all({ class = "tile" })).count(1)
    h.expect(ui:all({ class = "tile" })[1].name).equals("XTerm")
    h.expect(ui:diagnostics()).count(0)
end)

test("exact, prefix, word and substring matches rank in order", function(h)
    local ui = searchGrid(h, { "Writer", "XTerm", "Terminal", "Ter", "New Terminal" })
    ui:find({ ref = "search" }):type("TER")
    local names = {}
    for _, tile in ui:all({ class = "tile" }) do table.insert(names, tile.name) end
    h.expect(names).equals({ "Ter", "Terminal", "XTerm", "New Terminal", "Writer" })
end)

test("Escape keeps results through the exit and reopens with an empty search", function(h)
    local ui = searchGrid(h, { "Firefox", "XTerm" })
    ui:find({ ref = "search" }):type("ter")
    ui:press("Escape")
    h.advance(150)
    h.expect(ui:surface_requests("hide")).count(1)
    h.expect(ui:text()).contains("XTerm").lacks("Firefox")
    h.advance(100)
    ui:show()
    h.expect(ui:text()).contains("Firefox")
    h.expect(ui:find({ ref = "search" }).value).equals("")
    h.expect(ui:diagnostics()).count(0)
end)

test("closing from outside the launcher also clears the search", function(h)
    local ui = searchGrid(h, { "Firefox", "XTerm" })
    ui:find({ ref = "search" }):type("fire")
    h.expect(ui:text()).contains("Firefox").lacks("XTerm")
    ui:hide()
    h.advance(500)
    ui:show()
    h.expect(ui:text()).contains("Firefox").contains("XTerm")
    ui:find({ ref = "search" }):type("ter")
    h.expect(ui:text()).contains("XTerm").lacks("Firefox")
    h.expect(ui:diagnostics()).count(0)
end)
