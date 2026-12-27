local test = require("mesh.test")

local function open(h, extra, sk)
    local debug = {
        overlay_enabled = true,
        layout_bounds_enabled = false,
        element_picker_enabled = false,
        profiling_enabled = false,
        profiling_session_id = 4,
        modules = { { id = "@mesh/debug-inspector" } },
        active_surfaces = { "@mesh/debug-inspector" },
        backend_runtimes = {},
    }
    for key, value in extra or {} do debug[key] = value end
    local ui = h.mount({
        width = 520, output = { width = 1280, height = 800 },
        settings = sk and { shell = { i18n = { locale = "sk" } } } or nil,
        services = { ["mesh.debug"] = debug },
    })
    h.advance(200)
    h.service("mesh.debug", debug)
    return ui
end

test("the inspector stays idle until profiling is requested", function(h)
    local ui = open(h)
    h.expect(ui:all({ text = "Profiling is off" })).count(1)
    h.expect(ui:text()).contains("Session 4")
    h.expect(ui:calls("mesh.debug")).count(0)
    ui:find({ class = "profiling-toggle" }):press("Enter")
    h.expect(ui:calls("mesh.debug")[1].method).equals("toggle_profiling")
    h.service("mesh.debug", { profiling_enabled = true, profiling_session_id = 5 })
    h.expect(ui:text()).contains("Stop profiling").contains("Session 5")
    ui:find({ class = "layout-bounds-toggle" }):click()
    h.expect(ui:calls("mesh.debug")[2].method).equals("toggle_layout_bounds")
    ui:find({ class = "icon-button" }):click()
    h.expect(ui:calls("mesh.debug")[3].method).equals("toggle_overlay")
    h.expect(ui:diagnostics()).count(0)
end)

test("inspecting a partial script snapshot keeps the useful element data", function(h)
    local ui = open(h)
    ui:find({ class = "inspect-trigger" }):click()
    h.expect(ui:calls("mesh.debug")[1].method).equals("toggle_element_picker")
    h.service("mesh.debug", { element_picker_enabled = true })
    h.expect(ui:text()).contains("Picking…")
    h.expect(ui:all({ class = "inspect-trigger-active" })).count(1)
    h.service("mesh.debug", { element_picker_enabled = false, inspected_element = {
        module_id = "@mesh/settings", surface_id = "@mesh/settings#default", tag = "button", classes = "save active",
        source_file = "src/main.mesh", source_line = 42, bounds = { width = 120, height = 48 },
        box_model = { padding = { top = 2, right = 6, bottom = 2, left = 6 } },
        script = { component = "Toolbar", state_generation = 19 },
    } })
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("button.save.active").contains("Toolbar").contains("content 108 × 44 px")
    ui:find({ class = "open-source-button" }):click()
    h.expect(ui:calls("mesh.debug")[2].method).equals("open_source")
    h.expect(ui:calls("mesh.debug")[2].args).equals({ path = "src/main.mesh", line = 42 })
    h.service("mesh.debug", { inspected_element = { tag = "button", source_file = "" } })
    h.expect(ui:text()).contains("Source unavailable").lacks("Toolbar")
    h.expect(ui:all({ class = "open-source-button" })).count(0)
end)

test("the modules filter searches nested contracts and distinguishes an empty result", function(h)
    local entries = {}
    for i = 1, 12 do
        entries[i] = { module_id = "@demo/app-" .. tostring(i), kind = "ui", enabled = true,
            uses = { interfaces = { i == 12 and "mesh.audio" or "mesh.settings" } } }
    end
    local ui = open(h, { module_graph = entries })
    ui:find({ role = "tab", name = "Modules" }):tap()
    local filter = { class = "module-filter" }
    ui:find(filter):type("MESH.AUDIO")
    h.expect(ui:all({ class = "module-card" })).count(1)
    h.expect(ui:text()).contains("@demo/app-12")
    ui:find(filter):type("-missing")
    h.expect(ui:text()).contains("No matching modules").lacks("No module graph loaded")
    h.expect(ui:diagnostics()).count(0)
end)

test("the module list reaches the final entry, resets on search and clamps after refresh", function(h)
    local entries = {}
    for i = 1, 9 do
        entries[i] = { module_id = "@demo/app-" .. tostring(i), kind = "ui", enabled = true }
    end
    local ui = open(h, { module_graph = entries })
    ui:find({ role = "tab", name = "Modules" }):press("Enter")
    local nextPage = { role = "button", name = "Next" }
    local previousPage = { role = "button", name = "Previous" }
    h.expect(ui:find(previousPage).disabled).truthy()
    h.expect(ui:all({ class = "module-card" })).count(4)
    ui:find(nextPage):tap()
    h.expect(ui:text()).contains("@demo/app-5").lacks("@demo/app-1")
    ui:find(nextPage):press("Space")
    h.expect(ui:text()).contains("@demo/app-9")
    h.expect(ui:find(nextPage).disabled).truthy()
    ui:find(previousPage):tap()
    ui:find({ class = "module-filter" }):type("app")
    h.expect(ui:text()).contains("@demo/app-1")
    ui:find(nextPage):tap()
    h.service("mesh.debug", { module_graph = { entries[1] } })
    h.expect(ui:text()).contains("@demo/app-1")
    h.expect(ui:all(nextPage)).count(0)
    h.expect(ui:diagnostics()).count(0)
end)

