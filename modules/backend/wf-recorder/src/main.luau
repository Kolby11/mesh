-- wf-recorder screen recording provider.
--
-- A recording is a wf-recorder exec stream; SIGINT makes it finalize the file.
-- wf-recorder cannot pause, so a pause ends the running part and resuming
-- starts another; the parts are joined without re-encoding when the recording
-- stops. The stream closing is the single place a part ends. A slow poll
-- notices a recorder started outside MESH, which can only be stopped.

local POLL_MS = 30000

local ALLOCATE = [=[d="${XDG_VIDEOS_DIR:-$HOME/Videos}/Recordings"; mkdir -p -- "$d" && out=$(mktemp -d -- "$d/recording-XXXXXXXX") && printf '%s/recording.mp4' "$out"]=]
local LIST = [=[d="${XDG_VIDEOS_DIR:-$HOME/Videos}/Recordings"; [ -d "$d" ] || exit 0; find "$d" -mindepth 2 -maxdepth 2 -type f -name recording.mp4 -size +0 -printf '%T@\t%s\t%p\n' | sort -rn | head -n 12]=]
local JOIN = [=[set -eu; cd -- "$1"; for f in recording.mp4 part-???.mp4; do printf "file '%s'\n" "$f"; done > parts.txt; ffmpeg -nostdin -v error -f concat -safe 0 -i parts.txt -c copy -y joined.mp4; mv -f -- joined.mp4 recording.mp4; rm -f -- part-???.mp4 parts.txt]=]
local FOLDER = [=[d="${XDG_VIDEOS_DIR:-$HOME/Videos}/Recordings"; mkdir -p -- "$d" && printf '%s' "$d"]=]
local OPEN = [=[command -v setsid >/dev/null 2>&1 && exec setsid -f xdg-open "$1" </dev/null >/dev/null 2>&1; xdg-open "$1" </dev/null >/dev/null 2>&1 &]=]

state = {
    available = true, recording = false, paused = false, elapsed = 0,
    microphone = false, recordings = {}, started_at = 0, output = "",
}

local source = nil
local external_watch = nil
local scan = 0
local parts = 0
-- What the running part's end means: a pause, or the end of the recording.
local pausing = false
local last_output = ""

local function update(changes)
    local next_state = table.clone(state)
    for key, value in changes do next_state[key] = value end
    state = next_state
end

local function script(body, ...)
    return mesh.exec("sh", { "-c", body, "sh", ... })
end

local function read_recordings()
    local result = script(LIST)
    local found = {}
    for line in (result.success and result.stdout or ""):gmatch("[^\n]+") do
        local saved_at, bytes, path = line:match("^(%d+)[^\t]*\t(%d+)\t(.+)$")
        if path then
            table.insert(found, { path = path, saved_at = tonumber(saved_at), bytes = tonumber(bytes) })
        end
    end
    return found
end

local function observe_external()
    if source or parts > 0 then return end
    scan += 1
    local current = scan
    local ok, snapshot = pcall(mesh.processes, "wf-recorder")
    local pid = ok and snapshot and snapshot.pids[1] or nil
    local running = pid ~= nil
    if not ok or not snapshot or (not running and snapshot.truncated) then
        running = mesh.exec("pgrep", { "-x", "wf-recorder" }).success
    end
    -- Commands or a newer exit callback may have won while discovery yielded.
    if current ~= scan or source or parts > 0 then return end
    if external_watch and external_watch.pid ~= pid then
        mesh.close_stream(external_watch.handle)
        external_watch = nil
    end
    if pid and not external_watch then
        local watched, handle = pcall(mesh.watch_process, "wf-recorder", pid)
        if watched and handle then external_watch = { pid = pid, handle = handle } end
    end
    if running ~= state.recording then
        update({ recording = running, started_at = running and os.time() or 0 })
    end
end

local function interrupt()
    if source then
        local ok = mesh.signal_stream(source, "INT")
        return { ok = ok, error = ok and "" or "could not signal wf-recorder" }
    end
    local result = mesh.exec("pkill", { "-INT", "-x", "wf-recorder" })
    return { ok = result.success, error = result.stderr }
end

local function record(path)
    local args = state.microphone and { "-a", "-f", path } or { "-f", path }
    source = mesh.exec_stream("wf-recorder", args) or nil
    if source then
        scan += 1
        parts += 1
    end
    return source ~= nil
end

local function finish(self, success)
    local path = state.output
    if parts > 1 then
        local joined = script(JOIN, (path:gsub("/[^/]+$", "")))
        if not joined.success then
            mesh.log.warn("[wf-recorder] joining the parts failed, they stay next to " .. path .. ": " .. (joined.stderr or ""))
        end
    end
    parts = 0
    if success then last_output = path end
    update({
        recording = false, paused = false, elapsed = 0, started_at = 0,
        output = last_output, recordings = read_recordings(),
    })
    if success then self.RecordingSaved:fire({ path = path }) end
end

function start(self)
    mesh.service.set_poll_interval(POLL_MS)
    observe_external()
    update({ recordings = read_recordings() })
end

function on_poll(self)
    observe_external()
end

function on_stream_event(self, event)
    if external_watch and event.stream.id == external_watch.handle.id then
        if event.type == "exited" then
            external_watch = nil
            if event.success then observe_external() end
        end
        return
    end
    if event.type ~= "exited" or not source or event.stream.id ~= source.id then
        return
    end
    source = nil
    if pausing and event.success then
        pausing = false
        update({ paused = true, elapsed = math.max(0, os.time() - state.started_at) })
        return
    end
    pausing = false
    -- A later part that fails must not lose the ones already written.
    finish(self, event.success or parts > 1)
end

function on_command_toggle(self)
    if state.paused then
        finish(self, true)
        return { ok = true, error = "" }
    end
    if state.recording then
        pausing = false
        return interrupt()
    end
    local allocated = script(ALLOCATE)
    local path = allocated.success and allocated.stdout or ""
    if path == "" then
        return { ok = false, error = "could not allocate recording output" }
    end
    if not record(path) then
        return { ok = false, error = "wf-recorder failed to start" }
    end
    update({ recording = true, started_at = os.time(), output = path })
    return { ok = true, error = "" }
end

function on_command_pause(self)
    if state.paused then
        if not record((state.output:gsub("[^/]+$", string.format("part-%03d.mp4", parts + 1)))) then
            return { ok = false, error = "wf-recorder failed to start" }
        end
        update({ paused = false, elapsed = 0, started_at = os.time() - state.elapsed })
        return { ok = true, error = "" }
    end
    if not source then
        return { ok = false, error = "no recording to pause" }
    end
    pausing = true
    return interrupt()
end

function on_command_set_microphone(self)
    update({ microphone = mesh.service.payload().enabled == true })
    return { ok = true, error = "" }
end

function on_command_open_folder(self)
    local folder = script(FOLDER)
    if not folder.success then return { ok = false, error = folder.stderr } end
    local result = script(OPEN, folder.stdout)
    return { ok = result.success, error = result.stderr }
end

function on_command_open_recording(self)
    local path = mesh.service.payload().path
    for _, recording in state.recordings do
        if recording.path == path then
            local result = script(OPEN, path)
            return { ok = result.success, error = result.stderr }
        end
    end
    return { ok = false, error = "unknown recording" }
end
