local test = require("mesh.test")

local function mount(h, modern)
    local ui = h.mount({
        props = { modern = modern }, theme = "@mesh/ink", width = 1200, output = { width = 1320, height = 900 },
        services = {
            ["mesh.packages"] = {
                active_profile = "live", profiles = { "live", "alternate", "unresolved" },
                profile_details = {
                    live = { roots = {
                        { instance = "@custom/status#top", role = "panel", anchor = "top" },
                        { instance = "@custom/status#second", role = "panel", anchor = "top" },
                        { instance = "@custom/dock#default", role = "dock", anchor = "right", designed_anchor = "left" },
                        { instance = "@custom/other#hidden", role = "dock", active = false, anchor = "bottom" },
                        { instance = "@custom/background#default", role = "wallpaper", anchor = "left" },
                        { instance = "@custom/window#default", role = "panel" },
                    } },
                    alternate = { roots = {
                        { instance = "@custom/rail#default", role = "dock", anchor = "left" },
                        { instance = "@custom/tools#default", role = "panel", anchor = "bottom" },
                    } },
                },
            },
        },
    })
    h.advance(300)
    if not modern then
        ui:find({ role = "tab", name = "Desktop presets" }):click()
        h.advance(300)
    end
    return ui
end

for _, modern in { false, true } do
    test("desktop preview draws placed edges in the " .. (modern and "list" or "grid"), function(h)
        local ui = mount(h, modern)
        h.expect(ui:diagnostics()).count(0)
        local cards = ui:all({ class = "profile-preview", hidden = true })
        h.expect(cards).count(3)
        local choices = ui:all({ class = modern and "select-profile" or "profile-choice" })
        h.expect(choices[1].attrs["aria-description"]).contains("Top panel").contains("Right dock")
        h.expect(ui:all({ class = "profile-edge", hidden = true })).count(4)
        h.expect(ui:all({ class = "profile-dock", hidden = true })).count(2)
        local first, second = cards[1].rect, cards[2].rect
        local top = ui:find({ class = "profile-top", hidden = true }).rect
        local bottom = ui:find({ class = "profile-bottom", hidden = true }).rect
        local left = ui:find({ class = "profile-left", hidden = true }).rect
        local right = ui:find({ class = "profile-right", hidden = true }).rect
        h.expect(math.abs(first.y - top.y)).below(5)
        h.expect(math.abs(first.x + first.width - right.x - right.width)).below(5)
        h.expect(math.abs(second.x - left.x)).below(5)
        h.expect(math.abs(second.y + second.height - bottom.y - bottom.height)).below(5)
        h.expect(top.width).above(first.width * 0.8)
        h.expect(right.height).above(first.height * 0.5)
        h.expect(right.height).below(first.height * 0.8)
    end)
end

test("desktop preview follows a new dock side without reopening Settings", function(h)
    local ui = mount(h, true)
    h.service("mesh.packages", {
        active_profile = "live", profiles = { "live" },
        profile_details = { live = { roots = { { role = "dock", anchor = "bottom" } } } },
    })
    h.advance(300)
    h.expect(ui:all({ class = "profile-preview", hidden = true })).count(1)
    h.expect(ui:all({ class = "profile-right", hidden = true })).count(0)
    h.expect(ui:all({ class = "profile-bottom", hidden = true })).count(1)
end)

test("desktop preview wallpaper notice follows the active module declaration", function(h)
    local ui = h.mount({
        theme = "@mesh/liquid-glass", width = 1200, output = { width = 1320, height = 900 },
        services = {
            ["mesh.composition"] = { roots = {
                { module = "@mesh/glass-wallpaper", role = "panel", active = true },
                { module = "@custom/paper", role = "wallpaper", active = false },
            } },
            ["mesh.wallpapers"] = { available = true, directory = "/w", wallpapers = {
                { path = "/w/photo.jpg", name = "photo", thumbnail = "/w/thumb.png", panorama = "", color = "#223344" },
            } },
        },
    })
    h.advance(200)
    ui:find({ role = "tab", name = "Appearance" }):click()
    h.advance(300)
    local notice = "This shell does not draw a desktop wallpaper"
    h.expect(ui:text()).contains(notice)
    h.service("mesh.composition", { roots = { { module = "@custom/paper", role = "wallpaper", active = true } } })
    h.advance(300)
    h.expect(ui:all({ text = notice })).count(0)
end)
