local test = require("mesh.test")

test("ledger-workspace flips page and tabs when anchored on the right edge", function(h)
    local left_ui = h.mount({
        output = { width = 1920, height = 1080 },
    })
    h.expect(left_ui:diagnostics()).count(0)
    local left_page = left_ui:find({ class = "ledger-title" }).rect
    local left_tabs = left_ui:find({ class = "ledger-tabs" }).rect
    local left_tab = left_ui:all({ class = "ledger-tab" })[1].rect
    h.expect(left_page.x < left_tabs.x).equals(true)
    h.expect(math.abs(left_tab.x - left_tabs.x)).below(1)

    local right_ui = h.mount({
        settings = {
            ["@mesh/ledger-workspace#test"] = { surface = { anchor = "right" } },
        },
        output = { width = 1920, height = 1080 },
    })
    h.expect(right_ui:diagnostics()).count(0)
    local right_page = right_ui:find({ class = "ledger-title" }).rect
    local right_tabs = right_ui:find({ class = "ledger-tabs" }).rect
    local right_tab = right_ui:all({ class = "ledger-tab" })[1].rect
    h.expect(right_tabs.x < right_page.x).equals(true)
    h.expect(math.abs((right_tab.x + right_tab.width) - (right_tabs.x + right_tabs.width))).below(1)
end)
