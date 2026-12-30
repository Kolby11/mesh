pub struct MeshApiEntry {
    /// Path after "mesh." (e.g. "state.set").
    pub path: &'static str,
    pub signature: &'static str,
    pub description: &'static str,
    /// Whether this API is only available in backend scripts.
    pub backend_only: bool,
}

impl MeshApiEntry {
    pub fn available_in(&self, provider: bool) -> bool {
        self.backend_only == provider || self.path.starts_with("json.") || self.path.starts_with("log.")
    }
}

pub const DEMAND_HOOK: &str = "on_demand(self, active)";
/// Frontend script globals for reactive values: `(name, signature, description)`.
pub const REACTIVE_GLOBALS: &[(&str, &str, &str)] = &[
    (
        "computed",
        "computed(fn: () -> T): Computed<T>",
        "A cached derived value. It runs when read and only after something it read changed: a global read by name, a service field, `props`, `settings`, the locale or another computed. Call a `local` computed to read it (`catalog()`); a computed stored in a global reads as its value in scripts, templates and `bind:this` parents, and cannot be assigned. Readers are notified only when the result changes as data.",
    ),
    (
        "effect",
        "effect(fn: (self) -> (() -> ())?): { cancel: () -> boolean }",
        "Run a side effect now and again whenever something it read changes. Return a cleanup function to run before the next run. Derive values with `computed` instead.",
    ),
];

pub const DEMAND_DESCRIPTION: &str = "For providers declaring `demand: \"consumers\"`, close sources when active becomes false. When active becomes true, core requests an immediate poll. Check `mesh.service.has_consumers()` in `start(self)` for the initial value.";

pub static SCRIPT_LIBRARY_ENTRIES: &[MeshApiEntry] = &[
    MeshApiEntry {
        path: "task.job",
        signature: "task.job(fn: (report, ...) -> T, ...): Job<T>",
        description: "Start on the next dispatch. Call report(fraction, message?) with progress from 0 to 1. job:poll() returns status, done, progress, message, result and error. job:cancel() drops future resumptions.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "task.now",
        signature: "task.now(): number",
        description: "Current Unix time in seconds, including the fractional second. Follows the held clock during a component test.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "task.delay",
        signature: "task.delay(ms: number, fn: () -> ()): Task",
        description: "Run once after the delay. A task handle exposes :pending(), :cancelled() and :cancel().",
        backend_only: false,
    },
    MeshApiEntry {
        path: "task.spawn",
        signature: "task.spawn(fn, ...): Task?",
        description: "Run immediately until return or suspension. Returns a task handle only while suspended.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "task.sleep",
        signature: "task.sleep(ms: number)",
        description: "Suspend the current coroutine. Even a zero delay resumes on a later dispatch.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "task.cancel",
        signature: "task.cancel(handle: Task?): boolean",
        description: "Cancel future resumptions of a pending task owned by this script.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "task.every",
        signature: "task.every(ms: number, fn, options?): Task",
        description: "Repeat a synchronous callback every 16 ms or longer. The optional align field accepts second or minute.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "module.event",
        signature: "module.event(name: string, schema: {[string]: string}): Event",
        description: "Declare a typed local module.events.Name channel before first use. Subscribe with :on(fn) and publish with :fire(payload).",
        backend_only: false,
    },
];

pub fn script_library_entries(provider: bool) -> impl Iterator<Item = &'static MeshApiEntry> {
    SCRIPT_LIBRARY_ENTRIES.iter().filter(move |entry| {
        !provider || (entry.path.starts_with("task.") && entry.path != "task.every")
    })
}

