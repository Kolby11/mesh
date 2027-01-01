# Backend host events

Backend providers acquire native event sources inside `start(self)`. Each source
returns a stream handle with `id`, `generation`, `program`, `args` and `status`.
A missing capability returns `false`; malformed arguments raise a diagnostic.
Native connection and registration happen asynchronously. `started` confirms
registration; `failed` followed by `exited` reports a connection or source error.

| API | Capability | Records |
| --- | --- | --- |
| `mesh.dbus_subscribe(bus, filter)` | `dbus.subscribe:<bus>:<sender>` matching `filter.sender` | JSON signal records |
| `mesh.pipewire_subscribe(options?)` | `pipewire.observe` | JSON Node/Metadata invalidations |
| `mesh.netlink_subscribe(groups)` | `net.netlink` | `changed` per route datagram |
| `mesh.wayland_subscribe("foreign-toplevel")` | `wayland.observe` | JSON wlr foreign-toplevel records |
| `mesh.wayland_subscribe("workspace")` | `wayland.observe` | JSON ext-workspace records |
| `mesh.watch_process(name, pid)` | `process.observe:<name>` | `exited` line when the observed process ends |
| `mesh.watch_path(absolute_path)` | `fs.watch:<pattern>` matching the path | `modified` per inotify wakeup |
| `mesh.socket_stream(absolute_path)` | `net.socket` | Newline-delimited socket records |

`mesh.socket_stream` gives up connecting after two seconds, and
`mesh.socket_request` counts connecting against its request timeout; a listener
with a full accept backlog therefore cannot hold the callback. A missing socket
still fails at once.

These APIs observe protocols. Providers keep domain interpretation, state reads,
commands, and fallback policy in Luau. They do not grant domain control access.

## PipeWire activity

The default subscription emits `added`, `removed`, `node-params` and
`metadata` invalidations. Runtime revision 6 accepts
`mesh.pipewire_subscribe({ state_changes = true })` to also receive a
`node-state` record when an existing node enters or leaves the running
state. The initial state is covered by `added`. Repeated state notifications
and volume changes alone do not emit `node-state`.

Each record contains only `event` and the numeric graph `id`. Graph IDs can
be reused. Refresh the graph before interpreting a change. The bundled
WirePlumber provider coalesces a burst into one scheduled read and checks
active links before reporting input activity. The subscription grants no
access to audio samples or video frames.

## Idle inhibition

On runtime revision 5 or later, a backend with `wayland.inhibit_idle` can
check `mesh.wayland_can_inhibit_idle()` for native support. After entering
`start(self)`, call `mesh.wayland_inhibit_idle(true)` to request inhibition
and `mesh.wayland_inhibit_idle(false)` to release it. Each returns a boolean
indicating whether the host accepted the request. Repeating a value is safe.
Missing grants and unsupported compositors return `false`.

On revision 8, call `mesh.wayland_resume_idle_inhibition()` in `start(self)`
before changing the request to opt in to restoring the last choice. It
returns the requested state. Repeating it reports the current request.
A private, empty marker in `$XDG_RUNTIME_DIR` belongs to one compositor
socket, root graph, interface and provider. Turning the request off clears
the marker. Missing grants, a new compositor or an unidentifiable socket
start with the request off. Providers that skip this call always start off.

The host combines requests from active providers. Stopping, replacing or
removing a provider releases its request even when its stop hook fails.
The host creates a Wayland inhibitor on each mapped root surface and
removes it on teardown or session lock. Active requests resume when a
root maps again or the session unlocks. The host refreshes the request
after the compositor places a surface on an output. With
`ext_idle_notifier_v1`, it monitors normal idle notifications during
inhibition and retries on an unexpected idle event. Retries are limited
to one per ten seconds between output entries. This check is separate
from the input-only timeout for decorative animations.
A request can remain enabled while
no surface is visible. The compositor decides which inhibitors take effect.

