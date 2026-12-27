local test = require("mesh.test")

local function mount(h, fonts)
    local ui = h.mount({
        settings = { shell = { fonts = fonts } },
        width = 1200, output = { width = 1320, height = 900 },
    })
    h.advance(200)
    ui:find({ role = "tab", name = "Appearance" }):click()
    h.advance(300)
    return ui
end

local function last_call(ui)
    local calls = ui:calls("mesh.theme")
    return calls[#calls]
end

local function sizes(ui)
    return {
        tonumber(ui:find({ role = "slider", name = "Base text size" }).value),
        tonumber(ui:find({ role = "slider", name = "Shell scale" }).value),
    }
end

test("Appearance sizing sliders move independently with the keyboard", function(h)
    local ui = mount(h, { base_size = 14, shell_scale = 100 })
    ui:find({ role = "slider", name = "Base text size" }):press("ArrowRight")
    h.advance(240)
    h.expect(last_call(ui).method).equals("set_font_size")
    h.expect(last_call(ui).args.size).equals(15)
    h.expect(sizes(ui)).equals({ 15, 100 })
    ui:find({ role = "slider", name = "Shell scale" }):press("ArrowRight")
    h.advance(240)
    h.expect(last_call(ui).method).equals("set_shell_scale")
    h.expect(last_call(ui).args.scale).equals(105)
    h.expect(sizes(ui)).equals({ 15, 105 })
end)

test("Appearance sizing buttons name and reset only their own slider", function(h)
    local ui = mount(h, { base_size = 16, shell_scale = 110 })
    ui:find({ role = "button", name = "Reset shell scale" }):click()
    h.advance(240)
    h.expect(last_call(ui).method).equals("set_shell_scale")
    h.expect(last_call(ui).args.scale).equals(100)
    h.expect(sizes(ui)).equals({ 16, 100 })
    ui:find({ role = "button", name = "Reset text size" }):click()
    h.advance(240)
    h.expect(last_call(ui).method).equals("set_font_size")
    h.expect(last_call(ui).args.size).equals(14)
    h.expect(sizes(ui)).equals({ 14, 100 })
end)
