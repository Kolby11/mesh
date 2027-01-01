local test = require("mesh.test")
local pace = require("@widgets/load-runner/pace")

local SYSTEM = "mesh.system"

test("pace follows load and holds near an edge", function(h)
    h.expect(pace.of(0)).equals("rest")
    h.expect(pace.of(10)).equals("walk")
    h.expect(pace.of(35)).equals("run")
    h.expect(pace.of(100)).equals("sprint")
    h.expect(pace.of(32, "run")).equals("run")
    h.expect(pace.of(32, "walk")).equals("walk")
    h.expect(pace.of(30, "run")).equals("walk")
    h.expect(pace.of(2, "sprint")).equals("rest")
    h.expect(pace.of(nil, "sprint")).equals("rest")
    h.expect(pace.of(0 / 0)).equals("rest")
end)

test("the figure sleeps without a reading and speeds up with load", function(h)
    local ui = h.mount({ services = { [SYSTEM] = { available = false } }, props = { show_percent = true } })
    ui:find({ class = "runner-rest" })
    for load, gait in { [20] = "runner-walk", [50] = "runner-run", [90] = "runner-sprint" } do
        h.service(SYSTEM, { available = true, cpu = load })
        h.advance(20)
        ui:find({ class = gait })
        h.expect(ui:find({ class = "runner-percent" }).text).equals(tostring(load) .. "%")
    end
end)
