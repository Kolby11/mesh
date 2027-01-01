local test = require("mesh.test")

-- The shared page anatomy (@mesh/settings-kit): page head or breadcrumb, hero,
-- titled groups of rows, object tiles and folded rows, on the pages that use it.

local NETWORK = {
    ["mesh.network"] = { available = true, wifi_enabled = true, kind = "wifi", ssid = "Orchard", signal = 82 },
    ["mesh.network-details"] = {
        available = true,
        connection = { kind = "wifi", name = "Orchard", ssid = "Orchard", signal = 82, security = "WPA2", band = "5 GHz", interface = "wlan0", ip4 = "192.168.1.24" },
        networks = {
            { ssid = "Orchard", signal = 82, security = "WPA2", band = "5 GHz", saved = true, active = true, bssid = "a", channel = 44, frequency_mhz = 5220, rate_mbps = 866 },
            { ssid = "Library Guest", signal = 64, security = "Open", band = "2.4 GHz", saved = false, active = false, bssid = "b", channel = 6, frequency_mhz = 2437, rate_mbps = 144 },
            { ssid = "Cafe Corner", signal = 41, security = "WPA3", band = "5 GHz", saved = false, active = false, bssid = "c", channel = 36, frequency_mhz = 5180, rate_mbps = 400 },
        },
        saved = { { name = "Orchard", kind = "wifi", autoconnect = true, active = true, uuid = "1" } },
    },
}

local BLUETOOTH = {
    ["mesh.bluetooth"] = {
        available = true, powered = true, adapter_name = "studio", discoverable = true,
        paired_devices = {
            { id = "AA", name = "Headphones", icon = "audio-headphones", paired = true, connected = true, battery = 74, address = "AA" },
            { id = "BB", name = "Keyboard", icon = "input-keyboard", paired = true, connected = false, battery = -1, address = "BB" },
        },
        nearby_devices = { { id = "CC", name = "Phone", icon = "phone", paired = false, connected = false, battery = -1, address = "CC" } },
    },
}

local function mount(h, services, tab, options)
    options = options or {}
    local ui = h.mount({
        services = services,
        theme = options.theme,
        settings = options.settings,
        width = 1200,
        output = { width = 1320, height = 900 },
    })
    h.advance(200)
    ui:find({ role = "tab", name = tab }):click()
    h.advance(300)
    return ui
end

local function group(ui, label)
    return ui:query({ role = "group", name = label })
end

local function focused(ui)
    for _, el in ui:all({ role = "button" }) do
        if el.focused then return el end
    end
    for _, el in ui:all({ role = "switch" }) do
        if el.focused then return el end
    end
    return nil
end

