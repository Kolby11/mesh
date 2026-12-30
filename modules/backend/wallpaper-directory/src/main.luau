-- Listing is one process. Thumbnails publish before the larger panoramas.
-- Finished previews are remembered in provider storage, so a restart checks
-- that their files still exist in one process instead of two per image.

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
-- Prints which of the newline-separated files exist.
local EXISTING = [=[set -f
IFS='
'
for p in $1; do
    [ -s "$p" ] && printf '%s\n' "$p"
done
exit 0]=]
-- One argument is limited to 128 KiB.
local EXISTING_BATCH = 200
-- Each publication carries the whole list, so previews are published in groups.
local PUBLISH_EVERY = 8
-- A damaged image, or a system without ImageMagick, fails every time; one
-- failure may only mean the machine was busy.
local MAX_ATTEMPTS = 3
local SAFETY_POLL_MS = 60000
-- A listing that failed for another reason than a missing folder (a timeout
-- or spawn failure under load) keeps the last listing and retries soon.
local RETRY_MS = 5000
local MISSING_DIRECTORY = 1
local IMAGE_EXTENSIONS = { jpg = true, jpeg = true, png = true, webp = true }

state = { available = false, directory = "", wallpapers = {} }

local previews = {}
local generation = 0
local storage = nil
-- `start` leaves the folder it listed here, and the host's immediate first poll
-- then has nothing new to read. A second scan would also abandon the previews
-- the first one is making.
local started_with = nil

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

-- Takes over the remembered previews of unchanged images whose files exist.
local function recall(images, active)
    local saved = storage and storage.previews
    if type(saved) ~= "table" then return end
    local wanted, files = {}, {}
    for _, path in images do
        local known = saved[path]
        if known and known.revision == active[path].revision and not active[path].thumbRevision then
            wanted[path] = known
            files[#files + 1] = known.thumbnail
            files[#files + 1] = known.panorama
        end
    end
    local existing = {}
    for first = 1, #files, EXISTING_BATCH do
        local last = math.min(first + EXISTING_BATCH - 1, #files)
        local args = { "-c", EXISTING, "sh", table.concat(files, "\n", first, last) }
        if not mesh.service.can_exec("sh", args) then return end
        for file in (mesh.exec("sh", args).stdout or ""):gmatch("[^\n]+") do
            existing[file] = true
        end
    end
    for path, known in wanted do
        local preview = active[path]
        if existing[known.thumbnail] then
            preview.thumbnail, preview.color, preview.thumbRevision = known.thumbnail, known.color, known.revision
        end
        if existing[known.panorama] then
            preview.panorama, preview.panoramaRevision = known.panorama, known.revision
        end
    end
end

local function remember()
    if not storage then return end
    local saved = {}
    for path, preview in previews do
        if preview.thumbRevision == preview.revision and preview.panoramaRevision == preview.revision then
            saved[path] = {
                revision = preview.revision, thumbnail = preview.thumbnail,
                color = preview.color, panorama = preview.panorama,
            }
        end
    end
    -- Provider storage has a size budget; without the record a restart only
    -- checks each preview separately.
    local stored, problem = pcall(function() storage.previews = saved end)
    if not stored then mesh.log.warn("[wallpaper-directory] previews not remembered: " .. tostring(problem)) end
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
            if preview.revision ~= revision then preview.failures = {} end
            preview.revision = revision
            active[path] = preview
            images[#images + 1] = path
        end
    end
    recall(images, active)
    if current ~= generation then
        return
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

    local function publish()
        local updated = {}
        for _, path in images do updated[#updated + 1] = entry(path) end
        state = { available = true, directory = directory, wallpapers = updated }
    end

    -- Makes one kind of preview for every image that lacks a current one.
    -- `accept` stores a result and returns whether it was usable.
    local function make(kind, revision_key, accept)
        local unpublished, made_any = 0, false
        for _, path in images do
            local preview = previews[path]
            local failures = preview.failures[kind] or 0
            if preview[revision_key] ~= preview.revision and failures < MAX_ATTEMPTS then
                local made = mesh.exec("sh", { "-c", PREVIEW, "sh", path, preview.revision, kind })
                if current ~= generation then return made_any end
                if made.success and accept(preview, made.stdout or "") then
                    preview[revision_key] = preview.revision
                    made_any = true
                    unpublished += 1
                    if unpublished == PUBLISH_EVERY then
                        unpublished = 0
                        publish()
                    end
                else
                    preview.failures[kind] = failures + 1
                end
            end
        end
        if unpublished > 0 then publish() end
        return made_any
    end

    task.spawn(function()
        if current ~= generation then return end
        local thumbnails = make("thumbnail", "thumbRevision", function(preview, output)
            local thumbnail, color = output:match("^([^%z]+)%z(%x%x%x%x%x%x)$")
            if not thumbnail then return false end
            preview.thumbnail = thumbnail
            preview.color = "#" .. string.lower(color)
            return true
        end)
        if current ~= generation then return end
        local panoramas = make("panorama", "panoramaRevision", function(preview, output)
            if output == "" then return false end
            preview.panorama = output
            return true
        end)
        if current == generation and (thumbnails or panoramas) then remember() end
    end)
end

function start(self)
    storage = self.storage
    mesh.service.set_poll_interval(SAFETY_POLL_MS)
    if mesh.service.has_consumers() then
        local directory = directory_setting()
        scan()
        if state.available then started_with = directory end
    end
end

function on_demand(self, active)
    -- Invalidate suspended scans before their next conversion or publication.
    if not active then
        generation += 1
        started_with = nil
    end
end

function on_poll(self)
    local directory = started_with
    started_with = nil
    if directory == directory_setting() then return end
    if mesh.service.has_consumers() then scan() end
end

function on_command_refresh(self)
    for _, preview in previews do preview.failures = {} end
    scan()
    return { ok = true }
end
