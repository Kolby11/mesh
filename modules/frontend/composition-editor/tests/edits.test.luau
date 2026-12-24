local test = require("mesh.test")
local edits = require("@mesh/composition-editor/edits")

local function nodes(...)
    local list = {}
    for index, id in { ... } do list[index] = { id = id, use = "@mesh/" .. id, props = {} } end
    return list
end

test("rows mark the ends of a region and the regions a component can move to", function(h)
    local rows = edits.rows({
        { root_instance = "bar", name = "start", contract = "item", nodes = nodes("clock", "dock") },
        { root_instance = "bar", name = "end", contract = "item", nodes = {} },
        { root_instance = "bar", name = "extra", contract = "other", nodes = nodes("solo") },
    })
    h.expect(rows[1].key).equals("bar/start")
    h.expect({ rows[1].nodes[1].first, rows[1].nodes[1].last }).equals({ true, false })
    h.expect({ rows[1].nodes[2].first, rows[1].nodes[2].last }).equals({ false, true })
    h.expect(rows[1].has_targets).equals(true)
    h.expect(rows[3].has_targets).equals(false)
end)

test("an edit can be undone and redone", function(h)
    local history = edits.record(edits.EMPTY, "bar/start", nodes("clock", "dock"))
    local undone, target = edits.step(history, "undo", "bar/start", nodes("dock"))
    h.expect(target[1].id).equals("clock")
    local undo, redo = edits.counts(undone)
    h.expect({ undo["bar/start"], redo["bar/start"] }).equals({ 0, 1 })
    local _, again = edits.step(undone, "redo", "bar/start", target)
    h.expect(again[1].id).equals("dock")
    h.expect(edits.step(undone, "undo", "bar/start", target)).equals(nil)
end)

test("the history from before a refused edit is unchanged", function(h)
    local before = edits.record(edits.EMPTY, "bar/start", nodes("clock"))
    edits.record(before, "bar/start", nodes("dock"))
    edits.step(before, "undo", "bar/start", nodes("dock"))
    local undo, redo = edits.counts(before)
    h.expect({ undo["bar/start"], redo["bar/start"] }).equals({ 1, 0 })
    h.expect(edits.counts(edits.EMPTY)).equals({})
end)

test("a refusal keeps the shell's reason", function(h)
    h.expect(edits.refusal({ status = "failed", result = { ok = false, error = "stale generation" } })).equals("stale generation")
    h.expect(edits.refusal({ status = "applied", result = { ok = true } })).equals(nil)
    h.expect(edits.refusal(nil)).equals("the shell refused the edit")
end)

test("a property that is off shows its value", function(h)
    h.expect(edits.display_value(false)).equals("false")
    h.expect(edits.display_value(nil)).equals("")
end)
