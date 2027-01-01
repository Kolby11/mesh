-- Idle timers through a hypridle instance that MESH owns, and caffeine.
--
-- The timers only run while "managed" is on. A user who already runs their
-- own hypridle must turn one of the two off, or both react to idleness.
--
-- Keep the request local to this compositor session. A durable setting
-- would also suppress the normal idle policy on a fresh login.

state = {
    available = true,
    inhibit_available = false,
    managed = false,
    running = false,
    dim_after_min = 0,
    blank_after_min = 0,
    lock_after_min = 0,
    suspend_after_min = 0,
    lock_on_suspend = true,
    inhibited = false,
}

local APPLY_MS = 50
local RESTART_MS = 5000
local MAX_RESTART_MS = 300000
-- hypridle that ran this long before exiting restarts promptly again.
local STEADY_SECONDS = 60
-- systemd-inhibit that fails this soon was refused the lock, not interrupted.
local REFUSED_SECONDS = 2
-- What `sh` exits with when the command it should exec does not exist.
local NOT_FOUND = 127
local INHIBIT_ARGS = { "--what=idle", "--who=MESH", "--why=Caffeine", "--mode=block", "sleep", "infinity" }
local function config_path()
    return (type(mesh.paths) == "table" and mesh.paths.runtime or "/tmp") .. "/mesh-hypridle.conf"
end
local source = nil
local can_manage = false
local native = false
local inhibitor = nil
local desired_config = nil
local restart_ms = RESTART_MS
local launched_at = 0
local inhibited_at = 0

local function log_warn(message)
    mesh.log.warn("[hypridle-idle] " .. message)
end

local function clamp_minutes(value)
    return math.max(0, math.min(600, math.floor(tonumber(value) or 0)))
end