The bundled Caffeine provider resumes a native request after a shell
restart in the same Wayland session. While MESH is stopped, there is no
native inhibitor. The provider falls back to
`systemd-inhibit --what=idle` where native inhibition is unavailable.
The fallback depends on the system's idle daemon honoring logind inhibitors.
The provider's command grants are optional. Without the matching `sh`
grants, managed timers stay off and native Caffeine remains usable. Without
native support or the exact fallback command, Caffeine is unavailable.

On Island, the cup in the status row toggles the same session request as
Settings → Power → Caffeine. The accent fill means it is enabled. Run
`mesh-shell action @island/dynamic-island caffeine-on` or `caffeine-off` to
set the state explicitly, or `caffeine` to toggle. Manual suspend and
critical battery actions remain independent.

## Observing processes

Declare an exact executable basename such as `process.observe:wf-recorder`.
Inside a yieldable callback, `mesh.processes("wf-recorder")` returns
`{ pids = {...}, truncated = boolean }` or `false` without the grant.
The host worker checks the same effective user and the basename of the Linux
`/proc/<pid>/exe` symlink. Results are sorted by PID. Scanning stops after
65,536 directory entries or 1,024 matches. Treat a truncated result as partial.
No command line, environment, executable path or control operation is exposed.

```luau
local watch
function start(self)
    local found = mesh.processes("wf-recorder")
    if found and found.pids[1] then
        watch = mesh.watch_process("wf-recorder", found.pids[1])
    end
end

function on_stream_event(self, event)
    if not watch or event.stream.id ~= watch.id then return end
    if event.type == "line" and event.line == "exited" then
        state.recording = false
    elseif event.type == "exited" then
        watch = nil
    end
end
```

Registration rechecks identity and returns `false` if the PID is missing,
mismatched or denied. The pidfd follows that process across PID reuse.
Closing the stream leaves the process running. The terminal stream event
describes the watch itself. Use the line record for an observed exit.
Call `mesh.processes` again to discover new processes. The bundled recorder
does this every 30 seconds and falls back to its existing `pgrep` grant
when the optional observation grant or a complete snapshot is unavailable.

## Cancellable work

