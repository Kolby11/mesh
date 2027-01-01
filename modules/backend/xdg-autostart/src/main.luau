-- XDG autostart entries.
--
-- Entries are desktop files in the user's autostart directory and in each
-- system one. A user file hides the system file of the same name, so a system
-- entry is switched off by a user copy that says so, and only an entry with
-- no system file behind it can be removed. An entry is off when it carries
-- `Hidden=true` or `X-GNOME-Autostart-enabled=false`; switching writes both
-- keys so session managers that read either agree. `OnlyShowIn`, `NotShowIn`
-- and `TryExec` are left to the session manager and not interpreted here.
-- Nothing is polled: a consumer asks for a re-read with `refresh`.

-- Prints each file as a record: `\036<scope>\t<id>\n<contents>`, the user's
-- directory first, then the system ones in precedence order.
local LIST_ENTRIES = [==[emit() { [ -d "$2" ] || return 0; find -L "$2" -maxdepth 1 -type f -regex '.+\.desktop' | sort | while IFS= read -r f; do printf '\036%s\t%s\n' "$1" "$(basename -- "$f" .desktop)"; grep -E '^(\[|(Type|Name|Exec|Icon|Hidden|X-GNOME-Autostart-enabled)([[:space:]]|=))' -- "$f"; printf '\n'; done; }
emit user "${XDG_CONFIG_HOME:-$HOME/.config}/autostart"
old=$IFS; IFS=:; set -f; set -- ${XDG_CONFIG_DIRS:-/etc/xdg}; set +f; IFS=$old
for d in "$@"; do emit system "$d/autostart"; done
exit 0]==]

-- `sh <action> <id>` with action add, enable, disable or remove. A grant for
-- a shell may hold no `*`, so neither script uses a glob. The id is a
-- file name without directories, so every write stays inside the user's
-- autostart directory. A new or changed file is written beside its target
-- and renamed over it.
local CHANGE_ENTRY = [==[set -eu
action="$1"; id="$2"
[ -n "$id" ] || exit 64
if printf '%s' "$id" | grep -qE '^\.|/'; then exit 64; fi
u="${XDG_CONFIG_HOME:-$HOME/.config}/autostart"
f="$u/$id.desktop"
find_in() {
    old=$IFS; IFS=:; set -f
    for d in $1; do
        if [ -f "$d/$2/$id.desktop" ]; then printf '%s' "$d/$2/$id.desktop"; break; fi
    done
    set +f; IFS=$old
}
src=''
known=no
for a in add enable disable remove; do [ "$a" = "$action" ] && known=yes; done
[ "$known" = yes ] || exit 64
case "$action" in
    remove) rm -f -- "$f"; exit 0 ;;
    enable|disable)
        if [ -f "$f" ]; then src="$f"; else src=$(find_in "${XDG_CONFIG_DIRS:-/etc/xdg}" autostart); fi ;;
    add)
        if [ -f "$f" ]; then src="$f"; else src=$(find_in "${XDG_DATA_HOME:-$HOME/.local/share}:$HOME/.nix-profile/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}" applications); fi ;;
esac
[ -n "$src" ] || exit 66
on=true; hidden=false
if [ "$action" = disable ]; then on=false; hidden=true; fi
mkdir -p -- "$u"
tmp=$(mktemp -- "$u/.entry-XXXXXXXX")
trap 'rm -f -- "$tmp"' EXIT
awk -v hidden="$hidden" -v on="$on" '
    /^\[/ {
        main = ($0 == "[Desktop Entry]")
        print
        if (main) { print "Hidden=" hidden; print "X-GNOME-Autostart-enabled=" on }
        next
    }
    main && /^(Hidden|X-GNOME-Autostart-enabled)[ \t=]/ { next }
    { print }
' "$src" > "$tmp"
chmod 644 -- "$tmp"
mv -f -- "$tmp" "$f"]==]

state = { available = false, entries = {} }

local function log_warn(message)
    mesh.log.warn("[xdg-autostart] " .. message)
end

local function parse_desktop(contents)
    local entry, in_main = {}, false
    for line in contents:gmatch("[^\n]+") do
        local section = line:match("^%[(.+)%]%s*$")
        if section then
            in_main = section == "Desktop Entry"
        elseif in_main then
            local key, value = line:match("^([%w%-]+)%s*=%s*(.*)$")
            if key and entry[key] == nil then entry[key] = value end
        end
    end
    return entry
end

local function load()
    local ok, result = pcall(mesh.exec, "sh", { "-c", LIST_ENTRIES })
    if not ok or not result.success then
        log_warn("cannot list startup apps: " .. tostring(if ok then result.stderr else result))
        state = { available = false, entries = {} }
        return false
    end
    local user, system, order, known = {}, {}, {}, {}
    for record in (result.stdout or ""):gmatch("[^\30]+") do
        local scope, id, contents = record:match("^(%a+)\t([^\n]*)\n(.*)$")
        local files = scope == "user" and user or system
        -- An earlier system directory takes precedence over a later one.
        if id and id ~= "" and files[id] == nil then
            files[id] = parse_desktop(contents)
            if not known[id] then
                known[id] = true
                order[#order + 1] = id
            end
        end
    end
    local entries = {}
    for _, id in order do
        local own, base = user[id], system[id]
        local top = own or base
        -- A user file may hold only the override; the rest is the system's.
        local described = (own and (own.Exec or "") ~= "") and own or base or own
        local command = described.Exec or ""
        if command ~= "" and (described.Type or "Application") == "Application" then
            entries[#entries + 1] = {
                id = id,
                name = described.Name or id,
                command = command,
                icon = described.Icon or "",
                enabled = top.Hidden ~= "true" and top["X-GNOME-Autostart-enabled"] ~= "false",
                removable = own ~= nil and base == nil,
            }
        end
    end
    table.sort(entries, function(a, b)
        local left, right = string.lower(a.name), string.lower(b.name)
        if left == right then return a.id < b.id end
        return left < right
    end)
    state = { available = true, entries = entries }
    return true
end

local function change(action, id)
    if id == "" or id:find("/", 1, true) or id:sub(1, 1) == "." then
        return { ok = false, error = "invalid entry id" }
    end
    if action == "remove" and type(mesh.remove_file) == "function"
        and mesh.service.has_capability("fs.write:~/.config/autostart/*.desktop") then
        local result = mesh.remove_file("~/.config/autostart/" .. id .. ".desktop")
        if not result.success then
            log_warn(action .. " " .. id .. " failed: " .. (result.error or "unknown error"))
        end
        load()
        return { ok = result.success, error = result.error }
    end
    local result = mesh.exec("sh", { "-c", CHANGE_ENTRY, "sh", action, id })
    if not result.success then
        log_warn(action .. " " .. id .. " failed: " .. (result.stderr or "unknown error"))
    end
    load()
    return { ok = result.success, error = result.stderr }
end

function start(self)
    mesh.service.set_poll_interval(0)
    if mesh.service.has_consumers() then load() end
end

function on_demand(self, active)
    if active and not state.available then load() end
end

function on_command_refresh(self)
    return { ok = load() }
end

function on_command_add(self)
    return change("add", tostring(mesh.service.payload().app or ""))
end

function on_command_remove(self)
    local id = tostring(mesh.service.payload().id or "")
    for _, entry in state.entries do
        if entry.id == id and not entry.removable then
            return { ok = false, error = "a system entry can be switched off, not removed" }
        end
    end
    return change("remove", id)
end

function on_command_set_enabled(self)
    local payload = mesh.service.payload()
    return change(payload.enabled == true and "enable" or "disable", tostring(payload.id or ""))
end
