local test = require("mesh.test")

local us = { layout = "us", variant = "" }
local sk = { layout = "sk", variant = "qwerty" }
local de = { layout = "de", variant = "" }

local function open(h, options)
    options = options or {}
    local choices = {
        { layout = "us", variant = "", name = "English (US)" },
        { layout = "sk", variant = "qwerty", name = "Slovak (QWERTY)" },
        { layout = "de", variant = "", name = "German" },
        { layout = "sk", variant = "", name = "Slovak" },
    }
    for i = 1, options.extra or 0 do
        choices[#choices + 1] = { layout = "us", variant = "alt" .. i, name = "Variant " .. i }
    end
    local ui = h.mount({
        services = {
            ["mesh.input"] = {
                available = true,
                keyboard_layout = "English (US)",
                keyboard_sources = options.sources or { us, sk },
                keyboard_index = 0,
                keyboard_toggle = "grp:alt_shift_toggle",
                keyboard_managed = options.managed == true,
            },
        },
        width = options.width or 1200, output = { width = 1320, height = 900 },
        settings = options.sk and { shell = { i18n = { locale = "sk" } } } or nil,
    })
    h.reply("mesh.input", "keyboard_layout_catalog", { layouts = choices, issue = options.issue or "" })
    h.advance(200)
    ui:find({ role = "tab", name = options.sk and "Klávesnica" or "Keyboard" }):click()
    h.advance(300)
    return ui
end

local function button(ui, name)
    return ui:find({ role = "button", name = name })
end

local function last_call(ui)
    local calls = ui:calls("mesh.input")
    return calls[#calls]
end

test("keyboard layouts keep variants through switching, reordering and removal", function(h)
    local ui = open(h)
    h.expect(button(ui, "Active layout is English (US)").disabled).equals(true)
    h.expect(button(ui, "Move English (US) up").disabled).equals(true)
    button(ui, "Use Slovak (QWERTY)"):click()
    h.advance(100)
    h.expect(last_call(ui).method).equals("select_keyboard_layout")
    h.expect(last_call(ui).args.index).equals(1)
    h.service("mesh.input", { keyboard_index = 1, keyboard_layout = "Slovak (QWERTY)" })
    h.advance(100)
    h.expect(button(ui, "Active layout is Slovak (QWERTY)").disabled).equals(true)
    button(ui, "Move Slovak (QWERTY) up"):click()
    h.advance(100)
    h.expect(last_call(ui).method).equals("set_keyboard_layouts")
    h.expect(last_call(ui).args.layouts).equals({ sk, us })
    button(ui, "Remove English (US)"):click()
    h.advance(100)
    h.expect(ui:text()).contains("Keep a layout that lets you enter your password.")
    button(ui, "Remove layout"):click()
    h.advance(100)
    h.expect(last_call(ui).args.layouts).equals({ sk })
end)

test("keyboard layouts search the full catalog and skip configured variants", function(h)
    local ui = open(h, { extra = 650 })
    button(ui, "Add layout"):click()
    h.advance(200)
    h.expect(ui:find({ role = "text-input", name = "Search layouts" }).focused).equals(true)
    h.expect(ui:query({ role = "button", name = "Add Slovak (QWERTY)" }) == nil).equals(true)
    h.expect(button(ui, "Next").disabled).equals(false)
    button(ui, "Next"):click()
    h.advance(100)
    h.expect(ui:text()).contains("Variant 5")
    ui:find({ role = "text-input", name = "Search layouts" }):type("ALT650")
    h.advance(200)
    button(ui, "Add Variant 650"):click()
    h.advance(200)
    h.expect(last_call(ui).args.layouts).equals({ us, sk, { layout = "us", variant = "alt650" } })
    h.expect(ui:diagnostics()).count(0)
end)

test("keyboard layouts protect the last entry and report switching failures", function(h)
    local ui = open(h, { sources = { us }, managed = true })
    h.expect(ui:query({ role = "button", name = "Remove English (US)" }) == nil).equals(true)
    ui:find({ role = "radio", name = "Super+Space" }):click()
    h.advance(100)
    h.expect(last_call(ui).method).equals("set_keyboard_toggle")
    h.expect(last_call(ui).args.toggle).equals("grp:win_space_toggle")
    button(ui, "Restore previous keyboard settings"):click()
    h.advance(100)
    h.expect(last_call(ui).method).equals("reset_keyboard_layouts")
    h.service("mesh.input", { keyboard_sources = { us, sk, de, { layout = "sk", variant = "" } } })
    h.reply("mesh.input", "select_keyboard_layout", { ok = false, error = "switch_failed" })
    h.advance(100)
    h.expect(button(ui, "Add layout").disabled).equals(true)
    button(ui, "Use German"):click()
    h.advance(200)
    h.expect(ui:text()).contains("The keyboard did not switch. Check the active layout before typing.")
end)

test("keyboard layouts explain a custom mapping and leave selection available", function(h)
    local ui = open(h, { issue = "custom_keymap" })
    h.expect(ui:text()).contains("This keyboard uses a custom keymap. Manage it in the compositor.")
    h.expect(button(ui, "Use Slovak (QWERTY)").disabled).equals(false)
    h.expect(ui:query({ role = "button", name = "Add layout" }) == nil).equals(true)
end)

test("keyboard layouts remain accessible in a narrow Slovak window", function(h)
    local ui = open(h, { sk = true, width = 850 })
    button(ui, "Pridať rozloženie"):click()
    h.advance(150)
    h.expect(button(ui, "Pridať German").disabled).equals(false)
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:accessibility_issues({ keyboard = true })).count(0)
end)
