local test = require("mesh.test")

local function labelled(ui, label)
    for _, el in ipairs(ui:all({ role = "button" })) do
        if el.attrs["aria-label"] == label or el.name == label then
            return el
        end
    end
    for _, el in ipairs(ui:all({ class = "kit-button" })) do
        if el.attrs["aria-label"] == label or el.name == label then
            return el
        end
    end
    return nil
end

local function graph_settings(extra)
    local out = {
        ["@zenith/dashboard"] = {
            props = {
                global = { wallpaper_picker = "@wallpaper/slice" },
                instances = {},
            },
        },
    }
    if extra then
        for k, v in pairs(extra) do out[k] = v end
    end
    return out
end

local function seed_graph(h)
    h.service("mesh.packages", {
        active_profile = "zenith",
        modules = {
            {
                id = "@zenith/dashboard",
                kind = "ui",
                enabled = true,
                uses = {
                    interfaces = { "mesh.media", "mesh.system" },
                    active_providers = { "mesh.media=@mesh/mpris-media", "mesh.system=@mesh/procfs-system" },
                },
                provides = {
                    settings_instances = { "@zenith/dashboard#default" },
                    settings_schema = {
                        properties = {
                            wallpaper_picker = {
                                type = "string",
                                default = "@wallpaper/slice",
                                label = "Wallpaper picker",
                            },
                        },
                    },
                },
            },
            {
                id = "@zenith/bar",
                kind = "ui",
                enabled = true,
                uses = { interfaces = { "mesh.audio" }, active_providers = { "mesh.audio=@mesh/pipewire-audio" } },
                provides = { settings_instances = { "@zenith/bar#default" } },
            },
            {
                id = "@zenith/launcher",
                kind = "ui",
                enabled = true,
                uses = { interfaces = { "mesh.apps" }, active_providers = { "mesh.apps=@mesh/desktop-apps" } },
                provides = { settings_instances = { "@zenith/launcher#default" } },
            },
            {
                id = "@wallpaper/slice",
                kind = "ui",
                enabled = true,
                uses = { interfaces = { "mesh.wallpapers" }, active_providers = { "mesh.wallpapers=@mesh/wallpaper-directory" } },
                provides = { settings_instances = { "@wallpaper/slice#default" } },
            },
            {
                id = "@wallpaper/honeycomb",
                kind = "ui",
                enabled = false,
                uses = { interfaces = { "mesh.wallpapers" } },
                provides = {},
            },
            {
                id = "@wallpaper/carousel",
                kind = "ui",
                enabled = false,
                uses = { interfaces = { "mesh.wallpapers" } },
                provides = {},
            },
            {
                id = "@launcher/split",
                kind = "ui",
                enabled = false,
                uses = { interfaces = { "mesh.apps" } },
                provides = {},
            },
            {
                id = "@mesh/wallpaper-directory",
                kind = "backend",
                enabled = true,
                provides = { interfaces = { { interface = "mesh.wallpapers", label = "Wallpapers" } } },
            },
        },
    })
    h.service("mesh.composition", {
        mode = "live",
        profile_id = "zenith",
        generation = "gen-42",
        previewing = false,
        can_undo = true,
        can_redo = false,
        roots = {
            { instance = "@zenith/dashboard#default", module = "@zenith/dashboard", active = true, role = "dashboard", anchor = "top" },
            { instance = "@zenith/bar#default", module = "@zenith/bar", active = true, role = "dock", anchor = "left" },
            { instance = "@zenith/launcher#default", module = "@zenith/launcher", active = true, role = "launcher", anchor = "bottom" },
            { instance = "@wallpaper/slice#default", module = "@wallpaper/slice", active = true, anchor = "top" },
        },
        slots = {},
        palette = {},
    })
end

