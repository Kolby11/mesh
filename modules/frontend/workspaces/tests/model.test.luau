local test = require("mesh.test")
local real_require = require

local function load_with(service)
    require = function(name)
        if name == "mesh.wm@>=1.0" then
            if service == nil then
                error("service unavailable")
            end
            return service
        end
        return real_require(name)
    end
    local ok, result = pcall(real_require, "@mesh/workspaces/model")
    require = real_require
    assert(ok, result)
    return result
end

test("missing or unavailable service returns empty dynamic list and safe defaults", function(h)
    for _, wm in { nil, { available = false, active_workspace = 2, workspaces = { { id = 1, name = "a", windows = 1 } } } } do
        local workspaces = load_with(wm)
        h.expect(workspaces.status()).equals({
            available = false,
            state = "unavailable",
            active = 0,
            count = 0,
            occupied = 0,
        })
        h.expect(workspaces.list()).equals({})
        h.expect(workspaces.window({ fallback = "Idle" })).equals({
            available = false,
            focused = false,
            title = "",
            text = "Idle",
            app_id = "",
            class = "",
            app = "",
        })
        h.expect(workspaces.focus(1)).equals(false)
    end
end)

test("dynamic list normalizes provider workspaces in order", function(h)
    local workspaces = load_with({
        available = true,
        active_workspace = 2,
        workspaces = {
            { id = 1, name = "", windows = 2, output = "DP-1" },
            { id = 2, name = "web", windows = 1, urgent = true, index = 2 },
            { id = 5, name = "", windows = 0 },
        },
    })
    h.expect(workspaces.status()).equals({
        available = true,
        state = "ready",
        active = 2,
        count = 3,
        occupied = 2,
    })
    local items = workspaces.list()
    h.expect(items).count(3)
    h.expect(items[1]).equals({
        id = 1,
        name = "",
        label = "1",
        slot = 1,
        windows = 2,
        occupied = true,
        active = false,
        focused = false,
        visible = false,
        urgent = false,
        output = "DP-1",
        index = 1,
    })
    h.expect(items[2].label).equals("web")
    h.expect(items[2].active).equals(true)
    h.expect(items[2].focused).equals(true)
    h.expect(items[2].urgent).equals(true)
    h.expect(items[3].id).equals(5)
    h.expect(items[3].slot).equals(3)
    h.expect(items[3].occupied).equals(false)
    h.expect(workspaces.list({ max_slots = 2 })).count(2)
end)

test("min_slots and max_slots build bounded numbered strips", function(h)
    local offline = load_with({ available = false, active_workspace = 2, workspaces = {} })
    local empty_strip = offline.list({ min_slots = 5, max_slots = 5 })
    h.expect(empty_strip).count(5)
    h.expect(empty_strip[2].active).equals(false)
    h.expect(empty_strip[2].label).equals("2")

    local workspaces = load_with({
        available = true,
        active_workspace = 7,
        workspaces = {
            { id = 2, name = "code", windows = 3 },
            { id = 7, name = "", windows = 1 },
            { id = 12, name = "extra", windows = 1 },
        },
    })
    local bounded = workspaces.list({ min_slots = 5, max_slots = 10 })
    h.expect(bounded).count(7)
    h.expect(bounded[2].label).equals("code")
    h.expect(bounded[2].occupied).equals(true)
    h.expect(bounded[7].active).equals(true)
    h.expect(bounded[7].occupied).equals(true)

    local fixed = workspaces.list({ min_slots = 5, max_slots = 5 })
    h.expect(fixed).count(5)
    h.expect(fixed[2].occupied).equals(true)
end)

test("window truncates UTF-8 safely and applies fallback on empty title", function(h)
    local wm = {
        available = true,
        active_window = { title = string.rep("ž", 10), app_id = "org.example.App", class = "App" },
        workspaces = {},
    }
    local workspaces = load_with(wm)
    local cut = workspaces.window({ max_chars = 6 })
    h.expect(cut.focused).equals(true)
    h.expect(utf8.len(cut.text)).equals(6)
    h.expect(cut.text).equals(string.rep("ž", 5) .. "…")
    h.expect(cut.title).equals(string.rep("ž", 10))
    h.expect(cut.app).equals("org.example.App")

    h.expect(workspaces.window({ max_chars = 10 }).text).equals(string.rep("ž", 10))

    wm.active_window = { title = "", class = "Steam" }
    local unnamed = workspaces.window({ fallback = "None" })
    h.expect(unnamed.focused).equals(true)
    h.expect(unnamed.text).equals("None")
    h.expect(unnamed.app).equals("Steam")

    wm.active_window = nil
    local empty = workspaces.window({ fallback = "None" })
    h.expect(empty.focused).equals(false)
    h.expect(empty.text).equals("None")
end)

test("focus validates workspace IDs and dispatches when available", function(h)
    local focused = {}
    local workspaces = load_with({
        available = true,
        active_workspace = 1,
        workspaces = {},
        focus_workspace = function(id)
            focused[#focused + 1] = id
        end,
    })
    h.expect(workspaces.focus(3)).equals(true)
    h.expect(workspaces.focus("4")).equals(true)
    h.expect(workspaces.focus(nil)).equals(false)
    h.expect(workspaces.focus("bad")).equals(false)
    h.expect(workspaces.focus(0 / 0)).equals(false)
    h.expect(workspaces.focus(math.huge)).equals(false)
    h.expect(focused).equals({ 3, 4 })
end)

test("glass helpers dispatch when available and ignore invalid inputs", function(h)
    local offline = load_with({ available = false, workspaces = {} })
    h.expect(offline.set_glass_enabled(true)).equals(false)
    h.expect(offline.set_glass_strength(0.5, 0.25)).equals(false)

    local basic = load_with({ available = true, workspaces = {} })
    h.expect(basic.set_glass_enabled(true)).equals(false)
    h.expect(basic.set_glass_strength(0.5, 0.25)).equals(false)

    local enabled_calls = {}
    local strength_calls = {}
    local workspaces = load_with({
        available = true,
        workspaces = {},
        set_glass_enabled = function(value)
            enabled_calls[#enabled_calls + 1] = value
        end,
        set_glass_strength = function(blur, liquid)
            strength_calls[#strength_calls + 1] = { blur, liquid }
        end,
    })
    h.expect(workspaces.set_glass_enabled(true)).equals(true)
    h.expect(workspaces.set_glass_enabled(false)).equals(true)
    h.expect(enabled_calls).equals({ true, false })

    h.expect(workspaces.set_glass_strength(-1, -1)).equals(true)
    h.expect(workspaces.set_glass_strength("0.8", "0.4")).equals(true)
    h.expect(workspaces.set_glass_strength(0 / 0, 1)).equals(false)
    h.expect(workspaces.set_glass_strength(1, math.huge)).equals(false)
    h.expect(workspaces.set_glass_strength("bad", 1)).equals(false)
    h.expect(strength_calls).equals({ { -1, -1 }, { 0.8, 0.4 } })
end)
