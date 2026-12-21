local test = require("mesh.test")

test("the Quick Settings caffeine toggle asks the idle service and shows the optimistic state", function(h)
    local ui = h.mount({
        services = { ["mesh.idle"] = { available = true, inhibited = false } },
    })
    h.expect(ui:query({ class = "language" })).missing()
    h.expect(ui:query({ class = "caffeine" })).missing()
    h.advance(1000)
    ui:find({ ref = "glassControls" }):tap()
    h.advance(300)
    local pill = ui:find({ class = "caffeine" })
    h.expect(pill.attrs["aria-pressed"]).equals("false")
    pill:click()
    local calls = ui:calls("mesh.idle")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_inhibited")
    h.expect(calls[1].args.enabled).equals(true)
    -- stateBinding { field = inhibited, fromArg = enabled } applied by the stand-in
    h.expect(ui:find({ class = "caffeine" }).attrs["aria-pressed"]).equals("true")
    ui:find({ class = "caffeine" }):click()
    h.expect(ui:calls("mesh.idle")).count(2)
    h.expect(ui:find({ class = "caffeine" }).attrs["aria-pressed"]).equals("false")
end)
