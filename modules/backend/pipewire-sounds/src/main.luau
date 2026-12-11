local lookup = [=[command -v pw-play >/dev/null || exit 1
system_dirs=${XDG_DATA_DIRS:-/usr/local/share:/usr/share}
IFS=:
set -f
for dir in "${XDG_DATA_HOME:-$HOME/.local/share}" $system_dirs; do
    [ "${dir#/}" != "$dir" ] || continue
    stem="$dir/sounds/freedesktop/stereo/$1"
    [ -f "$stem.disabled" ] && exit 1
    for ext in oga ogg wav; do
        file="$stem.$ext"
        if [ -f "$file" ] && [ -r "$file" ]; then
            printf %s "$file"
            exit 0
        fi
    done
done
exit 1]=]
local sound_ids = { volume = "audio-volume-change", confirm = "complete", notification = "message" }
local files = {}
local last_volume
state = { available = false }

function start(self)
    local found = {}
    local cues = {}
    for _, cue in { "confirm", "volume", "notification" } do
        local id = sound_ids[cue]
        local result = mesh.exec("sh", { "-c", lookup, "sh", id })
        if result.success and result.stdout ~= "" then
            found[cue] = result.stdout
            table.insert(cues, cue)
        end
    end
    files = found
    state = { available = #cues > 0, cues = #cues > 0 and cues or mesh.json.decode("[]") }
end

function on_command_play(self)
    local cue = mesh.service.payload().cue
    if not sound_ids[cue] then return { ok = false, error = "Unknown sound cue" } end
    local config = mesh.config()
    local gain = math.clamp(tonumber(config.volume) or 35, 0, 100) / 100
    if config.enabled ~= true or gain == 0 then return { ok = true, error = "" } end
    if cue == "notification" and config.notification_enabled == false then return { ok = true, error = "" } end
    local file = files[cue]
    if not file then return { ok = false, error = "Sound is unavailable" } end
    local started
    if cue == "volume" then
        started = os.clock()
        if last_volume and started - last_volume < 0.12 then return { ok = true, error = "" } end
        last_volume = started
    end
    local ok, result = pcall(mesh.exec, "pw-play", { "--media-role", "Event", "--volume", tostring(gain), "--", file })
    if ok and result.success then return { ok = true, error = "" } end
    -- A suspended older player may fail after a newer volume cue has started.
    if started and last_volume == started then last_volume = nil end
    local message = ok and result.stderr or (not ok and tostring(result))
    return { ok = false, error = message and message ~= "" and message or "Sound playback failed" }
end
