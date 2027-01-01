-- Hyprland keybind provider.
--
-- Reads the Lua config, not the compositor: `hyprctl binds` has no section
-- titles. A `--##! Name` comment starts a section; an `hl.bind(...)` or
-- `replace_bind(...)` call (it may span lines) becomes a row when its options carry a `description`.
-- Undescribed binds are left out, as they are in a cheatsheet. The files are
-- read in the order Hyprland loads them, so an `hl.unbind(...)` or
-- `replace_bind(...)` drops the rows an earlier bind of its chord added.

local HOME_SCRIPT = "printf '%s' \"$HOME\""
local FILES = { "/.config/hypr/hyprland/keybinds.lua", "/.config/hypr/custom/keybinds.lua", "/.config/hypr/mesh/generated.lua" }
-- Edits arrive as inotify wakeups. The poll only re-arms watches that could
-- not be placed (a file that did not exist yet) or whose inode was replaced.
local SAFETY_POLL_MS = 60000

local paths = nil
local watches = {}

state = { available = false, sections = {} }

local function depth(text)
    local bare = text:gsub("\"[^\"]*\"", "\"\"")
    local _, opens = bare:gsub("%(", "")
    local _, closes = bare:gsub("%)", "")
    return opens - closes
end

-- "SUPER + SHIFT + Slash" -> { "Super", "Shift" }, "Slash"
local function chord(text)
    local parts = {}
    for part in text:gmatch("[^+]+") do
        part = part:match("^%s*(.-)%s*$")
        if part ~= "" then
            parts[#parts + 1] = part
        end
    end
    local key = table.remove(parts) or ""
    local mods = {}
    for _, mod in parts do
        mods[#mods + 1] = mod:sub(1, 1):upper() .. mod:sub(2):lower()
    end
    return mods, key
end

-- One spelling per chord: Hyprland ignores case and the order of modifiers.
local function chord_id(text)
    local mods, key = chord(text)
    for index, mod in mods do
        mods[index] = mod == "Control" and "Ctrl" or mod
    end
    table.sort(mods)
    mods[#mods + 1] = key:lower()
    return table.concat(mods, "+")
end

local function parse(source)
    local sections, by_name = {}, {}
    local chords = {}
    local current = "Uncategorised"
    local pending, open = nil, 0

    local function drop(id)
        for _, row in chords[id] or {} do
            table.remove(row.section.binds, table.find(row.section.binds, row.bind))
        end
        chords[id] = nil
    end

    local function add(call)
        local name, keys = call:match("^([%w_%.]*bind)%(%s*\"([^\"]*)\"")
        if not keys then
            return
        end
        local id = chord_id(keys)
        if name == "replace_bind" or name:match("unbind$") then
            drop(id)
        end
        local comment = call:match("description%s*=%s*\"([^\"]*)\"")
        if not comment then
            return
        end
        local prefix = current .. ": "
        if comment:sub(1, #prefix) == prefix then
            comment = comment:sub(#prefix + 1)
        end
        local mods, key = chord(keys)
        local section = by_name[current]
        if not section then
            section = { name = current, binds = {} }
            by_name[current] = section
            sections[#sections + 1] = section
        end
        local bind = { mods = mods, key = key, comment = comment }
        section.binds[#section.binds + 1] = bind
        chords[id] = chords[id] or {}
        table.insert(chords[id], { section = section, bind = bind })
    end

    for line in source:gmatch("[^\n]*") do
        if pending then
            pending = pending .. " " .. line
            open += depth(line)
            if open <= 0 then
                add(pending)
                pending = nil
            end
        else
            local title = line:match("^%s*%-%-#+!%s*(.-)%s*$")
            if title and title ~= "" then
                current = title
            elseif line:match("^%s*[%w_%.]*bind%(") then
                local call = line:match("^%s*(.-)%s*$")
                open = depth(call)
                if open <= 0 then
                    add(call)
                else
                    pending = call
                end
            end
        end
    end
    local filled = {}
    for _, section in sections do
        if #section.binds > 0 then
            filled[#filled + 1] = section
        end
    end
    return filled
end

local function resolve_paths()
    if paths then return paths end
    local home = mesh.paths and mesh.paths.home or ""
    if home:sub(1, 1) ~= "/" then
        local result = mesh.exec("sh", { "-c", HOME_SCRIPT })
        home = result.success and (result.stdout or ""):gsub("%s+$", "") or ""
    end
    if home:sub(1, 1) ~= "/" then
        return nil
    end
    paths = {}
    for _, suffix in FILES do
        paths[#paths + 1] = home .. suffix
    end
    return paths
end

-- An atomic-replace save leaves a watch on the old inode, which ends its
-- stream; a missing file cannot be watched at all. Both are retried here.
local function arm_watches()
    for _, path in resolve_paths() or {} do
        if watches[path] == nil then
            local started = mesh.watch_path(path)
            if started then
                watches[path] = started
            end
        end
    end
end

local function scan()
    local files = resolve_paths()
    if not files then
        state = { available = false, sections = {} }
        return
    end
    arm_watches()
    local parts = {}
    for _, path in files do
        local reply = mesh.read_file(path)
        if reply.success then
            parts[#parts + 1] = reply.contents .. "\n"
        end
    end
    local sections = parse(table.concat(parts))
    state = { available = #sections > 0, sections = sections }
end

function on_stream_batch(self, program, _lines, id)
    for _, handle in watches do
        if handle.id == id then
            scan()
            return
        end
    end
end

function on_stream_closed(self, program, _success, id)
    for path, handle in watches do
        if handle.id == id then
            watches[path] = nil
            scan()
            return
        end
    end
end

function start(self)
    if mesh.service.has_consumers() then scan() end
    mesh.service.set_poll_interval(SAFETY_POLL_MS)
end

function on_poll(self)
    scan()
end

function on_command_refresh(self)
    scan()
    return { ok = true }
end
