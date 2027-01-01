-- Listing is one process. Thumbnails publish before the larger panoramas.
-- Finished previews are remembered in provider storage, so a restart checks
-- that their files still exist in one process instead of two per image.

-- A shell script a module may run must not contain an asterisk: the grant reads
-- it as a wildcard. Hidden folders are therefore left out by a regex.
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
    find -- "$d" -mindepth 1 -maxdepth "$2" -type d -regex '.+/[.][^/]+' -prune -o -type f -printf '%D:%i:%s:%T@:%C@\t%p\0'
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
k=$(printf '%s' "$hash" | cut -c1-16)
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
-- How far below the folder `subfolders` looks; `find` counts the folder's own
-- files as level one.
local OWN_FILES, WITH_SUBFOLDERS = "1", "4"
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
-- A published state is limited to 64 KiB of JSON; this leaves room for escapes.
local LIST_BYTES = 60000
-- JSON punctuation and keys around the values of one entry.
local ENTRY_BYTES = 64
-- Length of a preview's path, for entries whose previews are not made yet.
local PREVIEW_PATH_BYTES = 80
local IMAGE_EXTENSIONS = { jpg = true, jpeg = true, png = true, webp = true }

state = { available = false, directory = "", wallpapers = {} }

local previews = {}
-- Whether the entries fit into a state with their panoramas, which a picker
-- can replace by the thumbnail.
local with_panoramas = true
local generation = 0
local storage = nil
-- `start` leaves the folder it listed here, and the host's immediate first poll
-- then has nothing new to read. A second scan would also abandon the previews
-- the first one is making.
local started_with = nil

local function setting(name)
    local ok, config = pcall(mesh.config)
    return ok and type(config) == "table" and config[name] or nil
end

local function has_native_fs()
    return type(mesh.list_dir) == "function"
        and type(mesh.stat) == "function"
        and type(mesh.image_thumbnail) == "function"
        and type(mesh.paths) == "table"
end

local function expand_home(path)
    local home = type(mesh.paths) == "table" and mesh.paths.home or nil
    if type(home) ~= "string" or home == "" then return path end
    if path == "~" then return home end
    if path:sub(1, 2) == "~/" then return home:gsub("/+$", "") .. path:sub(2) end
    return path
end

local function hash16(text)
    local h1, h2 = 0x811c9dc5, 0x9e3779b9
    for i = 1, #text do
        local b = string.byte(text, i)
        h1 = bit32.bxor(h1, b)
        h1 = (h1 * 0x01000193) % 0x100000000
        h2 = bit32.bxor(h2, b + i)
        h2 = (h2 * 0x01000193) % 0x100000000
    end
    return string.format("%08x%08x", h1, h2)
end

local function directory_setting()
    local value = setting("directory")
    return type(value) == "string" and value ~= "" and value or "~/Pictures/Wallpapers"
end

local function depth_setting()
    return setting("subfolders") == true and WITH_SUBFOLDERS or OWN_FILES
end

local function name_of(path)
    return path:match("([^/]+)$") or path
end

local function entry(path)
    local preview = previews[path]
    return {
        path = path,
        name = preview.bundled and "Prism Ribbon" or name_of(path):gsub("%.[^.]+$", ""),
        thumbnail = preview.thumbnail or path,
        panorama = with_panoramas and (preview.panorama or path) or "",
        color = preview.color or "",
    }
end