local function build_config()
    local parts = {
        "general {\n    lock_cmd = pidof hyprlock || hyprlock\n"
            .. (state.lock_on_suspend and "    before_sleep_cmd = loginctl lock-session\n" or "")
            .. "}\n",
    }
    local function listener(minutes, on_timeout, on_resume)
        if minutes <= 0 then return end
        local body = string.format("listener {\n    timeout = %d\n    on-timeout = %s\n", minutes * 60, on_timeout)
        if on_resume then body = body .. "    on-resume = " .. on_resume .. "\n" end
        parts[#parts + 1] = body .. "}\n"
    end
    listener(state.dim_after_min, "brightnessctl -s set 20%", "brightnessctl -r")
    listener(state.lock_after_min, "loginctl lock-session")
    listener(state.blank_after_min, "hyprctl dispatch 'hl.dsp.dpms({ action = \"disable\" })'", "hyprctl dispatch 'hl.dsp.dpms({ action = \"enable\" })'")
    listener(state.suspend_after_min, "systemctl suspend")
    return table.concat(parts, "\n")
end

local function schedule_apply()
    if source ~= nil then
        mesh.close_stream(source)
        source = nil
    end
    state.running = false
    state.available = can_manage
    restart_ms = RESTART_MS
    desired_config = state.managed and build_config() or nil
    mesh.service.set_poll_interval(state.managed and APPLY_MS or 0)
end

local function persist(self)
    local s = self.storage
    s.managed = state.managed
    s.dim_after_min = state.dim_after_min
    s.blank_after_min = state.blank_after_min
    s.lock_after_min = state.lock_after_min
    s.suspend_after_min = state.suspend_after_min
    s.lock_on_suspend = state.lock_on_suspend
end

function start(self)
    native = mesh.wayland_can_inhibit_idle and mesh.wayland_can_inhibit_idle() or false
    state.inhibit_available = native or mesh.service.can_exec("systemd-inhibit", INHIBIT_ARGS)
    state.inhibited = native and mesh.wayland_resume_idle_inhibition() or false
    local can_write = mesh.service.has_capability("fs.write")
        or mesh.service.has_capability("fs.write:/run/user/*/mesh-hypridle.conf")
        or mesh.service.has_capability("fs.write:/tmp/**/mesh-hypridle.conf")
    can_manage = can_write and mesh.service.can_exec("hypridle", { "-c", config_path() })
    local saved = self.storage
    state.managed = can_manage and saved.managed == true
    if saved.managed and not can_manage then log_warn("managed idle needs permission to configure and run hypridle") end
    state.dim_after_min = clamp_minutes(saved.dim_after_min)
    state.blank_after_min = clamp_minutes(saved.blank_after_min)
    state.lock_after_min = clamp_minutes(saved.lock_after_min)
    state.suspend_after_min = clamp_minutes(saved.suspend_after_min)
    if saved.lock_on_suspend ~= nil then state.lock_on_suspend = saved.lock_on_suspend == true end
    schedule_apply()
end

function on_poll(self)
    local config = desired_config
    if not config then return end
    if source then
        state.available = true
        return
    end
    -- The host serializes polls. A settings command may still run while the
    -- config write is suspended, so launch only if the written config is current.
    local path = config_path()
    local wrote = mesh.write_file(path, config)
    if config ~= desired_config then return end
    mesh.service.set_poll_interval(restart_ms)
    if not wrote.success then
        log_warn("could not write the hypridle config: " .. (wrote.error or "unknown error"))
        return
    end
    source = mesh.exec_stream("hypridle", { "-c", path }) or nil
    launched_at = os.time()
    state.running = source ~= nil
end

local function set_inhibited(enabled)
    if enabled == state.inhibited then return true end
    if native then
        local accepted = mesh.wayland_inhibit_idle(enabled)
        state.inhibit_available = accepted
        state.inhibited = accepted and enabled
        if not accepted then log_warn("Wayland idle inhibition unavailable") end
        return accepted
    end
    if enabled and not inhibitor then
        if not mesh.service.can_exec("systemd-inhibit", INHIBIT_ARGS) then
            state.inhibit_available = false
            return false
        end
        inhibitor = mesh.exec_stream("systemd-inhibit", INHIBIT_ARGS) or nil
        inhibited_at = os.time()
        state.inhibit_available = inhibitor ~= nil
        if not inhibitor then
            log_warn("could not start systemd-inhibit")
        end
    elseif not enabled and inhibitor then
        mesh.close_stream(inhibitor)
        inhibitor = nil
    end
    state.inhibited = inhibitor ~= nil
    return state.inhibited == enabled
end

function on_stream_event(self, event)
    if inhibitor and event.stream.id == inhibitor.id then
        if event.type == "failed" then
            log_warn("caffeine could not hold idle off: " .. tostring(event.error))
            mesh.close_stream(inhibitor)
        end
        if event.type == "failed" or event.type == "exited" then
            inhibitor = nil
            state.inhibited = false
            if event.code ~= 0 and os.time() - inhibited_at < REFUSED_SECONDS then
                log_warn("systemd-inhibit could not take the idle lock")
                state.inhibit_available = false
            end
        end
        return
    end
    if event.type == "exited" and source and event.stream.id == source.id then
        source = nil
        state.running = false
        if event.code == NOT_FOUND then
            if state.available then log_warn("hypridle is not installed") end
            state.available = false
            restart_ms = MAX_RESTART_MS
        elseif os.time() - launched_at >= STEADY_SECONDS then
            restart_ms = RESTART_MS
        end
        mesh.service.set_poll_interval(state.managed and restart_ms or 0)
        restart_ms = math.min(restart_ms * 2, MAX_RESTART_MS)
    end
end

local function changed(self)
    persist(self)
    schedule_apply()
    return { ok = true }
end

function on_command_set_managed(self)
    local enabled = mesh.service.payload().enabled == true
    if enabled and not can_manage then
        return { ok = false, error = "Missing permission to configure and run hypridle" }
    end
    state.managed = enabled
    return changed(self)
end

function on_command_set_timeout(self)
    local payload = mesh.service.payload()
    local key = ({ dim = "dim_after_min", blank = "blank_after_min", lock = "lock_after_min", suspend = "suspend_after_min" })[tostring(payload.kind)]
    if not key then return { ok = false, error = "unknown timer" } end
    state[key] = clamp_minutes(payload.minutes)
    return changed(self)
end

function on_command_set_lock_on_suspend(self)
    state.lock_on_suspend = mesh.service.payload().enabled == true
    return changed(self)
end

function on_command_set_inhibited(self)
    if set_inhibited(mesh.service.payload().enabled == true) then
        return { ok = true }
    end
    return { ok = false, error = "Idle inhibition is unavailable" }
end
