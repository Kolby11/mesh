local test = require("mesh.test")

local NOTIFICATIONS, SOUNDS = "mesh.notifications", "mesh.sounds"

local function setup(dnd)
    return {
        props = { focus = 2, short_break = 1, long_break = 3, rounds = 2 },
        services = {
            [NOTIFICATIONS] = { available = true, dnd = dnd == true },
            [SOUNDS] = { available = true, cues = { "alarm-clock-elapsed" } },
        },
    }
end

local function toggle(ui, name)
    ui:find({ role = "button", name = name }):click()
end

local function open_panel(h, ui)
    ui:find({ class = "focus-trigger" }):tap()
    h.advance(400)
end

test("counts down, mutes notifications and rings at the end of a phase", function(h)
    local ui = h.mount(setup())
    open_panel(h, ui)
    h.expect(ui:find({ class = "focus-time" }).text).equals("2:00")
    toggle(ui, "Start")
    local calls = ui:calls(NOTIFICATIONS)
    h.expect(calls).count(1)
    h.expect(calls[1].args.enabled).equals(true)
    h.advance(30000)
    h.expect(ui:find({ class = "focus-time" }).text).equals("1:30")

    h.advance(91000)
    h.expect(ui:find({ class = "focus-phase" }).text).equals("Short break")
    h.expect(ui:find({ class = "focus-time" }).text).equals("1:00")
    h.expect(ui:calls(SOUNDS)).count(1)
    calls = ui:calls(NOTIFICATIONS)
    h.expect(calls).count(2)
    h.expect(calls[2].args.enabled).equals(false)
    h.expect(ui:diagnostics()).count(0)
end)

test("a mute the user made stays on", function(h)
    local ui = h.mount(setup(true))
    open_panel(h, ui)
    toggle(ui, "Start")
    toggle(ui, "Pause")
    h.expect(ui:calls(NOTIFICATIONS)).count(0)
end)

test("pausing keeps the time left", function(h)
    local ui = h.mount(setup())
    open_panel(h, ui)
    toggle(ui, "Start")
    h.advance(20000)
    toggle(ui, "Pause")
    h.advance(60000)
    h.expect(ui:find({ class = "focus-time" }).text).equals("1:40")
end)

test("the last round leads to the long break, then back to round one", function(h)
    local ui = h.mount(setup())
    open_panel(h, ui)
    local phases = { "Short break", "Focus", "Long break", "Focus" }
    for _, phase in phases do
        toggle(ui, "Skip to the next phase")
        h.expect(ui:find({ class = "focus-phase" }).text).equals(phase)
    end
    h.expect(ui:find({ role = "image", name = "Round 1 of 2" }).name).equals("Round 1 of 2")
end)

test("session rules survive a missed end and unusable storage", function(h)
    local session = require("@widgets/focus-timer/session")
    local plan = { focus = 25, short_break = 5, long_break = 15, rounds = 4 }
    local running = session.start(session.new(plan), 1000)
    h.expect(session.left(session.restore(running, plan, 1600), 1600)).equals(900)
    local late = session.restore(running, plan, 9000)
    h.expect(late.phase).equals("short_break")
    h.expect(late.running).equals(false)
    h.expect(session.pristine(session.restore("junk", plan, 0), plan)).equals(true)
end)
