local test = require("mesh.test")

local function app(id, name)
    return { id = id, name = name, icon = "", running = false, pinned = false, windows = 0, focused = false }
end

local function services()
    return {
        ["mesh.theme"] = { backdrop_image = "/tmp/wallpaper.png" },
        ["mesh.apps"] = {
            installed = {
                app("librewolf", "LibreWolf"),
                app("firefox", "Firefox"),
                app("keepassxc", "KeePassXC"),
                app("obsidian", "Obsidian"),
                app("neovim", "Neovim"),
            },
        },
    }
end

test("the split launcher filters apps, navigates with arrows, and launches on Enter", function(h)
    local ui = h.mount({ services = services(), output = { width = 1280, height = 800 } })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:find({ class = "art-image" }).attrs.src).equals("/tmp/wallpaper.png")

    local search = ui:find({ ref = "search" })
    h.expect(search.focused).truthy()

    search:type("obs")
    h.advance(50)
    h.expect(ui:all({ class = "app-row" })).count(1)
    h.expect(ui:text()).contains("Obsidian")

    ui:press("ArrowDown")
    ui:press("Enter")
    h.advance(50)

    local calls = ui:calls("mesh.apps")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("activate")
    h.expect(calls[1].args.id).equals("obsidian")
    h.expect(ui:surface_requests("hide")[1].surface).equals("@launcher/split")
    h.expect(ui:diagnostics()).count(0)
end)
