//! Shipped providers against a scripted host: devices, daemons and tools that
//! are missing, fail, come back or change while a read is suspended.

use super::bundled_backend_script;

/// `poll` holds the last requested interval, `runs` every command line. A test
/// answers commands through `answer(line, args, options)` and moves `clock`.
const HOST: &str = r#"
clock, poll, runs, subscriptions, payload = 1000, nil, {}, 0, {}
os = { time = function() return clock end, date = os.date, clock = os.clock }
answer = function() return nil end
local function silent() end
local function open(program)
    subscriptions += 1
    return { program = program, id = subscriptions }
end
mesh = {
    log = { info = silent, warn = silent, debug = silent },
    diagnostics = { healthy = silent, degraded = silent, unavailable = silent },
    json = { decode = function(value) return value end },
    paths = { home = "/home/test", config = "/home/test/.config", data = "/home/test/.local/share", cache = "/home/test/.cache", runtime = "/tmp" },
    read_file = function() return { success = false } end,
    write_file = function() return { success = true } end,
    config = function() return {} end,
    service = {
        set_poll_interval = function(ms) poll = ms end,
        has_consumers = function() return true end,
        has_capability = function() return false end,
        can_exec = function() return true end,
        payload = function() return payload end,
    },
    exec = function(program, args, options)
        local line = program .. " " .. table.concat(args, " ")
        table.insert(runs, line)
        local reply = answer(line, args, options) or {}
        return {
            success = reply.success ~= false, code = reply.code,
            stdout = reply.stdout or "", stderr = reply.stderr or "",
        }
    end,
    exec_stream = function(program) return open(program) end,
    dbus_call = function() return { success = false, error = "no answer" } end,
    dbus_subscribe = function() return open("dbus") end,
    pipewire_subscribe = function() return open("pipewire") end,
    watch_path = function(path) return open("watch " .. path) end,
    close_stream = function() return true end,
}
function current() return subscriptions end
"#;

fn provider(module: &str, script: &str) {
    let lua = mlua::Lua::new();
    lua.load(HOST).set_name("host").exec().unwrap();
    lua.load(bundled_backend_script(&format!(
        "../../../../modules/backend/{module}/src/main.luau"
    )))
    .set_name(module)
    .exec()
    .unwrap();
    lua.load(script)
        .set_name("test")
        .exec()
        .unwrap_or_else(|error| panic!("{module}: {error}"));
}

#[test]
fn a_change_during_a_suspended_read_schedules_another_read() {
    for (module, event, delay) in [
        ("bluetoothctl-bluetooth", "on_stream_line({}, 'dbus', '', current())", 2000),
        (
            "networkmanager-network",
            "on_stream_line({}, 'dbus', { member = 'StateChanged' }, current())",
            400,
        ),
        (
            "nmcli-network-details",
            "on_stream_batch({}, 'dbus', { { member = 'StateChanged' } }, current())",
            1500,
        ),
        ("wpctl-audio-devices", "on_stream_batch({}, 'pipewire', {}, current())", 250),
    ] {
        provider(
            module,
            &format!(
                r#"
local function change() {event} end
answer = function(line)
    if line == "wpctl status" then return {{ stdout = "Audio\n" }} end
end
start({{}})
on_poll({{}})
change()
assert(poll == {delay}, "the first change is read soon")
local during = true
local exec, call = mesh.exec, mesh.dbus_call
local function interrupted(read)
    return function(...)
        if during then during = false; change() end
        return read(...)
    end
end
mesh.exec, mesh.dbus_call = interrupted(exec), interrupted(call)
on_poll({{}})
assert(not during)
assert(poll == {delay}, "a change during the read was dropped: " .. tostring(poll))
on_poll({{}})
assert(poll == 60000, "a quiet provider settles: " .. tostring(poll))
"#
            ),
        );
    }
}

#[test]
fn a_closed_signal_subscription_is_reopened() {
    for module in [
        "bluetoothctl-bluetooth",
        "networkmanager-network",
        "nmcli-network-details",
        "timedatectl-time",
    ] {
        provider(
            module,
            r#"
start({})
local first = current()
on_stream_closed({}, "dbus", false, first)
assert(poll < 60000)
on_poll({})
assert(current() == first + 1, "not subscribed again")
assert(poll == 60000, "still polling quickly: " .. tostring(poll))
on_poll({})
assert(current() == first + 1)
"#,
        );
    }
}

