-- Rules of a focus session: rounds of focus separated by short breaks, with a
-- long break after the last round. Every function takes a session and returns
-- a new one, so a view can keep it in a global and in storage. A running
-- session stores when its phase ends, so it stays right across a suspend, a
-- reload or a late timer.
--   phase    "focus", "short_break" or "long_break"
--   round    1..rounds, the focus round this phase belongs to
--   running
--   left     seconds left, while not running
--   ends_at  timestamp the phase ends, while running
-- `plan` holds minutes: { focus, short_break, long_break, rounds }.
local session = {}

local PHASES = { focus = true, short_break = true, long_break = true }

function session.total(plan, phase)
    return math.max(1, math.floor((tonumber(plan[phase]) or 1) * 60 + 0.5))
end

local function idle(plan, phase, round)
    return { phase = phase, round = round, running = false, left = session.total(plan, phase) }
end

function session.new(plan)
    return idle(plan, "focus", 1)
end

function session.left(state, now)
    if state.running then
        return math.max(0, state.ends_at - now)
    end
    return state.left
end

function session.start(state, now)
    if state.running then
        return state
    end
    return { phase = state.phase, round = state.round, running = true, ends_at = now + state.left }
end

function session.pause(state, now)
    if not state.running then
        return state
    end
    return { phase = state.phase, round = state.round, running = false, left = session.left(state, now) }
end

-- The phase after this one, not started.
function session.next(state, plan)
    local rounds = math.max(1, math.floor(tonumber(plan.rounds) or 1))
    if state.phase == "focus" then
        return idle(plan, state.round >= rounds and "long_break" or "short_break", state.round)
    elseif state.phase == "short_break" then
        return idle(plan, "focus", state.round + 1)
    end
    return idle(plan, "focus", 1)
end

function session.finished(state, now)
    return state.running and state.ends_at <= now
end

-- Whether nothing has happened yet: the first phase, whole and stopped.
function session.pristine(state, plan)
    return not state.running
        and state.phase == "focus"
        and state.round == 1
        and state.left >= session.total(plan, "focus")
end

-- A session read back from storage, or a new one when the value is not usable.
-- A phase that ended while nothing was watching counts as done.
function session.restore(value, plan, now)
    if type(value) ~= "table" or not PHASES[value.phase] then
        return session.new(plan)
    end
    local total = session.total(plan, value.phase)
    local round = math.max(1, math.floor(tonumber(value.round) or 1))
    local ends_at = tonumber(value.ends_at)
    if value.running == true and ends_at then
        local state = { phase = value.phase, round = round, running = true, ends_at = math.min(ends_at, now + total) }
        return session.finished(state, now) and session.next(state, plan) or state
    end
    local left = math.clamp(math.floor(tonumber(value.left) or total), 1, total)
    return { phase = value.phase, round = round, running = false, left = left }
end

return session