pub static MESH_API_ENTRIES: &[MeshApiEntry] = &[
    MeshApiEntry {
        path: "collection",
        signature: "mesh.collection(initial: {T}?): Collection<T>",
        description: "Reactive list. Read immutable snapshots with :values() inside computed or effect. Update with :append(item), :remove(index), :move(from, to), :replace(items) or :edit(fn).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "processes",
        signature: "mesh.processes(name: string): {pids: {number}, truncated: boolean} | false",
        description: "Asynchronously list same-user PIDs for an exact executable basename. Requires process.observe:<name>.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "watch_process",
        signature: "mesh.watch_process(name: string, pid: number): Stream | false",
        description: "Watch one same-user process by pidfd. The stream emits an exited line when the process ends. Requires process.observe:<name>.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "wayland_can_inhibit_idle",
        signature: "mesh.wayland_can_inhibit_idle(): boolean",
        description: "Whether this provider has wayland.inhibit_idle and the compositor supports idle inhibition.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "wayland_resume_idle_inhibition",
        signature: "mesh.wayland_resume_idle_inhibition(): boolean",
        description: "Opt in to restoring this provider's previous request within the current Wayland session. Returns the requested state. Requires wayland.inhibit_idle.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "wayland_inhibit_idle",
        signature: "mesh.wayland_inhibit_idle(enabled: boolean): boolean",
        description: "Set this provider's idle-inhibition request on mapped shell surfaces. Returns true if accepted. Requires wayland.inhibit_idle.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "json.decode",
        signature: "mesh.json.decode(source: string) -> any",
        description: "Decode up to 1 MiB of JSON. JSON null is mesh.json.null; invalid or overly nested input raises an error.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "json.null",
        signature: "mesh.json.null",
        description: "The JSON null sentinel, preserved in decoded objects and arrays.",
        backend_only: false,
    },
    // State
    MeshApiEntry {
        path: "state.set",
        signature: "mesh.state.set(key: string, value: any)",
        description: "Declare a reactive state variable. Sets a Lua global with `key` and registers it for template binding.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "state.get",
        signature: "mesh.state.get(key: string) -> any",
        description: "Read the current value of a state variable.",
        backend_only: false,
    },
    // Service proxy (frontend) — base interface + runtime-defined extras model
    //
    // Service proxies follow the base-interface-plus-runtime-extras model:
    //
    //   Guaranteed core state fields — documented in each interface's
    //   [[state_fields]] contract table. Read as plain field access:
    //     local audio = require("mesh.audio@>=1.0")
    //     local p = audio.percent   -- number (0.0–100.0)
    //     local m = audio.muted     -- boolean
    //
    //   Runtime-defined extras — additive fields emitted by richer providers
    //   (e.g. the NetworkManager provider emits `networks` and `source_module`
    //   in addition to the base contract fields). These are also read as plain
    //   field access but are not guaranteed by the portable base contract.
    //
    //   Mutating command methods — declared in [[methods]] of the interface
    //   contract and callable from frontend scripts:
    //     audio.volume_up()
    //     audio.set_volume("sink-1", 75)
    //     network.set_wifi_enabled(true)
    //
    //   There are no read-style helper methods (no default_output(), no
    //   connections(), no active_player()). State discovery always comes
    //   from emitted fields, never from callable read helpers.
    // Service (backend)
    MeshApiEntry {
        path: "service.emit",
        signature: "mesh.service.emit(data: table)",
        description: "Emit service state to all listening frontend modules. The table should include all guaranteed core state fields declared in [[state_fields]] of the interface contract, plus any additive runtime extras this provider exposes.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "service.emit_json",
        signature: "mesh.service.emit_json(value?)",
        description: "Emit service state from JSON text or a Lua table. If nil, emits the current command payload.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "service.emit_unavailable",
        signature: "mesh.service.emit_unavailable()",
        description: "Emit an unavailable signal — the service is not reachable.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "blob.put",
        signature: "mesh.blob.put(bytes: string | buffer | { number }, mime: string, meta: { width: number?, height: number?, stride: number? }?) -> string",
        description: "Register image bytes and return the `mesh-blob:sha256-…` handle to put in state instead of the bytes. `mime` is image/png, image/jpeg, image/bmp, or a raw layout (image/x-mesh-argb32, image/x-mesh-rgba8, image/x-mesh-rgb8) that needs width and height. A blob unreferenced by state is released at the second state publication after it was put; state may only reference blobs this provider registered.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "frame.publish",
        signature: "mesh.frame.publish(name: string, rgba: string | buffer | { number }, width: number, height: number) -> string",
        description: "Publish tightly packed RGBA8 pixels and get the stable frame handle for the channel.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "frame.close",
        signature: "mesh.frame.close(name: string) -> boolean",
        description: "Retire the named frame channel and notify its current viewers.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "service.set_poll_interval",
        signature: "mesh.service.set_poll_interval(ms: number)",
        description: "Set how often the backend module's poll cycle runs (in milliseconds).",
        backend_only: true,
    },
    MeshApiEntry {
        path: "service.has_consumers",
        signature: "mesh.service.has_consumers() -> boolean",
        description: "Whether the interface currently has demand. Always true unless the provider opts in. Use `on_demand(self, active)` to react when demand changes.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "service.payload",
        signature: "mesh.service.payload() -> table",
        description: "Get the current command payload sent by the shell or a frontend module.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "service.has_capability",
        signature: "mesh.service.has_capability(name: string) -> boolean",
        description: "Check a specific grant for this module. Available to Luau components from runtime revision 6.",
        backend_only: false,
    },
    // Health (backend)
    MeshApiEntry {
        path: "diagnostics.healthy",
        signature: "mesh.diagnostics.healthy()",
        description: "Report that this provider is working in full. Clears an earlier degraded or unavailable report.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "diagnostics.degraded",
        signature: "mesh.diagnostics.degraded(reason: string, details: { fix_suggestion: string?, features: {string}?, recoverable: boolean? }?)",
        description: "Report that this provider runs with something missing. `features` names what does not work and `fix_suggestion` tells the user what to do. Only a changed report is published; it ends when the provider restarts.",
        backend_only: true,
    },
    MeshApiEntry {
        path: "diagnostics.unavailable",
        signature: "mesh.diagnostics.unavailable(reason: string, details: { fix_suggestion: string?, features: {string}?, recoverable: boolean? }?)",
        description: "Report that this provider cannot do its job, for example because its daemon is down. Consumers see the interface's `health` event turn `unavailable`; call `mesh.diagnostics.healthy()` when it works again.",
        backend_only: true,
    },
    // Events
    MeshApiEntry {
        path: "events.publish",
        signature: "mesh.events.publish(event_name: string, data: table?)",
        description: "Broadcast an event to other modules. Call service methods on the proxy from `require(\"mesh.<service>\")`; publishing `mesh.<service>.<method>` raises an error.",
        backend_only: false,
    },
    // Theme
    MeshApiEntry {
        path: "theme.token",
        signature: "mesh.theme.token(name: string) -> string",
        description: "Resolve a theme token to its current value (e.g. a color hex string).",
        backend_only: false,
    },
    // Locale selection. Translation is module-scoped and is exposed through
    // `import("mesh.i18n", "t")`, not through the locale state API.
    MeshApiEntry {
        path: "locale.current",
        signature: "mesh.locale.current() -> string",
        description: "Read the active locale (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.is",
        signature: "mesh.locale.is(tag: string) -> boolean",
        description: "Match the active locale against a BCP 47 tag, ignoring case: sk matches sk-SK, but sk-SK does not match sk. Invalid tags raise an error. Requires locale.read.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.format_number",
        signature: "mesh.locale.format_number(value: number|string) -> string",
        description: "Format a decimal using the active locale (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.format_date",
        signature: "mesh.locale.format_date(timestamp: number|string, style?: string) -> string",
        description: "Format a Unix timestamp as a date in the local time zone with the active locale's CLDR patterns. Styles: short, medium, long, full, month_day, month_day_long (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.format_time",
        signature: "mesh.locale.format_time(timestamp: number|string, style?: string) -> string",
        description: "Format the local time of day of a Unix timestamp in the user's hour cycle, or the active locale's when none is set. Styles: short, medium (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.first_day",
        signature: "mesh.locale.first_day() -> \"monday\"|\"sunday\"|\"saturday\"",
        description: "The active first weekday in calendars, defaulting to Monday (requires locale.read).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.set_first_day",
        signature: "mesh.locale.set_first_day(day: \"monday\"|\"sunday\"|\"saturday\"|nil)",
        description: "Set the first calendar weekday or clear this preference to inherit it (requires locale.write).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.hour_cycle",
        signature: "mesh.locale.hour_cycle() -> \"h12\"|\"h23\"",
        description: "The effective hour cycle: the user's `shell.i18n.hour_cycle`, or the active locale's convention (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.set_hour_cycle",
        signature: "mesh.locale.set_hour_cycle(cycle: \"h12\"|\"h23\"|nil)",
        description: "Store the user's 12/24-hour preference, or clear it to follow the locale (requires the locale.write capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.format_weekday",
        signature: "mesh.locale.format_weekday(timestamp: number|string, style?: string) -> string",
        description: "Name the local weekday of a Unix timestamp in the active locale, in that locale's own casing. Styles: long (default), short (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.format_month",
        signature: "mesh.locale.format_month(timestamp: number|string, style?: string) -> string",
        description: "Name the local month of a Unix timestamp in the active locale's stand-alone form and casing. Styles: long (default), short (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.upper",
        signature: "mesh.locale.upper(text: string) -> string",
        description: "Upper-case text with Unicode case mapping for the active locale; string.upper only maps ASCII (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.lower",
        signature: "mesh.locale.lower(text: string) -> string",
        description: "Lower-case text with Unicode case mapping for the active locale; string.lower only maps ASCII (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.format_percent",
        signature: "mesh.locale.format_percent(value: number|string) -> string",
        description: "Format a value in percent units (55 is 55 %) with the active locale's symbols (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.format_duration",
        signature: "mesh.locale.format_duration(seconds: number) -> string",
        description: "Format a duration using the active locale (requires the locale.read capability).",
        backend_only: false,
    },
    MeshApiEntry {
        path: "locale.set",
        signature: "mesh.locale.set(locale: string)",
        description: "Request a locale change (requires the locale.write capability).",
        backend_only: false,
    },
    // UI
    MeshApiEntry {
        path: "ui.request_redraw",
        signature: "mesh.ui.request_redraw()",
        description: "Request an immediate repaint of the component.",
        backend_only: false,
    },
    // Exec (backend)
    MeshApiEntry {
        path: "exec",
        signature: "mesh.exec(program: string, args: {string}?, options: {locale: string?, stdin: string?, timeout_ms: number?}?) -> {success, stdout, stderr, code}",
        description: "Run an external program and return its output. The child runs in LC_ALL=C.UTF-8 unless options.locale names another locale (requires exec.locale). options.stdin is sent through a pipe and keeps a secret out of the arguments (requires an exec.stdin grant). options.timeout_ms (1-120000) replaces the default 5 second deadline.",
        backend_only: true,
    },
    // Log
    MeshApiEntry {
        path: "log.info",
        signature: "mesh.log.info(message: string)",
        description: "Log an info message to the shell diagnostics.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "log.warn",
        signature: "mesh.log.warn(message: string)",
        description: "Log a warning to the shell diagnostics.",
        backend_only: false,
    },
    MeshApiEntry {
        path: "log.error",
        signature: "mesh.log.error(message: string)",
        description: "Log an error to the shell diagnostics.",
        backend_only: false,
    },
];