After `start(self)` begins, providers can use
[`task.job` and task handles](../frontend/mesh-syntax.md#timers-and-tasks).
A job runs on the next dispatch and can yield for host operations. Poll its
latest progress and result from another callback. Cancellation discards future
resumptions and buffered publications. Already issued host operations can
still finish. Each provider owns how progress is projected into its service
state and declared interface events.

## Delivery and lifetime

Normal shell turns reap completed retired service/bridge task records and restart
timers. Retired backends remain owned until both tasks finish, preserving
authored stop hooks and the bounded shutdown join for tasks still running.

Subprocess streams register their process task and publish `started` before
workers can publish output, EOF, failures or exit. Queue overflow can still
drop records according to the bounded queue policy; it cannot move a handle
back to running after its terminal status.

`on_stream_event(self, event)` receives `started`, `line`, `eof`, `failed`,
`exited` and `overflow` records, with the owning handle in `event.stream`.
The line payload is `event.line`. Alternatively, define
`on_stream_batch(self, program, lines, id)` or `on_stream_line(self, program, line, id)`
and `on_stream_closed(self, program, success, id)`. The final argument is
the source handle's `id`. Compare it with the current handle to ignore queued
records from a source that closed before its replacement started.

A line or batch hook that returns `false` states that it left `state` unchanged:
the runtime then skips converting and comparing the whole state for that batch.
Return it for records the provider ignores when they arrive often. With
`on_stream_line`, the batch is skipped only when every line returned `false`.

Stream callbacks run as coroutines. They may use `task.sleep`, `mesh.exec`,
`mesh.read_file` and `mesh.socket_request`; commands and independent tasks can
continue while a callback waits. Later stream callbacks wait until the current
one completes. Adjacent legacy lines from the same handle form one ordered batch.
Only successful completion publishes a snapshot or buffered provider events.
Suspended callbacks and scheduled resumptions retain their own publications; failure or cancellation discards
them. Runtime callback budgets apply to each resumption, including its final
command result and state snapshot. Transient output charges are released when
the resumption ends; queued publications remain charged until consumed or
discarded. Standalone snapshot exports have their own callback budget scope.

Sources share the generation's stream admission, queue and byte budgets. Records
are limited to 64 KiB; source-specific bounds allow 512 PipeWire Node/Metadata
objects and 1,024 Wayland toplevel handles. PipeWire owns one native loop on a
blocking executor thread per admitted subscription; it does not occupy a D2 host
I/O worker. Other native sources wait through Tokio readiness.

`mesh.close_stream(handle)` requests cancellation of an owned stream and returns
whether cancellation was requested. A handle from another generation returns
`false`. Normal provider shutdown cancels and awaits every source. Dropping the
runtime also wakes native loop cancellation. No monitor subprocess is needed for
native subscriptions.

An overflow means consumers must resynchronize their domain state. Kernel inotify
overflow, route receive overflow/truncation, oversized records, connection loss,
and object-limit exhaustion fail the source. Scripts should use `exited` to start
a monitor or poll fallback, including when asynchronous registration fails.

`mesh.service.set_poll_interval(0)` disables periodic polling. Positive values
retain the 50 ms minimum. A provider may retain a slow safety poll while using
native events for prompt changes. `stop(self)` can also yield; teardown cancels
previous tasks and gives the stop hook a two-second deadline before cleanup.

A replacement of the same provider can start while its predecessor is
still running. Read `self.storage` in `start(self)` for the latest in-memory
values. Publish initial state promptly. Before the next poll after commit,
MESH adopts the outgoing generation's final document and merges your startup
edits by key. Keep independent values under separate top-level keys. A
conflicting edit from the active provider takes precedence and produces a
diagnostic. Cancelling the replacement discards its pending storage edits.
See [profile switching](../spec/01-module-system.md#53-shell-profiles-and-live-switching).

A provider that declares `demand: "consumers"` on its `implements` entry
polls only while its interface has consumers
([01 §5](../spec/01-module-system.md#5-providers-and-the-root-graph)). Its
sources keep delivering while it is idle, so `on_demand(self, false)` should
close them with `mesh.close_stream(handle)` and `on_demand(self, true)` should
reopen them; core requests a poll right after the hook. A stream closed this
way still reports its exit, so a provider that restarts monitors on exit
should ignore the close it requested.

A committed change to the provider’s settings namespace updates `mesh.config()`
in the running generation. An `on_poll(self)` handler runs once with the latest
settings, including when periodic polling is off. If a poll is suspended, it
finishes first. Providers without a poll handler can read the new settings in
their next command or event callback.

## D-Bus filters

`bus` is `"system"` or `"session"`. The filter requires `sender` and
`path_namespace`; optional `interface` and `member` narrow delivery. Names and
paths are validated using the D-Bus type system; arbitrary match-rule strings
are not accepted. For example:

```lua
state = { last_path = "" }
local source
function start(self)
    source = mesh.dbus_subscribe("system", {
        sender = "org.freedesktop.NetworkManager",
        path_namespace = "/org/freedesktop/NetworkManager",
        interface = "org.freedesktop.DBus.Properties",
        member = "PropertiesChanged",
    })
end

function on_stream_event(self, event)
    if not source or event.stream.id ~= source.id then return end
    if event.type == "line" then
        local signal = mesh.json.decode(event.line)
        state.last_path = signal.path
        -- Use the protocol fields to choose which domain state to refresh.
    elseif event.type == "exited" then
        mesh.service.set_poll_interval(5000)
    end
end
```

Signal records carry `path`, `interface`, `member`, `signature` and `body`.
The signature is zvariant's parsed body signature (multiple arguments are a
structure, such as `(su)`). Body entries use zvariant's JSON representation,
including each value's signature and value. Empty bodies are empty arrays.
D-Bus uses a bounded 64-message subscription queue before the shared stream queue.

## D-Bus method calls

`mesh.dbus_call(bus, call)` sends one method call and returns its reply. It
needs a `dbus.call:<bus>:<destination>:<interface>` grant matching the call;
`*` as the destination permits any bus name for that interface. A read-only
`dbus.read:<bus>:<destination>:<interface>` grant permits only
`org.freedesktop.DBus.Properties.Get`/`GetAll` whose first argument is that
interface, plus `org.freedesktop.DBus.Introspectable.Introspect`, at that
destination; UPower and NetworkManager read their state this way. `GetAll`
replies carry `body[1].value[<Property>].value`.

Calls from every provider share one connection per bus, so a burst of calls
does not pay for a connection each. Grants are still checked per call.

```lua
local reply = mesh.dbus_call("system", {
    destination = "org.freedesktop.UPower",
    path = "/org/freedesktop/UPower/devices/DisplayDevice",
    interface = "org.freedesktop.DBus.Properties",
    member = "Get",
    signature = "ss",
    args = { "org.freedesktop.UPower.Device", "Percentage" },
})
if reply.success then
    local percentage = reply.body[1].value.value
end
```

`signature` describes `args` and is omitted for a call without arguments.
Arguments map from Luau by type: integers for `y n q i u x t` (range-checked),
numbers for `d`, booleans, strings for `s o g`, arrays for `a…`, arrays of fields
for structures, and tables with string keys for dictionaries (integer and boolean
keys are written as strings). A variant argument is `{ signature = "s", value = … }`.
File descriptors are not supported. Malformed arguments fail without contacting
the bus. Values beyond 2^53 lose precision in Luau numbers.

The reply has `success`, `signature`, `body`, `error` and `error_name`. `body`
uses the same `{signature, value}` entries as signal records, so a reply value can
be passed back as a variant argument. A D-Bus error reply sets `error_name` (for
example `org.freedesktop.DBus.Error.UnknownMethod`); denied grants, connection
failures, the callback timeout and replies over the output limit set only `error`.

In a coroutine the call suspends on the bounded host worker pool like
`mesh.socket_request`; elsewhere it blocks the backend callback. Each call opens a
private bus connection, so it suits occasional reads and controls rather than
per-frame polling.

## Commands that take long

`mesh.exec` kills its child after 5 seconds. A command that waits on another
device passes its own deadline, up to two minutes:

```lua
local result = mesh.exec("nmcli", { "connection", "up", "id", name }, { timeout_ms = 100000 })
```

Commands, polls and signals keep running while the call is suspended. Prefer
`mesh.exec_stream` for a process with no natural end.

## Commands that read a secret

Every local process can read another's arguments, so pass secrets and private
text to a command through its input:

```lua
local result = mesh.exec("wl-copy", { "--type", "text/plain" }, { stdin = text })
```

This needs `exec.stdin:wl-copy:["--type","text/plain"]`; an `exec.argv` grant
does not cover it, and shells and interpreters are refused. Input is limited to
64 KiB. Do not return or log the command's error text without removing the
secret: tools often repeat their input.
[01 §7](../spec/01-module-system.md) has the full contract.

## HTTP requests

`mesh.http_request(spec)` requires `net.http` and a started backend. It yields
on the bounded host I/O workers inside a coroutine; synchronous callers retain
blocking behaviour with their frame clock paused. The request accepts `url`,
`method` (default `GET`), string `headers`, UTF-8 `body`, `timeout_ms` (default
15,000; 1–60,000), and `cache` (default `false`). Only HTTP/HTTPS URLs without
embedded credentials are accepted. TLS certificates are verified; requests starting with HTTPS cannot
redirect to HTTP. At most five redirects are followed, and the deadline includes
response-body reads. A redirect to another origin drops the request's headers
and is refused if it would resend a body; a public address may not redirect to
a loopback, private, link-local, carrier-grade NAT or multicast address, a name
without a dot, or a `.local`/`.lan`/`.internal` one. A public name, first or
redirected to, connects only to public addresses: if it resolves to local ones
alone, the request fails. Name a device on the local network by its address or
one of those local names. Behind an `HTTP_PROXY` that resolves names itself,
the proxy decides. Request bodies are limited to 1 MiB, with bounded URL and
header sizes.

```lua
local reply = mesh.http_request({ url = "https://example.org/status", timeout_ms = 10000 })
if reply.success then
    local status = mesh.json.decode(reply.body)
end
local image = mesh.http_request({ url = "https://example.org/art.png", cache = true })
-- image.path is a local file suitable for <image src>.
```

The result has `success`, `status`, `headers`, `body`, `path`, and `error`.
HTTP errors retain the status and text body; transport errors have status zero.
Ordinary bodies must be UTF-8 and fit the callback's JSON/output budgets.
`cache = true` is GET-only, reads at most 8 MiB, and returns a content-addressed
file under `$XDG_CACHE_HOME/mesh/http/<module hash>` (or `$HOME/.cache/...`),
with an empty body. Binary files are mode 0600; each module's disk cache is
bounded to 32 MiB and 128 files. Cached files may be evicted; consumers should
retain their current result, not an unbounded map of old paths. Failed HTTP
responses do not create cache entries. Weather, quotes and optional MPRIS remote
art use this API; none requires `curl`.

## D-Bus services

`mesh.dbus_serve(bus, spec)` owns one well-known name and exports one interface
at one object path. It needs a `dbus.own:<bus>:<name>` grant and returns a stream
handle, or `false` without the grant. The name is requested without queueing; a
name another client owns fails the stream (`replace = true` asks a current owner
that allows it to hand the name over). Stopping the stream releases the name.

```lua
local service
function start(self)
    service = mesh.dbus_serve("session", {
        name = "org.example.Echo",
        path = "/org/example/Echo",
        interface = "org.example.Echo",
        methods = { Echo = { ["in"] = "s", out = "s" } },
        signals = { Echoed = "s" },
    })
end

function on_stream_event(self, event)
    if not service or event.stream.id ~= service.id or event.type ~= "line" then return end
    local call = mesh.json.decode(event.line)
    local text = call.body[1].value
    mesh.dbus_reply(service, call.id, { text })
    mesh.dbus_emit(service, "Echoed", { text })
end
```

Each call to a declared method arrives as a `line` record with `type = "call"`,
`id`, `member`, `sender`, `signature` and `body` (the `{signature, value}` shape
used by signal records). The host rejects calls whose signature differs from
the declared `in` with `InvalidArgs`, answers `Introspect` (generated from the
spec) and `Ping`, and answers anything else with `UnknownMethod`.

`mesh.dbus_reply(handle, id, args)` encodes `args` against the method's `out`
signature; `mesh.dbus_reply_error(handle, id, error_name, message)` sends a D-Bus
error. Each call is answered once; one the provider leaves unanswered gets
`NoReply` after 25 seconds, and more than 64 unanswered calls are refused with
`LimitsExceeded`. `mesh.dbus_emit(handle, member, args)` emits a declared signal.
All three raise an error for malformed values and return `false` for a handle from
another generation. Arrays longer than 1,024 items cannot travel in a call
record. One whose items are all byte values (raw pixel data, for example) is
registered as an `application/octet-stream` [blob](#blobs) owned by the provider
and arrives as `{ blob = <handle>, len = <length> }`, which `mesh.blob.put`
accepts in place of bytes; any other arrives as `{ elided = <length> }`.

Service specs can also declare read-only properties as
`properties = { Enabled = { signature = "b", value = false } }`. The host
validates initial values, serves `Properties.Get`/`GetAll`, rejects `Set`, and
includes properties in introspection. `mesh.dbus_set_property(handle, name,
value)` validates the existing declared type, updates the value and emits
`PropertiesChanged` when it changes. A stale generation returns `false`.

For clients with dynamic bus names, `dbus.read:session:*:<interface>` authorizes
only that interface's property reads. `dbus.subscribe:session:*:<interface>`
authorizes filters with that exact interface and a concrete sender/path; it
does not grant unrestricted bus observation.

## StatusNotifier tray provider

`@mesh/status-notifier-tray` implements `mesh.tray` from
`@mesh/tray-interface`. Select it through normal provider bindings; it does not
add a tray surface or take over a running desktop watcher by default. It owns a
persistent host name, joins an existing KDE/freedesktop watcher when available,
and otherwise exports the corresponding watcher. Registration accepts service
names or a sender-relative object path. The provider publishes item metadata,
tracks item signals and bus-owner loss, retries watcher connections, and
forwards `activate`, `secondary_activate`, `context_menu` and `scroll` commands.
Menu-only items activate through `ContextMenu`. When the provider runs out of
signal subscriptions, it still accepts items and refreshes them every ten seconds.

Items expose semantic icon names (including attention and overlay names),
tooltip text, a menu object path and icon-theme path. A pixmap-only item
exposes `icon_pixmap`, a [blob](#blobs) of the pixmap closest to 32px (at most
512×512) in `image/x-mesh-argb32`; pass it to `<image src>`. Names are
preferred. Registration is bounded to 32 items, and published metadata is
bounded. In version 2.1, `menu_layout(id, parent)` asks the registered app
to prepare its DBusMenu and returns up to 128 visible entries for one level.
Start with parent zero and pass a submenu action ID to descend.
`menu_click(id, action)` delivers the selected action to the same application.
Glass uses these methods on right-click and from the tray list. If the root
menu is unavailable, Glass asks the app to show its own context menu. See the [StatusNotifier specification](https://specifications.freedesktop.org/status-notifier-item/latest-single/).

## Blobs

Image bytes do not travel in service state. A provider registers them with
`mesh.blob.put(bytes, mime, meta?)`, which returns a content-addressed handle,
`mesh-blob:sha256-<64 hex digits>`, and puts that handle in state. Contracts
type such fields `blob` (usually `blob?`); the shell rejects a value that is
not a well-formed handle. Consumers pass the handle to `<image src>`. The
renderer decodes and scales it on the resource worker, and only the elements
showing it repaint when it is ready.

```lua
local icon = mesh.blob.put(pixels, "image/x-mesh-argb32", { width = 32, height = 32 })
state = { items = { { id = "app", icon = icon } } }
```

`bytes` is a string, a `buffer`, an array of byte values (what D-Bus `ay`
decodes to), or a `{ blob = handle }` record the host registered (see
[D-Bus services](#d-bus-services)); the last gives the provider's own bytes a
format without copying them through Luau. Accepted types are `image/png`,
`image/jpeg`, `image/bmp`, and the raw layouts `image/x-mesh-argb32` (A, R, G, B
bytes, the StatusNotifier layout), `image/x-mesh-rgba8` and `image/x-mesh-rgb8`.
Raw layouts need `width` and `height` (1–4096) and take an optional row
`stride`. `application/octet-stream` is accepted but never displayed. A blob
holds at most 8 MiB and a provider at most 32 MiB; `put` raises an error past
either limit or for malformed bytes.

Lifetime follows published state. Each state snapshot pins exactly the handles
it references; a snapshot that references a handle this provider did not
register is rejected, so state never points at bytes that have not arrived. A
blob no snapshot references is released by the second publication after its
`put`, which leaves a callback time to register bytes before the state that
uses them. Stopping or restarting the provider releases all of its blobs.
The state the shell last accepted keeps its own blobs until the shell accepts a
replacement, so a snapshot the shell rejects, one the provider abandons, or a
restart cannot release bytes that consumers are still showing.
Rendered images stay in the raster cache after release, so a surface keeps
showing pixels it already painted until its state changes. Event payloads and
command results do not pin blobs.

## Live frames

A backend can publish pixels it already has using
`mesh.frame.publish(name, rgba, width, height)`. Publish the returned
`mesh-frame:…` handle in a service state field of type `frame` or `frame?`
and bind it to `<image src>`. Subsequent writes to that channel keep the same
handle. A component that drew the stream wakes for the next change and draws
the newest frame available when it can present.

```lua
function start(self)
    local rgba = buffer.fromstring("\255\0\0\255")
    state = { preview = mesh.frame.publish("preview", rgba, 1, 1) }
end

function on_poll(self)
    mesh.frame.publish("preview", { 0, 0, 255, 255 }, 1, 1)
end
```

```mesh
<template><image src={source.preview} alt="Live preview" /></template>
<script lang="luau">
local source = require("mesh.preview")
</script>
```

Pixels are tightly packed RGBA8 with straight alpha. The byte count must equal
width × height × 4. The API accepts a buffer, string, or byte array. Channel
names are 1 to 64 ASCII letters, digits, dashes, or underscores. Each frame is
at most 8 MiB with dimensions up to 4096 × 4096. A provider owns at most eight
channels and 32 MiB of frame storage. The process-wide frame storage limit is
128 MiB. Publishing a rejected frame leaves the last accepted image available.

Only the owning provider generation can advertise a channel in service
state. `mesh.frame.close(name)` retires a channel and wakes current viewers,
which show no frame until they receive a new handle. Stopping the provider
retires all its channels. This API accepts owned CPU pixels. Capturing windows,
camera streams, or compositor textures requires a separately authorized source.

### Window previews

For a window chosen by the user, a frontend root can require
[`mesh.capture`](../spec/01-module-system.md#window-capture) version 1.0.
Declare `service.capture.read`, `service.capture.control` and
`service.capture.stop`. Call `start()` from a button handler and observe
the phase for completion, cancellation or failure. Keep the image on
the same root and expose a stop button during selection as well as playback.

Island's Workspaces panel uses these three optional permissions. Choose
**Preview window**, then select one window in the system picker. The panel
shrinks so the picker stays usable. **Stop preview**, leaving Workspaces,
closing the panel or ending the stream restores the grid. A second user
action and picker choice are required for another preview.

```mesh
<template>
    <column>
        <button onclick={start} disabled={capture.active}><text>Choose window</text></button>
        <button onclick={stop} disabled={not capture.active}><text>Stop preview</text></button>
        {#if capture.frame}
            <image src={capture.frame} alt="Selected window" />
        {/if}
    </column>
</template>
<script lang="luau">
capture = require("mesh.capture")
function start() capture.start() end
function stop() capture.stop() end
</script>
```

## Other protocol records

PipeWire records have `event` and the registry object's `id`: `added`, `removed`,
`node-params` for subscribed Node Props, and `metadata`. Client connect/disconnect
noise is excluded. Providers read the relevant state after these invalidations;
records do not contain audio samples or implement volume policy.

Netlink supports route groups `link`, `ipv4-address`, `ipv6-address`,
`ipv4-route` and `ipv6-route`. At least one is required. Only kernel-originated
datagrams are accepted. `changed` is an invalidation, not a decoded network model.

Wayland currently supports `zwlr_foreign_toplevel_manager_v1` up to version 3.
Records have `event` and a connection-local `id`: `added`, `title`, `app-id`,
`state`, `done` and `closed`. Title/app-id values are strings; state values are
protocol enum numbers. `done` delimits a batch. Unsupported compositors fail
locally so providers can select compositor-specific socket or polling fallbacks.

`"workspace"` binds `ext_workspace_manager_v1` version 1. Records: `group-added`,
`group-workspace-enter`/`group-workspace-leave` (with `workspace`),
`group-removed`, `added`, `workspace-id`, `name`, `coordinates` (array),
`state` (bitfield: 1 active, 2 urgent, 4 hidden), `removed`, and a
manager-wide `done` that delimits each batch. At most 1,024 handles are
tracked per connection.

## Observing other services

A provider can react to another service without polling it. List the interface
in `mesh.uses.interfaces` or `optionalInterfaces`, take its
`service.<name>.read` capability, and define `on_service_event(self, event)`:

| `event.type` | Fields |
| --- | --- |
| `"state"` | `interface`, `state` (the whole state), `baseline` |
| `"event"` | `interface`, `name`, `payload` |

`baseline` is true for a state that says where things stand rather than what
just happened: the first one, the first after the service's provider changed,
and the first after its polling resumed. Compare other states with the previous
one to find the change.

Observing creates no demand, so a `"consumers"` provider that nothing shows
stays paused. States that arrive faster than the hook runs are replaced by the
newest; events keep their order, and past 64 waiting entries the oldest go. The hook runs one observation at a time, so
start slow work with `task.spawn`. An interface without the read capability is
not delivered.