test("the active tab and only its current page follow the inspector shortcut", function(h)
    local profile = { surfaces = {}, backends = {} }
    for i = 1, 4 do
        local id = "@demo/app-" .. tostring(i)
        profile.surfaces[i] = { surface_id = id .. "#panel", module_id = id }
        profile.backends[i] = { provider_id = id, interface = "demo.clock." .. tostring(i) }
    end
    local ui = open(h, {
        profiling_enabled = true, profiling = profile,
        backend_runtimes = { { interface = "demo.clock.4", provider_id = "@demo/app-4", status = "running", message = "Synced" } },
    })
    local function expectTab(name)
        local selected = 0
        for _, tab in ui:all({ role = "tab" }) do
            if tab.selected then
                selected += 1
                h.expect(tab.name).equals(name)
            end
        end
        h.expect(selected).equals(1)
    end
    expectTab("Overview")
    ui:find({ role = "tab", name = "Surfaces" }):tap()
    expectTab("Surfaces")
    ui:find({ role = "button", name = "Next" }):tap()
    h.expect(ui:text()).contains("@demo/app-4#panel")
    ui:press("Tab", { ctrl = true })
    expectTab("Backends")
    h.expect(ui:text()).contains("demo.clock.1").lacks("demo.clock.4")
    ui:find({ role = "button", name = "Next" }):tap()
    h.expect(ui:text()).contains("demo.clock.4").contains("running: Synced")
    ui:press("Tab", { ctrl = true })
    expectTab("Benchmarks")
    h.expect(ui:all({ role = "button", name = "Next" })).count(0)
    ui:press("Tab", { ctrl = true })
    expectTab("Overview")
    h.expect(ui:diagnostics()).count(0)
end)

test("benchmark actions name their scenario and wait for profiling before running", function(h)
    local ui = open(h)
    ui:find({ role = "tab", name = "Benchmarks" }):tap()
    ui:find({ role = "button", name = "Start profiling first for Hover" }):press("Space")
    h.expect(ui:calls("mesh.debug")).count(1)
    h.expect(ui:calls("mesh.debug")[1].method).equals("toggle_profiling")
    h.service("mesh.debug", { profiling_enabled = true })
    ui:find({ role = "button", name = "Run scenario for Hover" }):press("Enter")
    h.expect(ui:calls("mesh.debug")[2].method).equals("run_benchmark")
    h.expect(ui:calls("mesh.debug")[2].args.scenario_id).equals("hover")
    h.expect(ui:diagnostics()).count(0)
end)

test("the installed graph can be searched and cleared within one callback budget", function(h)
    local ui = h.mount({ width = 360, output = { width = 360, height = 560 } })
    h.advance(250)
    ui:find({ role = "tab", name = "Modules" }):tap()
    local filter = ui:find({ class = "module-filter" })
    filter:type("zzneveramatch")
    h.expect(ui:diagnostics()).count(0)
    h.expect(ui:text()).contains("No matching modules")
    ui:press("a", { ctrl = true })
    ui:type("debug-inspector")
    h.expect(ui:text()).contains("@mesh/debug-inspector")
    ui:press("a", { ctrl = true })
    ui:press("Backspace")
    h.expect(ui:all({ class = "module-card" })).count(4)
    local body = ui:find({ class = "inspector-body" }).rect
    local pager = ui:find({ class = "pager" }).rect
    h.expect(body.y + body.height <= pager.y).truthy()
    h.expect(pager.y + pager.height <= 560).truthy()
    h.expect(ui:diagnostics()).count(0)
end)

test("the search includes interface names but excludes private instance settings", function(h)
    local ui = open(h, { module_graph = {
        { module_id = "@demo/first", provides = { settings_values = { token = "private-example" } } },
        { module_id = "@demo/second", provides = { interfaces = { { interface = "demo.messages" } } } },
    } })
    ui:find({ role = "tab", name = "Modules" }):tap()
    ui:find({ class = "module-filter" }):type("private-example")
    h.expect(ui:text()).contains("No matching modules")
    ui:press("a", { ctrl = true })
    ui:type("demo.messages")
    h.expect(ui:text()).contains("@demo/second").lacks("@demo/first")
    h.expect(ui:diagnostics()).count(0)
end)

test("the Slovak inspector names all tabs and benchmark actions", function(h)
    local ui = open(h, nil, true)
    h.expect(ui:text()).contains("Profilovanie je vypnuté").contains("Relácia 4")
    local tabs = ui:all({ role = "tab" })
    h.expect(tabs).count(6)
    for i, name in { "Prehľad", "Prvky", "Moduly", "Plochy", "Služby", "Testy výkonu" } do
        h.expect(tabs[i].name).equals(name)
    end
    tabs[6]:tap()
    h.expect(ui:all({ role = "button", name = "Spustiť profilovanie pre scenár Pohyb ukazovateľa" })).count(1)
    h.expect(ui:accessibility_issues({ keyboard = true })).count(0)
    h.expect(ui:diagnostics()).count(0)
end)
