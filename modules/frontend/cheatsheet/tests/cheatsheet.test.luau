local test = require("mesh.test")

local function bind(mods, key, comment)
    return { mods = mods, key = key, comment = comment }
end

local function mount(h, sections)
    return h.mount({
        services = { ["mesh.wm-keybinds"] = { available = true, sections = sections } },
    })
end

local function keycaps(row)
    local caps = {}
    for _, cap in ipairs(row) do
        caps[#caps + 1] = cap.text
    end
    return caps
end

test("each bind shows its keycaps and comment under its section", function(h)
    local ui = mount(h, {
        { name = "Windows", binds = {
            bind({ "Super" }, "q", "Close window"),
            bind({ "Super", "Shift" }, "Return", "Terminal"),
        } },
    })
    h.expect(ui:find({ class = "section-title" }).text).equals("Windows")
    h.expect(keycaps(ui:all({ class = "keycap" }))).equals({ "Super", "Q", "Super", "Shift", "Enter" })
    h.expect(#ui:all({ class = "plus" })).equals(3)
    h.expect(ui:text()).contains("Close window").contains("Terminal")
    h.expect(ui:query({ class = "empty" })).missing()
end)

test("Hyprland key names read as keycaps", function(h)
    local ui = mount(h, {
        { name = "Keys", binds = {
            bind({}, "Slash", "a"),
            bind({}, "mouse:272", "b"),
            bind({}, "Page_Down", "c"),
            bind({}, "XF86AudioMute", "d"),
        } },
    })
    h.expect(keycaps(ui:all({ class = "keycap" }))).equals({ "/", "LMB", "PgDn", "XF86AudioMute" })
    h.expect(#ui:all({ class = "plus" })).equals(0)
end)

test("sections stay whole and fill the shortest of three columns", function(h)
    local function many(n)
        local list = {}
        for i = 1, n do
            list[i] = bind({ "Super" }, tostring(i), "bind " .. i)
        end
        return list
    end
    local ui = mount(h, {
        { name = "A", binds = many(6) },
        { name = "B", binds = many(2) },
        { name = "C", binds = many(1) },
        { name = "D", binds = many(1) },
    })
    local columns = ui:all({ class = "column" })
    h.expect(columns).count(3)
    -- A fills column 1, B column 2, C column 3; D joins C, the shortest.
    h.expect(columns[1].text).contains("A").lacks("B")
    h.expect(columns[2].text).contains("B").lacks("D")
    h.expect(columns[3].text).contains("C").contains("D")
end)

test("no keybinds explains itself, and empty sections are skipped", function(h)
    local ui = h.mount()
    h.expect(ui:find({ class = "empty" }).text).equals("No described keybinds were found in the Hyprland config")
    h.service("mesh.wm-keybinds", { available = true, sections = { { name = "Unused", binds = {} } } })
    h.expect(ui:query({ class = "section-title" })).missing()
    h.expect(ui:query({ class = "empty" })).exists()
    h.service("mesh.wm-keybinds", { sections = { { name = "Now", binds = { bind({}, "F1", "Help") } } } })
    h.expect(ui:query({ class = "empty" })).missing()
    h.expect(ui:find({ class = "section-title" }).text).equals("Now")
end)

test("the Slovak locale names the sheet and its empty state", function(h)
    local ui = h.mount({ settings = { shell = { i18n = { locale = "sk" } } } })
    h.expect(ui:find({ class = "empty" }).text).equals("V konfigurácii Hyprlandu sa nenašli žiadne popísané skratky")
    h.expect(ui:query({ role = "button", name = "Prehľad skratiek" })).exists()
    h.expect(ui:find({ class = "tab-label" }).text).equals("Klávesové skratky")
end)

test("the scrim closes the sheet without joining the tab order", function(h)
    local ui = mount(h, { { name = "W", binds = { bind({ "Super" }, "q", "Close") } } })
    local scrim = ui:find({ role = "button", name = "Shortcut cheatsheet" })
    h.expect(scrim.attrs.tabindex).equals("-1")
    scrim:click()
    ui:press("Escape")
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:calls()).count(0)
end)

test("a provider refresh with the same keybinds renders nothing", function(h)
    local sections = { { name = "W", binds = { bind({ "Super" }, "q", "Close") } } }
    local ui = mount(h, sections)
    local m = ui:measure("same keybinds", function()
        h.service("mesh.wm-keybinds", { sections = sections })
    end)
    h.expect(m.frames.max).equals(0)
end)

test("oversized sections continue across pages and wrap back", function(h)
    local list = {}
    for i = 1, 180 do list[i] = bind({ "Super" }, "q", "Shortcut " .. i) end
    local ui = mount(h, { { name = "Apps", binds = list } })
    h.expect(ui:text()).contains("Shortcut 1").lacks("Shortcut 180")
    ui:find({ ref = "previous" }):click()
    h.expect(ui:text()).contains("Shortcut 180")
    ui:find({ ref = "next" }):click()
    h.expect(ui:text()).lacks("Shortcut 180")
    h.expect(ui:diagnostics()).count(0)
end)