test("module graph maps screen zones, links, and swaps a wallpaper picker in one atomic edit", function(h)
    local ui = h.mount({
        width = 1200,
        settings = graph_settings(),
        output = { width = 1320, height = 960 },
    })
    seed_graph(h)
    h.advance(200)
    ui:find({ role = "tab", name = "Modules" }):click()
    h.advance(300)

    local text = ui:text()
    h.expect(text).contains("Desktop map & module graph")
    h.expect(text).contains("Screen placement map")
    h.expect(text).contains("Module wiring graph")
    h.expect(text).contains("zenith/dashboard")
    h.expect(text).contains("wallpaper/slice")
    h.expect(text).contains("wallpaper_picker")

    local function find_by_aria(class_name, label)
        for _, n in ipairs(ui:all({ class = class_name })) do
            if n.attrs["aria-label"] == label then return n end
        end
        return nil
    end

    local wire_label = "zenith/dashboard wallpaper_picker: wallpaper/slice"
    local wire_node = assert(find_by_aria("graph-node", wire_label), "missing wallpaper_picker wire node")
    wire_node:scroll_into_view()
    h.advance(350)
    wire_node = assert(find_by_aria("graph-node", wire_label))
    wire_node:focus()
    ui:press("Enter")
    h.advance(150)
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("Replace wallpaper_picker on zenith/dashboard")
    h.expect(ui:text()).contains("wallpaper/honeycomb")
    h.expect(ui:text()).contains("wallpaper/carousel")

    assert(labelled(ui, "Replace with @wallpaper/honeycomb"), "missing Replace button"):scroll_into_view()
    h.advance(350)
    assert(labelled(ui, "Replace with @wallpaper/honeycomb")):tap()
    h.advance(100)

    local calls = ui:calls("mesh.composition")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("edit")
    h.expect(calls[1].args.profile_id).equals("zenith")
    h.expect(calls[1].args.action).equals("apply")
    h.expect(calls[1].args.expected_generation).equals("gen-42")

    local edits = calls[1].args.edits
    h.expect(#edits).equals(3)
    h.expect(edits[1].op).equals("root")
    h.expect(edits[1].instance).equals("@wallpaper/honeycomb#default")
    h.expect(edits[1].active).equals(true)
    h.expect(edits[2].op).equals("prop")
    h.expect(edits[2].instance).equals("@zenith/dashboard#default")
    h.expect(edits[2].name).equals("wallpaper_picker")
    h.expect(edits[2].value).equals("@wallpaper/honeycomb")
    h.expect(edits[3].op).equals("root")
    h.expect(edits[3].instance).equals("@wallpaper/slice#default")
    h.expect(edits[3].active).equals(false)

    -- Undo reverts the edit through mesh.composition.
    assert(labelled(ui, "Undo"), "missing Undo button"):scroll_into_view()
    h.advance(350)
    assert(labelled(ui, "Undo")):tap()
    h.advance(100)
    calls = ui:calls("mesh.composition")
    h.expect(calls).count(2)
    h.expect(calls[2].args.action).equals("undo")
    h.expect(ui:diagnostics()).count(0)
end)

test("dragging a panel tile across the monitor stage snaps it to any edge or corner and opens live editor", function(h)
    local ui = h.mount({
        width = 1200,
        settings = graph_settings(),
        output = { width = 1320, height = 960 },
    })
    seed_graph(h)
    h.advance(200)
    ui:find({ role = "tab", name = "Modules" }):click()
    h.advance(300)

    local function find_stage_tile(substr)
        for _, el in ipairs(ui:all({ class = "stage-tile" })) do
            if string.find(tostring(el.attrs["aria-label"] or ""), substr, 1, true) then
                return el
            end
        end
        return nil
    end

    local bar_tile = assert(find_stage_tile("zenith/bar (Left)"), "missing zenith/bar stage tile")
    bar_tile:scroll_into_view()
    h.advance(300)
    bar_tile = assert(find_stage_tile("zenith/bar (Left)"))
    bar_tile:drag_by(430, 0)
    h.advance(100)

    local calls = ui:calls("mesh.composition")
    h.expect(calls).count(1)
    h.expect(calls[1].args.action).equals("apply")
    h.expect(calls[1].args.edits[1]).equals({
        op = "root",
        instance = "@zenith/bar#default",
        active = true,
        anchor = "right",
    })

    -- Clicking an empty corner drop-zone lets the user place a module directly on that corner.
    local tr_zone = assert(labelled(ui, "Place module on Top right"), "missing Top right drop zone")
    tr_zone:tap()
    h.advance(150)
    assert(labelled(ui, "Place here @launcher/split"), "missing Place here button"):scroll_into_view()
    h.advance(300)
    assert(labelled(ui, "Place here @launcher/split")):tap()
    h.advance(100)

    calls = ui:calls("mesh.composition")
    h.expect(calls).count(2)
    h.expect(calls[2].args.edits[1]).equals({
        op = "root",
        instance = "@launcher/split#default",
        active = true,
        anchor = "top-right",
    })

    -- Header button opens the live desktop composition editor surface.
    assert(labelled(ui, "Edit desktop live"), "missing Edit desktop live button"):scroll_into_view()
    h.advance(250)
    assert(labelled(ui, "Edit desktop live")):tap()
    local shown = ui:surface_requests("show")
    h.expect(shown).count(1)
    h.expect(shown[1].surface).equals("@mesh/composition-editor")
    h.expect(ui:diagnostics()).count(0)
end)

test("clicking a picker surface chip on the screen map rewires linked props automatically", function(h)
    local ui = h.mount({
        width = 1200,
        settings = graph_settings(),
        output = { width = 1320, height = 960 },
    })
    seed_graph(h)
    h.advance(200)
    ui:find({ role = "tab", name = "Modules" }):click()
    h.advance(300)

    local chip = nil
    for _, el in ipairs(ui:all({ class = "map-chip" })) do
        if string.find(tostring(el.attrs["aria-label"] or ""), "wallpaper/slice", 1, true) then
            chip = el
            break
        end
    end
    assert(chip, "missing wallpaper/slice chip on screen map")
    chip:scroll_into_view()
    h.advance(350)
    for _, el in ipairs(ui:all({ class = "map-chip" })) do
        if string.find(tostring(el.attrs["aria-label"] or ""), "wallpaper/slice", 1, true) then
            chip = el
            break
        end
    end
    chip:tap()
    h.advance(150)

    assert(labelled(ui, "Replace with @wallpaper/carousel"), "missing Replace button for wallpaper/carousel"):scroll_into_view()
    h.advance(350)
    assert(labelled(ui, "Replace with @wallpaper/carousel")):tap()
    h.advance(100)

    local calls = ui:calls("mesh.composition")
    h.expect(calls).count(1)
    local edits = calls[1].args.edits
    h.expect(#edits).equals(3)
    h.expect(edits[1]).equals({ op = "root", instance = "@wallpaper/carousel#default", active = true })
    h.expect(edits[2]).equals({ op = "prop", instance = "@zenith/dashboard#default", name = "wallpaper_picker", value = "@wallpaper/carousel" })
    h.expect(edits[3]).equals({ op = "root", instance = "@wallpaper/slice#default", active = false })
    h.expect(ui:diagnostics()).count(0)
end)

test("module graph renders in Slovak without missing translations", function(h)
    local ui = h.mount({
        width = 1200,
        settings = graph_settings({ shell = { i18n = { locale = "sk" } } }),
        output = { width = 1320, height = 960 },
    })
    seed_graph(h)
    h.advance(200)
    ui:find({ role = "tab", name = "Moduly" }):click()
    h.advance(300)

    local text = ui:text()
    h.expect(text).contains("Mapa obrazovky a graf modulov")
    h.expect(text).contains("Graf prepojenia modulov")
    h.expect(ui:diagnostics()).count(0)
end)