test("the Wi-Fi page leads with the radio and lists networks as named rows in titled groups", function(h)
    local ui = mount(h, NETWORK, "Wi-Fi & Network")
    h.expect(group(ui, "Wi-Fi")).exists()
    h.expect(ui:find({ role = "switch", name = "Wi-Fi" }).checked).equals(true)
    h.expect(ui:text()).contains("Connected to Orchard · 82%")
    h.expect(group(ui, "Available networks")).exists()
    h.expect(group(ui, "Saved networks")).exists()
    local row = ui:find({ role = "button", name = "Library Guest" })
    h.expect(row.attrs["aria-description"]).equals("Open · 2.4 GHz")
    h.expect(ui:find({ role = "button", name = "Cafe Corner" }).attrs["aria-description"]).equals("Secured, WPA3 · 5 GHz")
    -- The page draws its own title; the shared header is not repeated.
    h.expect(#ui:all({ text = "Wi-Fi & Network" })).equals(2)
    h.expect(ui:diagnostics()).count(0)
end)

test("a network row opens its subpage under a breadcrumb that leads back", function(h)
    local ui = mount(h, NETWORK, "Wi-Fi & Network")
    ui:find({ role = "button", name = "Cafe Corner" }):click()
    h.advance(200)
    local crumb = ui:find({ role = "button", name = "Back to Wi-Fi & Network" })
    h.expect(crumb).exists()
    h.expect(ui:text()).contains("Connection details")
    h.expect(ui:query({ role = "button", name = "Library Guest" })).equals(nil)
    crumb:click()
    h.advance(200)
    h.expect(ui:find({ role = "button", name = "Library Guest" })).exists()
    h.expect(ui:query({ role = "button", name = "Back to Wi-Fi & Network" })).equals(nil)
end)

test("the group action scans and the hero switch turns the radio off", function(h)
    local ui = mount(h, NETWORK, "Wi-Fi & Network")
    ui:find({ role = "button", name = "Scan" }):click()
    h.advance(100)
    local refreshed = false
    for _, call in ui:calls("mesh.network-details") do
        if call.method == "refresh" then refreshed = true end
    end
    h.expect(refreshed).equals(true)
    ui:find({ role = "switch", name = "Wi-Fi" }):click()
    h.advance(100)
    local toggled = nil
    for _, call in ui:calls("mesh.network") do
        if call.method == "set_wifi_enabled" then toggled = call end
    end
    h.expect(toggled).exists()
end)

test("keyboard focus follows reading order: hero, hero actions, group action, rows", function(h)
    local ui = mount(h, NETWORK, "Wi-Fi & Network")
    ui:find({ role = "switch", name = "Wi-Fi" }):focus()
    local order = {}
    for _ = 1, 5 do
        ui:press("Tab")
        h.advance(50)
        local el = focused(ui)
        order[#order + 1] = el and el.name or "?"
    end
    h.expect(order).equals({ "Properties", "Disconnect", "Scan", "Library Guest", "Cafe Corner" })
end)

test("paired devices are tiles that open the device; nearby devices pair in place", function(h)
    local ui = mount(h, BLUETOOTH, "Bluetooth")
    h.expect(ui:text()).contains("On, visible as “studio”")
    local tile = ui:find({ role = "button", name = "Headphones" })
    h.expect(tile.classes).contains("kit-object")
    h.expect(tile.attrs["aria-description"]).equals("Connected · 74%")
    ui:find({ role = "button", name = "Pair Phone" }):click()
    h.advance(100)
    local paired = nil
    for _, call in ui:calls("mesh.bluetooth") do
        if call.method == "pair" then paired = call end
    end
    h.expect(paired).exists()
    tile:click()
    h.advance(200)
    h.expect(ui:find({ role = "button", name = "Back to Bluetooth" })).exists()
    h.expect(ui:text()).contains("Details")
    h.expect(ui:diagnostics()).count(0)
end)

test("a missing provider shows the page's empty state instead of blank groups", function(h)
    local ui = mount(h, {}, "Bluetooth")
    h.expect(ui:find({ role = "switch", name = "Bluetooth" }).disabled).equals(true)
    h.expect(group(ui, "My devices")).equals(nil)
end)

test("continuous values are named sliders that write when the keyboard moves them", function(h)
    local ui = mount(h, { ["mesh.brightness"] = { available = true, level = 70 }, ["mesh.display"] = { available = true, night_light = false } }, "Display")
    local level = ui:find({ role = "slider", name = "Brightness" })
    h.expect(level.disabled).equals(false)
    h.expect(level.attrs["aria-valuetext"]).equals("70%")
    h.expect(ui:find({ role = "switch", name = "Night light" }).checked).equals(false)
    -- The temperature only applies while night light is on.
    h.expect(ui:find({ role = "slider", name = "Colour temperature" }).disabled).equals(true)
    h.service("mesh.display", { night_light = true })
    h.advance(100)
    h.expect(ui:find({ role = "slider", name = "Colour temperature" }).disabled).equals(false)
    level:press("ArrowLeft")
    h.advance(100)
    local writes = {}
    for _, call in ui:calls("mesh.brightness") do
        if call.method == "set" then writes[#writes + 1] = call end
    end
    h.expect(#writes > 0).equals(true)

    h.expect(writes[#writes].args.level).below(70)
end)

test("less-used rows fold behind a More options row", function(h)
    local ui = mount(h, { ["mesh.compositor"] = { available = true, enabled = true } }, "Appearance")
    local more = ui:find({ role = "button", name = "More options" })
    h.expect(more.expanded).equals(false)
    h.expect(ui:query({ text = "Corner radius" })).equals(nil)
    more:click()
    h.advance(100)
    h.expect(ui:find({ role = "button", name = "Fewer options" }).expanded).equals(true)
    h.expect(ui:text()).contains("Corner radius")
end)

test("the window rules of a theme show as switches that write the user's own", function(h)
    local ui = mount(h, { ["mesh.compositor"] = {
        available = true, enabled = true, parts = { rules = true, titlebars = true }, titlebars_choice = "theme",
        window = { titlebar_height = 28, titlebar_buttons = "right" },
        rules = {
            { selector = "terminal", source = "theme", enabled = true, properties = { opacity = 0.9, blur = true }, unsupported = {} },
            { selector = "class:org.gnome.Clocks", source = "user", enabled = false, properties = { float = true }, unsupported = {} },
        },
    } }, "Appearance")
    local terminals = ui:find({ role = "switch", name = "Terminals" })
    h.expect(terminals.checked).equals(true)
    h.expect(ui:text()).contains("90% opaque · Blur behind")
    h.expect(ui:find({ role = "switch", name = "org.gnome.Clocks" }).checked).equals(false)
    terminals:press(" ")
    h.advance(100)
    ui:find({ role = "radio", name = "Never" }):press("Enter")
    h.advance(100)
    local rules, bars = nil, nil
    for _, call in ui:calls("mesh.settings") do
        if call.method == "set_provider_setting" then
            if call.args.field == "window_rules" then rules = call.args.value end
            if call.args.field == "titlebars" then bars = call.args.value end
        end
    end
    h.expect(rules).exists()
    h.expect(rules.terminal.enabled).equals(false)
    h.expect(bars).equals("off")
end)

for _, theme in { "@tapedeck/theme", "@mesh/material", "@paper/theme" } do
    test("the " .. theme .. " theme restyles the groups without new diagnostics", function(h)
        local ui = mount(h, BLUETOOTH, "Bluetooth", { theme = theme })
        h.expect(group(ui, "Nearby devices")).exists()
        h.expect(ui:diagnostics()).count(0)
    end)
end

test("page and group titles carry heading roles with levels", function(h)
    local ui = mount(h, NETWORK, "Wi-Fi & Network")
    local by_name = {}
    for _, el in ui:all({ role = "heading" }) do
        by_name[el.name] = el
    end
    h.expect(by_name["Wi-Fi & Network"]).exists()
    h.expect(by_name["Wi-Fi & Network"].attrs["aria-level"]).equals("1")
    h.expect(by_name["Available networks"]).exists()
    h.expect(by_name["Available networks"].attrs["aria-level"]).equals("2")
    h.expect(by_name["Saved networks"]).exists()
    h.expect(by_name["Saved networks"].attrs["aria-level"]).equals("2")
    h.expect(ui:diagnostics()).count(0)
end)

test("the first weekday follows the old preference until a locale choice is committed", function(h)
    local ui = mount(h, {}, "Language & Time", {
        settings = { ["@mesh/settings"] = { props = { global = { first_day = "saturday" } } } },
    })
    local function day(name) return ui:find({ role = "radio", name = name }) end
    h.expect(day("Saturday").checked).truthy()
    day("Sunday"):click()
    h.advance(300)
    h.expect(day("Sunday").checked).truthy()
    h.expect(day("Saturday").checked).falsy()
    day("Monday"):press("Space")
    h.advance(300)
    h.expect(day("Monday").checked).truthy()
    for _, call in ui:calls("mesh.settings") do
        h.expect(call.method == "set_prop" and call.args.prop == "first_day").falsy()
    end
    h.expect(ui:diagnostics()).count(0)
end)
