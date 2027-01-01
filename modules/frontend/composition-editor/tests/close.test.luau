local test = require("mesh.test")

test("the close button hides the editor surface", function(h)
    local ui = h.mount()
    h.expect(ui:surface_requests("hide")).count(0)
    ui:find({ class = "close" }):click()
    local hides = ui:surface_requests("hide")
    h.expect(hides).count(1)
    h.expect(hides[1].surface).equals("@mesh/composition-editor")
end)

test("surface previews use the published generation and keep the editor reachable", function(h)
    local state = {
        profile_id = "fixture", generation = "original", mode = "normal",
        previewing = false, can_undo = false, can_redo = false,
        slots = {}, palette = {},
        roots = {
            {instance = "@test/bar#default", module = "@test/bar", active = true, role = "dock", anchor = "top"},
            {instance = "@test/bar#copy-1", module = "@test/bar", active = false},
        },
    }
    local ui = h.mount({ services = { ["mesh.composition"] = state } })
    h.advance(100)
    h.expect(ui:text()).contains("@test/bar#default")
    local duplicate = ui:find({ class = "duplicate-surface" })
    h.expect(duplicate.name).equals("Duplicate")
    duplicate:click()
    local calls = ui:calls("mesh.composition")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("edit")
    h.expect(calls[1].status).equals("completed")
    h.expect(calls[1].args.expected_generation).equals("original")
    h.expect(calls[1].args.edits[1].instance).equals("@test/bar#copy-2")
    state.previewing = true
    state.generation = "draft"
    h.service("mesh.composition", state)
    h.advance(50)
    ui:find({ class = "close" }):click()
    h.expect(ui:surface_requests("hide")).count(0)
    ui:find({ role = "button", name = "Discard" }):click()
    local cancel = ui:calls("mesh.composition")[2]
    h.expect(cancel.status).equals("completed")
    h.expect(cancel.args.action).equals("cancel")
    h.expect(cancel.args.expected_generation).equals("draft")
end)

test("the move button follows the placed anchor regardless of shell role", function(h)
    local ui = h.mount({ services = {
        ["mesh.composition"] = {
            profile_id = "fixture", generation = "original", mode = "normal",
            previewing = false, can_undo = false, can_redo = false,
            slots = {}, palette = {}, roots = {
                {instance = "@test/bar#default", module = "@test/bar", active = true, role = "dock", anchor = "left"},
                {instance = "@test/window#default", module = "@test/window", active = true},
            },
        },
    } })
    h.advance(100)
    local move = ui:find({ class = "move-surface" })
    h.expect(move.name).equals("left")
    move:click()
    local request = ui:calls("mesh.composition")[1]
    h.expect(request.args.action).equals("preview")
    h.expect(request.args.edits[1]).equals({
        op = "root", instance = "@test/bar#default", active = true, anchor = "top",
    })
end)

test("dragging a tile on the live desktop stage previews the new edge anchor live", function(h)
    local ui = h.mount({ services = {
        ["mesh.composition"] = {
            profile_id = "fixture", generation = "original", mode = "normal",
            previewing = false, can_undo = false, can_redo = false,
            slots = {}, palette = {}, roots = {
                {instance = "@test/bar#default", module = "@test/bar", active = true, role = "dock", anchor = "left"},
            },
        },
    } })
    h.advance(100)
    local tile = ui:find({ class = "live-tile" })
    tile:drag_by(420, 0)
    h.advance(50)
    local request = ui:calls("mesh.composition")[1]
    h.expect(request.args.action).equals("preview")
    h.expect(request.args.edits[1]).equals({
        op = "root", instance = "@test/bar#default", active = true, anchor = "right",
    })
    h.expect(ui:diagnostics()).count(0)
end)

test("the style preview appends a public part rule", function(h)
    local ui = h.mount({ services = {
        ["mesh.composition"] = {
            profile_id = "fixture", generation = "original", mode = "normal",
            previewing = false, can_undo = false, can_redo = false,
            slots = {}, palette = {}, roots = {},
        },
    } })
    local css = "@test/bar::part(frame) { opacity: .8; }"
    ui:find({ class = "part-rule" }):type(css)
    ui:find({ role = "button", name = "Preview CSS" }):click()
    local request = ui:calls("mesh.composition")[1]
    h.expect(request.status).equals("completed")
    h.expect(request.args.action).equals("preview")
    h.expect(request.args.edits[1]).equals({ op = "stylesheet", css = css, append = true })
end)
