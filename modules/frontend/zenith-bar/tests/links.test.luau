local test = require("mesh.test")

local function services()
    return {
        ["mesh.wm"] = { active_workspace = 1, workspaces = { { id = 1, name = "", windows = 0 } } },
        ["mesh.network"] = {
            kind = "wifi", connectivity = "full", ssid = "Attic", signal = 55, wifi_enabled = true,
            networks = {
                { id = "a", ssid = "Attic", signal = 55, secured = true, connected = true },
                { id = "b", ssid = "Cafe", signal = 40, secured = false, connected = false },
            },
        },
        ["mesh.power"] = { level = 64, charging = false, energy_full_watt_hours = 50 },
        ["mesh.bluetooth"] = {
            powered = true,
            paired_devices = {
                { id = "h", name = "Headphones", paired = true, connected = true, battery = 80 },
                { id = "m", name = "Mouse", paired = true, connected = false },
            },
        },
    }
end

local function open_links(h, state)
    local ui = h.mount({ services = state or services() })
    h.advance(600)
    ui:find({ ref = "zenithLinks" }):hover()
    h.advance(800)
    return ui
end

local function called(ui, interface, method)
    for _, call in ui:calls(interface) do
        if call.method == method then return call end
    end
    return nil
end

local function many(count)
    local list = {}
    for index = 1, count do
        list[index] = { id = "n" .. index, ssid = "Network " .. index, signal = 100 - index * 4, secured = index % 2 == 0, connected = index == 1 }
    end
    return list
end