#[test]
fn commands_that_wait_for_another_device_outlast_the_default_deadline() {
    let check = |module: &str, cases: &str| {
        provider(
            module,
            &format!(
                r#"
local deadline
answer = function(line, args, options)
    if line:find(waiting, 1, true) then deadline = options and options.timeout_ms end
    if line:find("device status", 1, true) then return {{ stdout = "wlan0:wifi:connected\n" }} end
end
for _, case in {cases} do
    waiting, payload, deadline = case[2], case[3], nil
    _G["on_command_" .. case[1]]({{}})
    assert(deadline and deadline > case[4], case[2] .. ": " .. tostring(deadline))
end
"#
            ),
        );
    };
    check(
        "nmcli-network-details",
        r#"{
    { "connect", "wifi connect Cafe", { ssid = "Cafe" }, 90000 },
    { "connect", "--ask device wifi connect", { ssid = "Cafe", password = "secret" }, 90000 },
    { "connection_up", "connection up id Work", { name = "Work" }, 90000 },
    { "set_hotspot", "connection up id", { enabled = true, ssid = "Mine", password = "12345678" }, 90000 },
}"#,
    );
    check(
        "networkmanager-network",
        r#"{ { "connect", "wifi connect Cafe", { id = "Cafe" }, 90000 } }"#,
    );
    check(
        "bluetoothctl-bluetooth",
        r#"{
    { "pair", "bluetoothctl pair", { id = "00:11:22:33:44:55" }, 60000 },
    { "pair", "bluetoothctl connect", { id = "00:11:22:33:44:55" }, 60000 },
    { "connect", "bluetoothctl connect", { id = "00:11:22:33:44:55" }, 60000 },
}"#,
    );
}