-- How many of the images fit into one state, and whether with panoramas.
local function fit(images)
    local function fitting(preview_paths)
        local bytes = 0
        for index, path in images do
            bytes += ENTRY_BYTES + #path + #name_of(path) + preview_paths * PREVIEW_PATH_BYTES
            if bytes > LIST_BYTES then return index - 1 end
        end
        return #images
    end
    if fitting(2) == #images then return #images, true end
    return fitting(1), false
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
            if known.panorama then files[#files + 1] = known.panorama end
        end
    end
    local existing = {}
    if has_native_fs() then
        for _, file in files do
            local st = mesh.stat(file)
            if st and st.success and st.exists and (st.size or 0) > 0 then
                existing[file] = true
            end
        end
    else
        for first = 1, #files, EXISTING_BATCH do
            local last = math.min(first + EXISTING_BATCH - 1, #files)
            local args = { "-c", EXISTING, "sh", table.concat(files, "\n", first, last) }
            if not mesh.service.can_exec("sh", args) then return end
            for file in (mesh.exec("sh", args).stdout or ""):gmatch("[^\n]+") do
                existing[file] = true
            end
        end
    end
    for path, known in wanted do
        local preview = active[path]
        if existing[known.thumbnail] then
            preview.thumbnail, preview.color, preview.thumbRevision = known.thumbnail, known.color, known.revision
        end
        if known.panorama and existing[known.panorama] then
            preview.panorama, preview.panoramaRevision = known.panorama, known.revision
        end
    end
end

local function remember()
    if not storage then return end
    local saved = {}
    for path, preview in previews do
        if preview.thumbRevision == preview.revision then
            saved[path] = {
                revision = preview.revision, thumbnail = preview.thumbnail, color = preview.color,
                panorama = preview.panoramaRevision == preview.revision and preview.panorama or nil,
            }
        end
    end
    -- Provider storage has a size budget; without the record a restart only
    -- checks each preview separately.
    local stored, problem = pcall(function() storage.previews = saved end)
    if not stored then mesh.log.warn("[wallpaper-directory] previews not remembered: " .. tostring(problem)) end
end

local function scan_native(dir_setting, max_depth_num)
    local dir = expand_home(dir_setting)
    local ribbon = nil
    if type(mesh.env) == "function" then
        local graph = mesh.env("MESH_MODULE_GRAPH_PATH")
        if type(graph) == "string" and graph ~= "" then
            local root = graph:match("^(.+)/[^/]+/[^/]+$")
            if root then ribbon = root .. "/modules/themes/prism/ribbon.jpg" end
        end
    end
    if not ribbon then ribbon = "modules/themes/prism/ribbon.jpg" end
    local ribbon_stat = mesh.stat(ribbon)
    local has_ribbon = ribbon_stat and ribbon_stat.success and ribbon_stat.exists and ribbon_stat.is_file
    local dir_stat = mesh.stat(dir)
    local has_dir = dir_stat and dir_stat.success and dir_stat.exists and dir_stat.is_dir
    if not has_dir and not has_ribbon then
        return false, MISSING_DIRECTORY, "", {}, {}
    end

    local images, active = {}, {}
    local function add_file(path, prefix, st)
        local extension = string.lower(path:match("%.([^./]+)$") or "")
        if not IMAGE_EXTENSIONS[extension] or active[path] or name_of(path):sub(1, 1) == "." then
            return
        end
        local revision = string.format("%s%d:%s", prefix, st.size or 0, tostring(st.modified_ms or 0))
        local preview = previews[path] or {}
        preview.bundled = prefix == "prism:"
        if preview.revision ~= revision then preview.failures = {} end
        preview.revision = revision
        active[path] = preview
        images[#images + 1] = path
    end

    if has_ribbon then
        add_file(ribbon, "prism:", ribbon_stat)
    end
    if has_dir then
        local function walk(folder, depth)
            local listed = mesh.list_dir(folder)
            if not listed or not listed.success or type(listed.entries) ~= "table" then return end
            for _, item in listed.entries do
                local name = item.name or ""
                if name:sub(1, 1) ~= "." then
                    if item.is_dir and depth < max_depth_num then
                        walk(item.path, depth + 1)
                    elseif item.is_file then
                        local st = mesh.stat(item.path)
                        if st and st.success and st.exists and st.is_file then
                            add_file(item.path, "", st)
                        end
                    end
                end
            end
        end
        walk(dir, 1)
    end
    return true, 0, dir, images, active
end

local function scan()
    generation += 1
    local current = generation
    local directory, images, active = "", {}, {}
    if has_native_fs() then
        local depth_num = setting("subfolders") == true and 4 or 1
        local ok, code, dir, list, map = scan_native(directory_setting(), depth_num)
        if current ~= generation then return end
        if not ok then
            if code == MISSING_DIRECTORY or not state.available then
                state = { available = false, directory = "", wallpapers = {} }
            end
            mesh.service.set_poll_interval(code == MISSING_DIRECTORY and SAFETY_POLL_MS or RETRY_MS)
            return
        end
        directory, images, active = dir, list, map
    else
        local result = mesh.exec("sh", { "-c", LIST, "sh", directory_setting(), depth_setting() })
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
        local records = (result.stdout or ""):gmatch("([^%z]+)%z")
        directory = records() or ""
        for record in records do
            local revision, path = record:match("^([^\t]+)\t(.+)$")
            local extension = path and string.lower(path:match("%.([^./]+)$") or "")
            if IMAGE_EXTENSIONS[extension] and not active[path] and name_of(path):sub(1, 1) ~= "." then
                local preview = previews[path] or {}
                preview.bundled = revision:sub(1, 6) == "prism:"
                if preview.revision ~= revision then preview.failures = {} end
                preview.revision = revision
                active[path] = preview
                images[#images + 1] = path
            end
        end
    end
    mesh.service.set_poll_interval(SAFETY_POLL_MS)
    table.sort(images, function(a, b)
        if active[a].bundled ~= active[b].bundled then return active[a].bundled end
        return string.lower(a) < string.lower(b)
    end)
    local count, panoramas_fit = fit(images)
    if count < #images then
        mesh.log.warn(string.format("[wallpaper-directory] listing the first %d of %d images", count, #images))
        for index = #images, count + 1, -1 do
            active[images[index]] = nil
            images[index] = nil
        end
    end
    recall(images, active)
    if current ~= generation then
        return
    end
    previews, with_panoramas = active, panoramas_fit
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
                if has_native_fs() then
                    local cache_base = mesh.paths.cache or (expand_home("~") .. "/.cache")
                    local subdir = kind == "thumbnail" and "wallpaper-thumbs" or "wallpaper-panoramas"
                    local dst = cache_base .. "/mesh/" .. subdir .. "/" .. hash16(path .. "\0" .. preview.revision) .. ".jpg"
                    local w, h = kind == "thumbnail" and 640 or 1600, kind == "thumbnail" and 400 or 900
                    local made = mesh.image_thumbnail(path, dst, w, h)
                    if current ~= generation then return made_any end
                    if made and made.success and made.path and made.path ~= "" then
                        if kind == "thumbnail" then
                            preview.thumbnail = made.path
                            preview.color = made.dominant_hex or ""
                        else
                            preview.panorama = made.path
                        end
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
                else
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
        local panoramas = with_panoramas and make("panorama", "panoramaRevision", function(preview, output)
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