local function row_names(ui)
    local list = {}
    for _, row in ui:all({ class = "link-row" }) do list[#list + 1] = row.name end
    return list
end

test("one drawer lists Wi-Fi networks and paired Bluetooth devices", function(h)
    local ui = open_links(h)
    for _, text in { "Attic", "Cafe", "Headphones", "Battery 80%", "Mouse", "Paired" } do
        h.expect(ui:text()).contains(text)
    end
    ui:find({ role = "button", name = "Cafe Open" }):click()
    h.expect(called(ui, "mesh.network", "connect").args.id).equals("b")
    ui:find({ role = "button", name = "Mouse Paired" }):click()
    h.expect(called(ui, "mesh.bluetooth", "connect").args.id).equals("m")
    h.advance(50)
    ui:find({ role = "button", name = "Headphones Battery 80%" }):click()
    h.expect(called(ui, "mesh.bluetooth", "disconnect").args.id).equals("h")
    h.expect(ui:query({ class = "link-note" })).falsy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the drawer switches Wi-Fi and Bluetooth", function(h)
    local ui = open_links(h)
    ui:find({ role = "switch", name = "Wi-Fi" }):click()
    ui:find({ role = "switch", name = "Bluetooth" }):click()
    h.expect(called(ui, "mesh.network", "set_wifi_enabled").args.enabled).equals(false)
    h.expect(called(ui, "mesh.bluetooth", "set_enabled").args.enabled).equals(false)
    h.expect(ui:diagnostics()).count(0)
end)

test("opening the drawer scans for Wi-Fi and leaves Bluetooth discovery alone", function(h)
    local ui = open_links(h)
    h.expect(called(ui, "mesh.network", "scan")).truthy()
    h.expect(ui:calls("mesh.bluetooth")).count(0)
end)

test("a refused connection is named on its row and explained, and the drawer keeps its size", function(h)
    local ui = open_links(h)
    h.reply("mesh.network", "connect", { ok = false, error = "Secrets were required, but not provided" })
    local height = ui:find({ class = "links-content" }).rect.height
    ui:find({ role = "button", name = "Cafe Open" }):click()
    h.advance(50)
    h.expect(ui:find({ role = "button", name = "Cafe Failed" })).truthy()
    h.expect(ui:query({ class = "link-note" }).hidden).falsy()
    h.expect(ui:text()).contains("To enter a password, open Settings.")
    h.expect(ui:find({ class = "links-content" }).rect.height).equals(height)
    h.expect(ui:diagnostics()).count(0)
end)

test("a refused Bluetooth connection is named on its row", function(h)
    local ui = open_links(h)
    h.reply("mesh.bluetooth", "connect", { ok = false, error = "br-connection-page-timeout" })
    ui:find({ role = "button", name = "Mouse Paired" }):click()
    h.advance(50)
    h.expect(ui:find({ role = "button", name = "Mouse Failed" })).truthy()
end)

test("rows keep their place while the drawer is open and sort again once it has closed", function(h)
    local ui = open_links(h)
    local height = ui:find({ class = "links-content" }).rect.height
    h.service("mesh.network", { ssid = "Cafe", networks = {
        { id = "z", ssid = "Zoo", signal = 90, secured = true, connected = false },
        { id = "b", ssid = "Cafe", signal = 80, secured = false, connected = true },
        { id = "a", ssid = "Attic", signal = 20, secured = true, connected = false },
    } })
    h.advance(50)
    h.expect(row_names(ui)).equals({ "Attic Secured", "Cafe Connected", "Zoo Secured", "Headphones Battery 80%", "Mouse Paired" })
    h.expect(ui:find({ class = "links-content" }).rect.height).equals(height)
    ui:leave()
    h.advance(1200)
    ui:find({ ref = "zenithLinks" }):hover()
    h.advance(800)
    h.expect(row_names(ui)[1]).equals("Zoo Secured")
end)

test("the drawer has one size for no network, twenty networks and radios switched off", function(h)
    local ui = open_links(h)
    local height = ui:find({ class = "links-content" }).rect.height
    local function same()
        h.advance(700)
        h.expect(ui:find({ class = "links-content" }).rect.height).equals(height)
    end
    h.service("mesh.network", { networks = many(20) })
    same()
    h.expect(ui:all({ class = "link-row" })).count(22)
    h.service("mesh.network", { networks = {}, kind = "none", ssid = "" })
    same()
    h.expect(ui:text()).contains("No networks found")
    h.service("mesh.network", { wifi_enabled = false })
    same()
    h.expect(ui:text()).contains("Wi-Fi is off")
    h.service("mesh.network", { kind = "ethernet", interface_name = "enp3s0" })
    same()
    h.expect(ui:text()).contains("Wired connection")
    h.service("mesh.bluetooth", { powered = false })
    same()
    h.expect(ui:text()).contains("Bluetooth is off")
    h.service("mesh.bluetooth", { powered = true, paired_devices = {} })
    same()
    h.expect(ui:text()).contains("No paired devices")
    h.expect(ui:diagnostics()).count(0)
end)

test("the wheel scrolls a long network list", function(h)
    local state = services()
    state["mesh.network"].networks = many(20)
    local ui = open_links(h, state)
    local first = ui:all({ class = "link-row" })[1]
    local top = first.rect.y
    first:wheel(-3)
    h.advance(400)
    h.expect(ui:all({ class = "link-row" })[1].rect.y < top).truthy()
end)

test("the keyboard walks the drawer's switches and rows", function(h)
    local ui = h.mount({ services = services() })
    h.advance(600)
    ui:find({ ref = "zenithLinks" }):focus()
    ui:press("Enter")
    h.advance(800)
    local stops = {}
    h.expect(ui:find({ role = "switch", name = "Wi-Fi" }).focused).truthy()
    for _ = 1, 6 do
        ui:press("Tab")
        for _, tag in { "switch", "button" } do
            for _, node in ui:all({ tag = tag }) do
                if node.focused then stops[#stops + 1] = node.name end
            end
        end
    end
    h.expect(stops).equals({ "Attic Connected", "Cafe Open", "Bluetooth", "Headphones Battery 80%", "Mouse Paired", "More in Settings" })
    h.expect(ui:accessibility_issues()).count(0)
end)

test("the drawer reads in Slovak", function(h)
    local state = services()
    state["mesh.bluetooth"].paired_devices = {}
    local ui = h.mount({ services = state, settings = { shell = { i18n = { locale = "sk" } } } })
    h.advance(600)
    ui:find({ ref = "zenithLinks" }):hover()
    h.advance(800)
    h.expect(ui:text()).contains("Žiadne spárované zariadenia")
end)
