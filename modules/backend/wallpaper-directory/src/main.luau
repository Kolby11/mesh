-- Listing is one process. Thumbnails publish before the larger panoramas.

local LIST = [=[d="$1"
[ "$d" = "~" ] && d="$HOME"
[ "${d#"~/"}" != "$d" ] && d="$HOME/${d#"~/"}"
root="$PWD"
if [ -n "$MESH_MODULE_GRAPH_PATH" ]; then
    root=$(dirname -- "$(dirname -- "$(realpath -- "$MESH_MODULE_GRAPH_PATH")")")
fi
ribbon="$root/modules/themes/prism/ribbon.jpg"
[ -d "$d" ] || [ -f "$ribbon" ] || exit 1
printf '%s\0' "$d"
if [ -f "$ribbon" ]; then
    find -- "$ribbon" -maxdepth 0 -type f -printf 'prism:%D:%i:%s:%T@:%C@\t%p\0'
fi
if [ -d "$d" ]; then
    find -- "$d" -maxdepth 1 -type f -printf '%D:%i:%s:%T@:%C@\t%p\0'
fi]=]
local PREVIEW = [=[set -eu
f="$1"
case "$3" in
    thumbnail) dir=wallpaper-thumbs; size=640x400; quality=82 ;;
    panorama) dir=wallpaper-panoramas; size=1600x900; quality=84 ;;
esac
t="${XDG_CACHE_HOME:-$HOME/.cache}/mesh/$dir"
mkdir -p -- "$t"
hash=$(printf '%s\0%s' "$f" "$2" | sha256sum)
k=$(printf '%s' "$hash" | cut -d' ' -f1)
jpg="$t/$k.jpg"
if [ ! -s "$jpg" ]; then
    tmp=$(mktemp -- "$t/.preview-XXXXXXXX")
    trap 'rm -f -- "$tmp"' EXIT
    magick "$f[0]" -thumbnail "$size^" -gravity center -extent "$size" -quality "$quality" "jpg:$tmp"
    mv -f -- "$tmp" "$jpg"
fi
if [ "$3" = panorama ]; then
    printf '%s' "$jpg"
    exit 0
fi
c="$t/$k.color"
if [ ! -s "$c" ]; then
    rgb=$(magick "$jpg" -resize 1x1! -format '%[hex:p{0,0}]' info:)
    tmp=$(mktemp -- "$t/.color-XXXXXXXX")
    trap 'rm -f -- "$tmp"' EXIT
    printf '%.6s' "$rgb" > "$tmp"
    mv -f -- "$tmp" "$c"
fi
printf '%s\0%s' "$jpg" "$(cat -- "$c")"]=]
local SAFETY_POLL_MS = 60000
-- A listing that failed for another reason than a missing folder (a timeout
-- or spawn failure under load) keeps the last listing and retries soon.
local RETRY_MS = 5000
local MISSING_DIRECTORY = 1
local IMAGE_EXTENSIONS = { jpg = true, jpeg = true, png = true, webp = true }

state = { available = false, directory = "", wallpapers = {} }

local previews = {}
local generation = 0

local function directory_setting()
    local ok, config = pcall(mesh.config)
    local value = ok and type(config) == "table" and config.directory
    return type(value) == "string" and value ~= "" and value or "~/Pictures/Wallpapers"
end

local function entry(path)
    local preview = previews[path]
    return {
        path = path,
        name = preview.bundled and "Prism Ribbon" or (path:match("([^/]+)$") or path):gsub("%.[^.]+$", ""),
        thumbnail = preview.thumbnail or path,
        panorama = preview.panorama or path,
        color = preview.color or "",
    }
end

local function scan()
    generation += 1
    local current = generation
    local result = mesh.exec("sh", { "-c", LIST, "sh", directory_setting() })
    if current ~= generation then
        return
    end
    if not result.success then
        if result.code == MISSING_DIRECTORY or not state.available then
            state = { available = false, directory = "", wallpapers = {} }
        end
        mesh.service.set_poll_interval(result.code == MISSING_DIRECTORY and SAFETY_POLL_MS or RETRY_MS)
        return
    end
    mesh.service.set_poll_interval(SAFETY_POLL_MS)
    local records = (result.stdout or ""):gmatch("([^%z]+)%z")
    local directory = records() or ""
    local images = {}
    local active = {}
    for record in records do
        local revision, path = record:match("^([^\t]+)\t(.+)$")
        local extension = path and string.lower(path:match("%.([^./]+)$") or "")
        if IMAGE_EXTENSIONS[extension] and not active[path] then
            local preview = previews[path] or {}
            preview.bundled = revision:sub(1, 6) == "prism:"
            preview.revision = revision
            active[path] = preview
            images[#images + 1] = path
        end
    end
    previews = active
    table.sort(images, function(a, b)
        if active[a].bundled ~= active[b].bundled then return active[a].bundled end
        return string.lower(a) < string.lower(b)
    end)
    local list = {}
    for _, path in images do
        list[#list + 1] = entry(path)
    end
    state = { available = true, directory = directory, wallpapers = list }

    local function publish(index, path)
        local updated = table.clone(state.wallpapers)
        updated[index] = entry(path)
        state = { available = true, directory = directory, wallpapers = updated }
    end

    task.spawn(function()
        for index, path in images do
            if current ~= generation then return end
            local preview = previews[path]
            if preview.thumbRevision ~= preview.revision then
                local made = mesh.exec("sh", { "-c", PREVIEW, "sh", path, preview.revision, "thumbnail" })
                if current ~= generation then return end
                local thumbnail, color = (made.stdout or ""):match("^([^%z]+)%z(%x%x%x%x%x%x)$")
                if made.success and thumbnail then
                    preview.thumbnail = thumbnail
                    preview.color = "#" .. string.lower(color)
                    preview.thumbRevision = preview.revision
                    publish(index, path)
                end
            end
        end
        for index, path in images do
            if current ~= generation then return end
            local preview = previews[path]
            if preview.panoramaRevision ~= preview.revision then
                local made = mesh.exec("sh", { "-c", PREVIEW, "sh", path, preview.revision, "panorama" })
                if current ~= generation then return end
                if made.success and made.stdout and made.stdout ~= "" then
                    preview.panorama = made.stdout
                    preview.panoramaRevision = preview.revision
                    publish(index, path)
                end
            end
        end
    end)
end

function start(self)
    mesh.service.set_poll_interval(SAFETY_POLL_MS)
    scan()
end

function on_poll(self)
    scan()
end

function on_command_refresh(self)
    scan()
    return { ok = true }
end
