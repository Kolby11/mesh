local test = require("mesh.test")

local function open(h, state)
    local ui = h.mount({ services = { ["mesh.automation"] = state }, width = 1200, output = { width = 1320, height = 900 } })
    h.advance(200)
    ui:find({ role = "tab", name = "Privacy & Security" }):click()
    h.advance(300)
    return ui
end

local function button(ui, label)
    for _, el in ui:all({ role = "button" }) do
        if el.attrs["aria-label"] == label then return el end
    end
    return nil
end

test("programs with access are listed and can be removed", function(h)
    local ui = open(h, { available = true, requests = {}, clients = {
        { name = "claude-code", scopes = { "automation.read", "automation.act" }, can_act = true, granted_at = 1, connected = true },
    } })
    h.expect(ui:text()).contains("claude-code")
    h.expect(ui:text()).contains("Can read and control the shell · connected now")
    button(ui, "Allow reading only Control by claude-code"):click()
    button(ui, "Remove access claude-code"):click()
    h.advance(100)
    local calls = ui:calls("mesh.automation")
    h.expect(calls[1].method).equals("make_read_only")
    h.expect(calls[2].method).equals("revoke")
    h.expect(calls[2].args).equals({ client = "claude-code" })
end)

test("without a program the page says so", function(h)
    local ui = open(h, { available = true, requests = {}, clients = {} })
    h.expect(ui:text()).contains("No program has access")
    h.expect(ui:diagnostics()).count(0)
end)
