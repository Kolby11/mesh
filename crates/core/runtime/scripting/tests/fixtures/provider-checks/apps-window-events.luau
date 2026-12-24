now, clients, active, reads, requests, lists = 0, {}, {}, 0, 0, 0
os = setmetatable({ time = function() return now end }, { __index = os })
files = {}
for i = 1, 150 do files["app" .. i] = "[Desktop Entry]\nName=App" .. i .. "\nExec=x\nIcon=/i" end
mesh.socket_stream = function() return { id = 1, program = "socket" } end
mesh.socket_request = function(_, name) requests += 1; return { success = true, response = name == "j/clients" and clients or active } end
mesh.read_file = function(path) reads += 1; local f = files[path:match("([%w%.]+)%.desktop$")]; return { success = f ~= nil, contents = f } end
mesh.launch_app = function() return { ok = true } end
on_exec = function(_, args)
    local s = args[2]
    if s:find("ls ", 1, true) then lists += 1; local n = {}; for id in pairs(files) do n[#n + 1] = id .. ".desktop" end; table.sort(n); return { success = true, stdout = table.concat(n, "\n") } end
    if s:find("SIGNATURE", 1, true) then return { success = true, stdout = "sig" } end
    return { success = true, stdout = "/share" }
end
function events(lines)
    if on_stream_batch then on_stream_batch({}, "socket", lines, 1) else for _, l in ipairs(lines) do on_stream_line({}, "socket", l, 1) end end
end
function has(id) for _, a in ipairs(state.installed) do if a.id == id then return a end end end
start({}); eq(#state.installed, 150)
clients = { { class = "app3", address = "0x1", focusHistoryID = 0 } }; active = { address = "0x1" }
requests = 0
local lines = {}; for i = 1, 20 do lines[i] = "activewindowv2>>0x" .. i end
events(lines)
eq(requests, 2); assert(has("app3").running and has("app3").focused); eq(lists, 1)
-- An application installed later opens a window whose class differs from its id.
files.newapp = "[Desktop Entry]\nName=New\nExec=x\nStartupWMClass=NewWin\nIcon=/i"
clients[2] = { class = "NewWin", address = "0x2", focusHistoryID = 1 }
events({ "openwindow>>0x2,1,NewWin,t" })
assert(has("newapp") and has("newapp").running, "a new application is indexed")
-- Installed but not opened: found by the periodic listing.
files.quiet = "[Desktop Entry]\nName=Quiet\nExec=x\nIcon=/i"; on_poll({}); assert(not has("quiet"))
now += 300; on_poll({}); assert(has("quiet"))
files.quiet = nil; now += 300; on_poll({}); assert(not has("quiet"))
-- A window with no desktop entry settles after one more listing.
clients[3] = { class = "game", address = "0x3", focusHistoryID = 2 }
events({ "openwindow>>0x3" }); local before, r = lists, reads
for _ = 1, 5 do events({ "activewindowv2>>0x3" }) end
eq(lists, before); eq(reads, r)
requests = 0; events({ "windowtitlev2>>0x3,x", "movewindowv2>>0x3" }); eq(requests, 0)
-- A title change repeats the focus event of the window that is already focused.
requests = 0; eq(on_stream_batch({}, "socket", { "windowtitlev2>>1,x", "activewindowv2>>1" }, 1), false); eq(requests, 0)