#[test]
fn network_details_are_unavailable_while_networkmanager_does_not_answer() {
    provider(
        "nmcli-network-details",
        r#"
local running = false
answer = function(line)
    if not running then return { success = false, code = 8, stderr = "Error: NetworkManager is not running." } end
    if line:find("device status", 1, true) then return { stdout = "eth0:ethernet:connected\n" } end
    if line:find("connection show", 1, true) then return { stdout = "Wired:u1:802-3-ethernet:yes:yes\n" } end
    if line:find("device show", 1, true) then return { stdout = "GENERAL.CONNECTION:Wired\n" } end
end
start({})
assert(state.available == false)
assert(#runs == 1, "nothing else is asked of a daemon that is not there")
running = true
on_poll({})
assert(state.available and state.connection.name == "Wired" and #state.saved == 1)
running = false
on_poll({})
assert(state.available == false and #state.saved == 0 and state.connection.kind == "none")
"#,
    );
}

#[test]
fn pipewire_monitor_comes_back_after_the_daemon_restarts() {
    provider(
        "pipewire-audio",
        r#"
local up = true
local open = mesh.pipewire_subscribe
local attempts = 0
mesh.pipewire_subscribe = function() attempts += 1; return open() end
mesh.exec_stream = function() return false end
answer = function() return { success = up, stdout = "Volume: 0.40" } end
start({})
clock += 100
up = false
-- The monitor dies with the daemon, and so does the one started at once.
on_stream_closed({}, "pipewire", false)
on_stream_closed({}, "pipewire", false)
assert(poll == 250)
up = true
on_poll({})
assert(poll == 30000, "still polling wpctl: " .. tostring(poll))

-- A monitor that never holds is tried ever less often.
attempts = 0
for _ = 1, 600 do
    on_stream_closed({}, "pipewire", false)
    clock += 1
    on_poll({})
end
assert(attempts > 5 and attempts < 20, "attempts: " .. attempts)
"#,
    );
}

#[test]
fn brightness_watches_a_backlight_again_and_slows_down_without_one() {
    provider(
        "backlight-brightness",
        r#"
local present = true
answer = function()
    return { stdout = present and "intel_backlight,backlight,50,50%,100\n" or "kbd,leds,0,0%,1\n" }
end
start({})
local watch = "watch /sys/class/backlight/intel_backlight/actual_brightness"
assert(current() == 1 and poll == 60000)
on_stream_closed({}, watch, false)
assert(poll == 2000)
on_poll({})
assert(current() == 2 and poll == 60000, "not watched again")

present = false
on_stream_closed({}, watch, false)
on_poll({})
assert(state.available == false and poll == 60000, "polling a missing device: " .. tostring(poll))
present = true
on_poll({})
assert(state.available and current() == 3)
"#,
    );
}

#[test]
fn one_unreadable_mount_does_not_hide_the_other_disks() {
    provider(
        "sysfs-hardware",
        r#"
answer = function(line)
    if line:find("^df ") then
        return {
            success = false, code = 1, stderr = "df: /home/u/remote: Transport endpoint is not connected",
            stdout = "Filesystem Type 1B-blocks Used Mounted on\n/dev/sda1 ext4 1000 400 /\n",
        }
    end
end
start({})
on_poll({})
assert(#state.disks == 1 and state.disks[1].mount == "/")
"#,
    );
}

#[test]
fn a_clipboard_watch_that_ends_at_once_is_restarted_ever_less_often() {
    provider(
        "wl-clipboard-history",
        r#"
local function exit() on_stream_event({}, { type = "exited", stream = { id = current() } }) end
start({})
local delays = {}
for _ = 1, 7 do
    exit()
    delays[#delays + 1] = poll // 1000
    clock += poll // 1000
    on_poll({})
end
assert(table.concat(delays, " ") == "20 40 80 160 300 300 300", table.concat(delays, " "))
clock += 60
exit()
assert(poll == 10000, "a watch that lasted is restarted soon")
"#,
    );
}

#[test]
fn failing_wallpaper_previews_are_given_up_until_asked_again() {
    provider(
        "wallpaper-directory",
        r#"
local spawned, conversions, revision = nil, 0, "a"
task = { spawn = function(fn) spawned = fn end }
answer = function(_, args)
    if #args == 5 then return { stdout = "/library\0" .. revision .. "\t/library/broken.png\0" } end
    conversions += 1
    return { success = false, code = 1 }
end
local function rounds(count)
    conversions = 0
    for _ = 1, count do on_poll({}); spawned() end
    return conversions
end
start({})
spawned()
assert(rounds(20) == 4, "three attempts for each of two previews: " .. conversions)
assert(rounds(5) == 0)
revision = "b"
assert(rounds(20) == 6, "a replaced file starts over")
on_command_refresh({})
conversions = 0
spawned()
assert(conversions == 2, "a refresh tries again")
"#,
    );
}

#[test]
fn application_streams_do_not_reread_the_output_volume() {
    provider(
        "pulseaudio-audio",
        r#"
local self = { VolumeChanged = { fire = function() end } }
answer = function(line) return { stdout = line:find("mute") and "Mute: no" or "Volume: 40%" } end
start(self)
runs = {}
on_stream_batch(self, "pactl", { "Event 'change' on sink-input #7", "Event 'new' on client #9" })
assert(#runs == 0, "read after an application event")
on_stream_batch(self, "pactl", { "Event 'change' on sink #1" })
assert(#runs == 2)
on_stream_batch(self, "pactl", { "Event 'change' on server #0" })
assert(#runs == 4)
"#,
    );
}

#[test]
fn insights_collector_follows_its_settings_and_rests_while_disabled() {
    provider(
        "modern-insights",
        r#"
local config, started, closed = {}, {}, 0
mesh.config = function() return config end
local open = mesh.exec_stream
mesh.exec_stream = function(program, args) table.insert(started, args[4]); return open(program) end
mesh.close_stream = function() closed += 1 end
start({})
assert(#started == 0 and poll == 0, "polling while disabled: " .. tostring(poll))
config = { enabled = true }
on_poll({})
on_poll({})
assert(table.concat(started, " ") == "offline")
on_stream_batch({}, "python3", { "usage\t3 h" }, current())
assert(state.available)
config = { enabled = true, spotify_lyrics = true }
on_poll({})
assert(table.concat(started, " ") == "offline spotify" and closed == 1)
config = {}
on_poll({})
assert(closed == 2 and poll == 0 and not state.available and state.usage == "")
"#,
    );
}

#[test]
fn a_snooze_does_not_wake_the_notification_service_twice_a_second() {
    provider(
        "freedesktop-notifications",
        r#"
mesh.dbus_serve = function() return { program = "serve", id = 1 } end
mesh.dbus_emit = function() return true end
start({ storage = {} })
payload = { minutes = 30 }
on_command_snooze({})
assert(poll == 60000, "snooze polls every " .. tostring(poll))
clock += 30 * 60 - 20
on_poll({})
assert(state.dnd and poll == 20000)
clock += 20
on_poll({})
assert(not state.dnd and poll == 0)
"#,
    );
}

#[test]
fn upower_polls_slowly_while_its_signals_arrive() {
    provider(
        "upower-power",
        r#"
start({})
assert(poll == 60000)
on_stream_closed({}, "dbus", false)
assert(poll == 10000)
on_poll({})
assert(poll == 60000)
"#,
    );
}
