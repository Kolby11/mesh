timers, requests, dispatches, reply_ok = {}, {}, {}, "ok"
task = { delay = function(ms, fn) timers[#timers + 1] = { ms = ms, fn = fn } end }
function fire(ms) local due = timers; timers = {}; for _, t in due do if t.ms == ms then t.fn() else timers[#timers + 1] = t end end end
function client(address, class, title, workspace, history) return { address = address, class = class, title = title, workspace = { id = workspace }, focusHistoryID = history, mapped = true } end
clients = { client("0xb", "kitty", "logs", 2, 1), client("0xa", "kitty", "~/src", 1, 0), client("0xc", "firefox", "MESH", -98, -1) }
active = { address = "0xa", class = "kitty", title = "~/src" }
mesh.wayland_subscribe = function() return nil end
mesh.socket_stream = function() return { program = "socket" } end
mesh.socket_request = function(path, request)
    assert(path:find("/.socket.sock", 1, true), path)
    requests[request] = (requests[request] or 0) + 1
    if request == "j/clients" then if on_clients then on_clients() end; return { success = clients ~= nil, response = clients, error = "" } end
    if request == "j/activewindow" then return { success = true, response = active } end
    if request == "j/activeworkspace" then return { success = true, response = { id = 1 } } end
    if request == "j/workspaces" then return { success = true, response = { { id = 1, name = "1", windows = 1 } } } end
    dispatches[#dispatches + 1] = request
    return { success = true, response = request:find("focuswindow", 1, true) and legacy or reply_ok, error = "" }
end
on_exec = function(_, args) return { success = true, stdout = args[2]:find("SIGNATURE", 1, true) and "sig" or "/run", stderr = "" } end
me = { WorkspaceChanged = { fire = noop }, WindowChanged = { fire = noop } }
function events(...) for _, line in { ... } do on_stream_line(me, "socket", line) end end
function ids() local out = {}; for i, w in state.windows do out[i] = w.id; eq(w.focus_order, i - 1, "dense focus order") end; return table.concat(out, " ") end
start(me); execs = {}
eq(ids(), "0xa 0xb 0xc", "most recently focused first, never focused last")
eq(state.windows[1].focused, true); eq(state.windows[2].focused, false)
eq(state.windows[2].workspace, 2); eq(state.windows[2].app, "kitty"); eq(state.windows[3].title, "MESH")
-- A burst of events is one query.
requests = {}
clients = { client("0xb", "kitty", "logs", 2, 0), client("0xa", "kitty", "~/src", 1, 1), client("0xd", "mpv", "film", 1, 2) }
events("openwindow>>d,1,mpv,film", "closewindow>>c", "activewindowv2>>b", "movewindowv2>>d,1,1")
eq(requests["j/clients"], nil); eq(#timers, 1); fire(50)
eq(requests["j/clients"], 1); eq(ids(), "0xb 0xa 0xd"); eq(state.windows[1].focused, true)
-- An unchanged list keeps the published table, across other state changes too.
local published = state.windows
events("movewindowv2>>d,1,1"); fire(50); eq(state.windows, published)
events("workspacev2>>2,2"); eq(state.windows, published)
-- Hyprland repeats activewindowv2 with every title change of the focused window.
requests = {}
for i = 1, 40 do events("windowtitlev2>>b,build " .. i .. ", ok", "activewindowv2>>b") end
eq(#timers, 1, "one title timer"); eq(state.windows, published, "titles wait")
fire(500); eq(state.windows[1].title, "build 40, ok"); eq(requests["j/clients"], nil, "titles need no query"); eq(requests["j/activewindow"], nil); eq(#timers, 0)
-- The active window's title waits for the same timer; a focus change does not.
events("activewindow>>kitty,old")
for i = 1, 5 do events("windowtitlev2>>b,step " .. i, "activewindow>>kitty,step " .. i, "activewindowv2>>b") end
eq(state.active_window.title, "old"); eq(#timers, 1); fire(500); eq(state.active_window.title, "step 5"); eq(state.windows[1].title, "step 5")
events("windowtitlev2>>b,late", "activewindow>>kitty,late", "activewindowv2>>b", "activewindow>>firefox,MESH")
eq(state.active_window.title, "MESH", "focus is immediate"); fire(500); eq(state.active_window.title, "MESH")
events("windowtitlev2>>b,step 5"); fire(500)
-- A title that arrives while a query runs is newer than its reply.
on_clients = function() on_clients = nil; events("windowtitlev2>>b,newest") end
events("openwindow>>e,1,x,y"); fire(50); eq(state.windows[1].title, "logs"); fire(500); eq(state.windows[1].title, "newest")
-- Focus: known IDs only, over the request socket, with the older syntax as a fallback.
for _, bad in { "0xf", "", '0xb" }) os.exit(', "address:0xb", 11 } do payload_value = { id = bad }; eq(on_command_focus_window(me).ok, false, "rejects " .. tostring(bad)) end
payload_value = {}; eq(on_command_focus_window(me).ok, false); eq(#dispatches, 0)
payload_value = { id = "0xa" }; eq(on_command_focus_window(me).ok, true); eq(#dispatches, 1)
eq(dispatches[1], '/dispatch hl.dsp.focus({ window = "address:0xa" })')
reply_ok, legacy = "Invalid dispatcher", "ok"
eq(on_command_focus_window(me).ok, true); eq(dispatches[3], "/dispatch focuswindow address:0xa")
legacy = "No such window found"; local failed = on_command_focus_window(me); eq(failed.ok, false); eq(failed.error, "No such window found")
-- Minimizing parks a window on a special workspace; focusing brings it back.
reply_ok, dispatches = "ok", {}
payload_value = { id = "0xf" }; eq(on_command_minimize_window(me).ok, false); eq(on_command_close_window(me).ok, false); eq(#dispatches, 0)
payload_value = { id = "0xa" }; eq(state.windows[2].minimized, false); eq(on_command_minimize_window(me).ok, true)
eq(dispatches[1], '/dispatch hl.dsp.window.move({ workspace = "special:minimized", follow = false, window = "address:0xa" })')
local before = clients
clients = { client("0xb", "kitty", "logs", 2, 0), client("0xa", "kitty", "~/src", -97, 1), client("0xd", "mpv", "film", 1, 2) }
clients[2].workspace.name = "special:minimized"
events("movewindowv2>>a,-97,special:minimized"); fire(50); eq(state.windows[2].minimized, true); dispatches = {}
eq(on_command_minimize_window(me).ok, true); eq(#dispatches, 0, "already minimized")
eq(on_command_focus_window(me).ok, true); eq(#dispatches, 2)
eq(dispatches[1], '/dispatch hl.dsp.window.move({ workspace = "' .. state.active_workspace .. '", follow = false, window = "address:0xa" })')
eq(dispatches[2], '/dispatch hl.dsp.focus({ window = "address:0xa" })')
dispatches = {}; eq(on_command_close_window(me).ok, true); eq(dispatches[1], '/dispatch hl.dsp.window.close({ window = "address:0xa" })')
clients = before; events("movewindowv2>>a,1,1"); fire(50); eq(state.windows[2].minimized, false)
-- A failed query keeps the list; no windows is an empty list, not nil.
local saved = clients; clients = nil; on_poll(me); eq(ids(), "0xb 0xa 0xd")
clients, active = {}, {}; on_poll(me); eq(#state.windows, 0)
clients = saved; on_poll(me); eq(#state.windows, 3)
-- Without the request socket the list is unknown rather than stale.
on_stream_closed(me, "socket", false); eq(state.windows, nil); eq(state.available, true)
events("openwindow>>e,1,x,y"); eq(#timers, 0)
eq(on_command_focus_window(me).ok, false)
eq(#execs, 0, "no process is spawned")
