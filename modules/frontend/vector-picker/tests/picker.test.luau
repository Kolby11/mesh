local test = require("mesh.test")

local function services(installed)
    return { ["mesh.apps"] = { available = true, installed = installed, apps = {} } }
end

local function shortcut(ui, label)
    for _, node in ui:all({ class = "shortcut" }) do
        if node.attrs["aria-label"] == label then return node end
    end
    error("no shortcut labelled " .. label)
end

local APPS = {
    { id = "firefox", name = "Firefox" },
    { id = "kitty", name = "kitty" },
    { id = "org.kde.dolphin", name = "Dolphin" },
}

test("each role takes its preferred application or an installed alternative", function(h)
    local ui = h.mount({ services = services(APPS) })
    h.expect(ui:all({ class = "shortcut" })).count(7)
    h.expect(shortcut(ui, "FIREFOX · NETWORK ACCESS").disabled).equals(false)
    h.expect(shortcut(ui, "KITTY · COMMAND INTERFACE").disabled).equals(false)
    h.expect(shortcut(ui, "FILES · FILE SYSTEM").disabled).equals(false)
    h.expect(shortcut(ui, "MUSIC · NOT INSTALLED").disabled).equals(true)
    h.expect(ui:diagnostics()).count(0)
end)

test("activating a shortcut launches its application", function(h)
    local ui = h.mount({ services = services(APPS) })
    shortcut(ui, "KITTY · COMMAND INTERFACE"):click()
    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("activate")
    h.expect(calls[1].args.id).equals("kitty")
    h.expect(calls[1].status).equals("completed")
end)

test("a prop selects another application, and Slovak names the roles", function(h)
    local installed = table.clone(APPS)
    installed[#installed + 1] = { id = "org.gnome.Epiphany", name = "Web" }
    local ui = h.mount({
        services = services(installed),
        props = { browser = "org.gnome.Epiphany" },
        settings = { shell = { i18n = { locale = "sk" } } },
    })
    h.expect(shortcut(ui, "WEB · PRÍSTUP NA SIEŤ")).exists()
    h.expect(shortcut(ui, "HUDBA · NENAINŠTALOVANÉ").disabled).equals(true)
end)
