# Authoring ergonomics: making `.mesh` and provider code feel natural

**Status:** review, 2026-12-16. Nothing implemented. Read-only survey of the
docs, the December log and the shipped modules; no code was built or run, so
every "appears" below is from reading source, not from a test.
Continues [the 2026-10-10 authoring model review](2026-10-10-authoring-model.md):
most of that note has shipped (`effect`, `class:`/`style:`, `{#if}`, `task`,
typed proxies, `stateBinding`, hover intent, `mesh.shell`). This note measures
what authors still write by hand two months later.

**Backlog link:** not added yet. This file needs a line under "Authoring model"
in [`docs/BACKLOG.md`](../../../docs/BACKLOG.md), or the no-orphans rule deletes it.

## Summary

The primitives are mostly there. The friction that remains has three causes:

1. **Shipped features that shipped modules do not use.** `bind:value` has zero
   uses in 212 components. `stateBinding` covers 7 methods in 5 of 30
   interfaces. Contract `default`s exist on 1 field in 30 interfaces. Absent
   optional services already return an unavailable proxy, yet 50 files wrap
   `require` in `pcall`. Authors (people and agents) copy older modules, so the
   old shape keeps spreading.
2. **Three missing primitives**: a repeating timer / reactive clock, a derived
   value (`computed`), and typed handler arguments (frontend change payloads
   and backend command arguments).
3. **Diagnostics that do not point at the author's file.** A runtime error in
   any of a module's components is reported under the module id, with a line
   number relative to that component's `<script>` block.

Recommended order (§3): lints and codemod for cause 1, then `task.every` plus
a reactive clock, `computed`, typed change/command arguments, contract
defaults, file-and-line errors, state-preserving reload, and the test harness.
None of them needs new syntax except an optional brace form of `bind:`.

## 0. Method

- Read: `AGENTS.md`, spec 00 and 03, `docs/frontend/*.md`,
  `docs/modules/backend-events.md`, the backlog's "Authoring model" section,
  the 2026-10-10 note, and the 2026-12 log entries on effects, `{#x}`,
  callbacks, props, refs and proxies.
- Components read (19): `glass-bar` (`main`, `components/clock`),
  `glass-widgets` (`media-card`, `notes-card`), `quick-settings`,
  `app-launcher`, `settings/audio-page`, `tapedeck-deck`, `amber-status`,
  `zenith-bar`, `pocket-workspace/shade`, `phosphor-rail/volume`,
  `workbench-workspace/spirit-level`, `lock-screen`, `glass-notifications`,
  `media-pill` (TypeScript), and grep context from `paper-margin`,
  `paper-page` and `phosphor-rail`. Several were read script-only or in part.
- Backends read: `backlight-brightness` (full), `open-meteo-weather` and
  `mpris-media` (in part); the rest by grep.
- Counts: `grep -rE --include=*.mesh` over `modules/frontend` (212 files,
  47,070 lines, 19,477 of them inside `<script>`), and `--include=*.luau` over
  `modules/backend` (30 providers, 7,237 lines). "occ / files" below means
  matching lines / files containing a match. Patterns are regexes, so counts
  are close, not exact.

## 1. Friction catalogue

Ranked by how many files an author meets it in.

### F1. Declare a placeholder, then assign it in an `effect` (158 files)

| Pattern | occ | files |
| --- | --- | --- |
| Top-level public state declarations with a literal placeholder | 1,203 | 158 |
| `effect(function` | 284 | 130 |
| Public zero-argument functions (template helpers) | 414 | 131 |
| `local _ = dep` written only to register a dependency | 10 | 8 |
| Hand-written `revision` counters to chain effects | 46 | 8 |

The syntax guide says "templates and lexical helpers derive presentation",
but most shipped code uses `effect` as a derived-value mechanism: declare
`volume_label = "0%"`, then an effect assigns it. Each derived value is named
twice and has a placeholder that is wrong until the first run. Chaining needs
workarounds. `app-launcher/src/main.mesh` builds a `catalog` in one effect and
filters it in another, and since `catalog` is a `local` (not observed) it
publishes a `catalog_revision` counter "written from a local so this effect
does not read, and so depend on, the member it publishes". Effect order also
changes outcomes (the open `media-card` seek item in the backlog).

QML, Svelte (`$derived`), Solid (`createMemo`), Vue (`computed`) and Fusion
(`Computed`) all make the derived value the default and the side effect the
exception. MESH has only the exception.

### F2. Defensive code around typed service payloads (112 files)

| Pattern | occ | files |
| --- | --- | --- |
| `x or 0`, `or ""`, `or false`, `or {}` | 702 | 112 |
| `tostring(` | 428 | 89 |
| `== true` (of which `.available == true`: 164 / 82) | 290 | 94 |
| `type(x) == "…"` | 196 | 42 |
| `tonumber(` | 161 | 55 |
| `math.floor(x + 0.5)` | 59 | 28 |
| nested `math.max(…math.min(` clamps (plus 123 `math.clamp`) | 23 | 20 |

Proxies are typed and range-checked now (backlog D4: "validation,
ranges/defaults and `.d.luau` generation have shipped"), and
`absent_service_state` (`crates/core/runtime/scripting/src/context/proxy.rs`)
serves each field's contract `default` before the first publication. But only
one state field in all 30 interface manifests declares a `default`, so
`audio.percent` really is `nil` until the provider publishes, and
`audio.percent or 0` is correct, necessary code. `available == true` is the
same story: `available` is always a boolean on a proxy, so `== true` only
guards against the proxy variable itself being `nil` (F4).

`tostring` is mostly i18n: 132 of the 428 are inside `t("key", { value =
tostring(n) })`. `create_i18n_library`
(`context/runtime/helpers.rs`) already converts every parameter with
`lua_value_to_string`, so these look unnecessary. Check first that a whole
float still prints as `5` (the helper uses Rust's `f64::to_string`).

### F3. `local t = import("mesh.i18n", "t")` in 148 of 212 files

Every component that shows text repeats this line. `install_host_api`
(`context/runtime/host_api.rs`, the `has_locale_read` branch) already sets `t`
on the same table that receives `task`, `effect` and `refs`, with a comment
explaining templates need it. So the import appears redundant, but no shipped
script relies on the global, so it is untested. `settings/components/audio-page`
shows the secondary cost: it imports `raw_t` and wraps it because a missing key
renders a `!!` marker.

### F4. Optional-service ceremony (82 files)

| Pattern | occ | files |
| --- | --- | --- |
| `pcall(require, "mesh.…")` | 55 | 50 |
| `if not ok then svc = nil end` | 31 | 28 |
| a local `optional(name)` helper, copied | 17 | 17 |
| `svc ~= nil and svc.available` | 67 | 33 |

`install_interface_imports` gives an interface listed under
`uses.optionalInterfaces` (or one with a contract and no installed provider) a
proxy that reads `available = false`; it does not raise. `require` still raises
for an undeclared interface, a denied capability, or an installed provider that
cannot serve the version. So for a declared optional interface the `pcall`, the
`nil` branch and every later `svc ~= nil and` are dead code. The 2026-10-10
note listed this; the runtime fix shipped, the modules did not follow, and
there is no diagnostic telling an author the `pcall` is unnecessary.

### F5. Clock and timer loops (57 files)

| Pattern | occ | files |
| --- | --- | --- |
| `task.spawn(` / `task.sleep(` | 70 / 70 | 57 / 55 |
| `while true do` inside a spawned task | 52 | 52 |
| minute alignment `task.sleep((60 - os.time() % 60) * 1000)` | 38 | 38 |
| `pcall(os.date, …)` | 31 | 24 |
| `os.time()` | 101 | 57 |
| `%02d:%02d` duration formatting, re-implemented | 22 | 21 |
| generation counters to supersede a task | 21 | 3 |
| `if h then h:cancel() end` / `task.cancel(h)` | 19 | 10 |

A quarter of all components hand-write the same infinite loop. It has a
recorded failure: on 2026-12-15 an error escaping `tick()` ended the Glass
clock's loop and froze the clock, and the fix was a `pcall` inside the loop in
that one file. The other 51 loops are still one error away from stopping
silently. `media-card` needs a `ticking` flag to avoid spawning the loop twice;
`lock-screen` needs `shake_generation` and `wait_generation` to supersede
earlier tasks.

JavaScript components have `mesh.every(ms, fn)` and `mesh.after(ms, fn)`.
Luau, the primary language, has only `task.delay`, `task.spawn` and
`task.sleep`.

### F6. Row tables and per-domain presentation logic (79 files)

| Pattern | occ | files |
| --- | --- | --- |
| `rows[#rows + 1] = {…}` / `table.insert` | 448 | 79 |
| `for … in wm.workspaces` (occupied/active list) | 20 | 20 |
| Wi-Fi signal icon thresholds | 29 | 13 |
| volume icon thresholds outside `@mesh/volume-presentation` | 10 | 7 |
| `string.sub(icon, 1, 1) == "/"` (path vs icon name) | 6 | 5 |

`amber-status` and `tapedeck-deck` contain the same 20-line workspace list
derivation almost verbatim; 18 more files have a variant. This is the "domain
models" item (step 4) of
[the module system rethink](2026-12-16-module-system-rethink.md) and is not
re-proposed here; §2 only notes which proposals shrink it.

### F7. Change handlers do not know what they receive (44 files)

| Pattern | occ | files |
| --- | --- | --- |
| `type(value) == "table" and value.value or value` | 16 | 15 |
| `tonumber(value…)` in a handler | 32 | 17 |
| `event_value` / `change_value` helpers | 3 | 3 |
| `value={x}` + `oninput`/`onchange` pairs | 61 `value={` | 44 |
| `bind:value` / `bind:checked` | **0** | **0** |
| slider `value="{x}"` (quoted) vs `value={x}` | 7 vs 20+ | 5 vs 13+ |

Spec 03 says `onchange` "receives the selected option value" and typed values,
yet 15 files defend against receiving an event table, then `tonumber` and clamp
a slider value whose `min`/`max` the element already enforces. Either the
payload really differs by path (pointer, keyboard, `refs:click()`), or it did
once and the defence was copied. Both are author-facing uncertainty.

Two-way binding shipped in October and nothing uses it. Likely reasons:
its value is a quoted variable *name* (`bind:value="query"`) where every other
dynamic attribute takes `{expr}`; it rejects table paths and loop items, which
is where settings pages need it; and no shipped module shows it. The slider
quoting footgun (recorded 2026-06-22: unquoted `value={expr}` never painted) is
presumably fixed since 13 files now use the unquoted form, but both spellings
remain in the tree and the syntax guide's own example still uses the quoted one.

### F8. Optimistic set-then-reconcile (7 files, large per file)

`pending_`/`dragging`/`drag_value` bookkeeping: 99 lines in 7 files.
`media-card` spends about 60 lines on `seek_dragging`, `pending_seek`,
`seek_timeout` and `seek_track`. `quick-settings` and `settings/audio-page`
call `sync_volume(val, false)` before `audio.set_volume(...)` although
`set_volume` declares a `stateBinding`, so the proxy already shows the value at
once; the manual write is redundant there. It is *not* redundant for
`media.seek` (spec 01 says a continuously advancing value must not declare a
binding), and that case has no helper at all. `stateBinding` is declared on 7
methods in 5 interfaces (`audio` 3, `brightness`, `network`, `wm`,
`notifications` 1 each).

### F9. `pcall` around host calls that raise (67 files)

`pcall(` appears 123 times in 67 files: `pcall(require` 55, `pcall(os.date` 31,
`pcall(mesh.shell.…` 26 in 23 files. `mesh.shell.*` raises on a missing
capability or bad argument, so a button that toggles Settings in a shell
without the Settings surface needs a `pcall` or it reports a handler error.
`os.date` raised on POSIX conversions until `install_os_date`
(`scripting/src/policy.rs`) expanded them, so most of the 31 are now historical.

### F10. Errors do not name the file

`ScriptContext` loads each component's script with
`.set_name(&self.module_id)` (`context/runtime/context.rs`), template
expressions under `=mesh:template-expression` (`context/runtime/vm.rs`), and
backends under their module id (`backend/runtime.rs`). A runtime error in
`settings/src/components/prefs-page.mesh` is therefore reported as
`[string "@mesh/settings"]:412:`, where 412 counts from the `<script>` tag of
one of that module's six component files, not named. A failing `{expr}` has no
location at all. Compile-time diagnostics (props, `prop()`, selectors,
callback attributes) already carry spans, so the gap is runtime only.

Related silent failures in the log: comparing a whole state table with a
string (`lock.state == "locked"`, always false, 7 components, "found by
reading"); a parent setting an `expose = false` prop left Tapedeck's deck
unmounted with only a catalog WARN; a module hot-reloaded onto an older binary
called a missing `mesh.locale.upper` and froze a clock.

### F11. Backend providers (30 files)

| Pattern | occ | files |
| --- | --- | --- |
| `function on_command_x(self)` | 86 | 26 |
| `mesh.service.payload()` | 60 | 18 |
| `return { ok = …, error = … }` | 102 | 26 |
| `result.success` checks after `mesh.exec` (82 calls) | 126 | 28 |
| `mesh.service.set_poll_interval` | 73 | 28 |
| `tonumber(` | 106 | 22 |
| `state = { … }` whole-table replacement | 67 | 29 |
| `on_stream_batch/line/closed` global hooks | 38 | 21 |
| `[module-name]` log prefix helpers | 14 | 11 |

All 86 command handlers take only `self`. The contract declares
`set_volume(device_id: string, percent: float)`, the consumer calls
`audio.set_volume("default", 40)`, and the provider then reads
`mesh.service.payload().percent` from ambient state and `tonumber`s it. Streams
are demultiplexed by comparing a `program` string in one global hook
(`if program ~= "playerctl" then return end`). Polling is one module-wide
interval that providers retune (`FALLBACK_POLL_MS` / `SAFETY_POLL_MS` in
`backlight-brightness`).

### F12. Things a Svelte/Vue/Solid/QML author would not expect

- `local` state is not reactive and non-`local` is public *and* reactive. A
  private reactive value does not exist; neither does a public constant (hence
  `REEL_PATH` as a mutable public global in `tapedeck-deck`).
- No CSS specificity; base element rules must precede class rules (recorded
  project lesson, 2026-12-13). No descendant selectors (backlog).
- A table global held through an earlier alias is not tracked on replacement.
- Functions cannot be props; a callback must be named `on` + ASCII letters.
- `refs.x` geometry is from the previous frame; focusing a just-rendered
  element needs `task.spawn` + `task.sleep(60)` (8 occurrences in 6 files).
- `<props>` is Luau table syntax but not Luau (no expressions).
- Luau and JS/TS components have different APIs for the same things
  (`require` vs `mesh.use`, `task.delay` vs `mesh.after`, reactive globals vs
  an explicit `model`, no `effect` in JS, no `saveState` in Luau).

## 2. Proposals

Cost: S = days, one crate; M = one to two weeks, two or three crates; L = more.
"Syntax" says whether the proposal needs anything beyond a host API and plain
Luau.

### P1. Lints and a codemod for patterns the runtime already made unnecessary

The cheapest change, and it stops the old shapes from being copied into every
new shell.

Before (`workbench-workspace/src/components/spirit-level.mesh`):

```luau
local t = import("mesh.i18n", "t")
local ok, audio = pcall(require, "mesh.audio")
if not ok then audio = nil end

effect(function()
    ready = audio ~= nil and audio.available == true
    muted = ready and audio.muted == true
    ...
    tape_text = t("level.tape", { value = tostring(percent) })
```

After, with no runtime change:

```luau
local audio = require("mesh.audio")

effect(function()
    ready = audio.available
    muted = ready and audio.muted
    ...
    tape_text = t("level.tape", { value = percent })
```

- **Change:** LSP and `mesh-shell doctor` warnings, each with a quick fix:
  `pcall(require, "<iface>")` where the manifest lists the interface in
  `uses.interfaces` or `uses.optionalInterfaces`; `svc ~= nil and` on such a
  proxy; `import("mesh.i18n", "t")` when `locale.read` is granted (after a test
  proves the script sees the global); `tostring(` directly inside a `t()`
  parameter table; `value="{x}"` on a slider; a `value={x}` + `oninput={fn}`
  pair whose handler only assigns `x` (suggest `bind:value`); comparing
  `svc.state` with a scalar. Files: `crates/tools/lsp/src/analyzer/script.rs`,
  `analyzer/template.rs`, `diagnostics.rs`; the script AST is already parsed
  with `full_moon` for imports. Then run the fixes over `modules/frontend`.
- **Cost:** S for the lints, S for the sweep. **Risk:** low; the sweep needs
  the headless harness per shell because 50 files change. The `t` global must
  be covered by a scripting test first. **Syntax:** none.
- **Removes:** about 55 + 31 + 17×4 + 148 + 132 lines, and the `nil` branches
  that follow them, across about 150 files.

### P2. `task.every` and a reactive clock

Before (`glass-bar/src/components/clock.mesh`):

```luau
effect(function()
    local _ = settings_service and settings_service.namespaces
    tick()
end)
task.spawn(function()
    while true do
        task.sleep(1000)
        -- A failing tick reports and skips one second; uncaught, it would end this loop and freeze the clock.
        local ok, problem = pcall(tick)
        if not ok then
            mesh.log.warn("clock tick failed: " .. tostring(problem))
        end
    end
end)
```

After, option A (a repeating task, mirrors the JS `mesh.every`):

```luau
effect(tick)
task.every(1000, tick)
```

After, option B (time as a tracked read, the QML/Solid shape). `lock-screen`
today:

```luau
clock_now = os.time()
task.spawn(function()
    while true do
        task.sleep((60 - os.time() % 60) * 1000)
        clock_now = os.time()
    end
end)
function timeText() return mesh.locale.format_time(clock_now) end
```

becomes

```luau
function timeText() return mesh.locale.format_time(mesh.clock.minute) end
```

`mesh.clock.second` / `.minute` / `.hour` / `.day` read as the current Unix
time truncated to that unit. Reading one inside an effect or template
expression records a dependency; the runtime wakes at the next boundary and
invalidates only those readers. Nothing reads it, nothing wakes.

- **Change:** A: `task.every(ms, fn, { align = "second" | "minute" }?)` in
  `context/runtime/tasks.rs` beside `task.delay`. It re-queues itself after
  each run, a failing run is reported as a handler error and the next run still
  happens (the 2026-12-15 freeze cannot recur), minimum 16 ms as in JS,
  counts once against the 256-task limit, returns the usual handle. B: a
  `clock` table on `mesh` in `host_api.rs` whose `__index` records the unit in
  the effect/expression read set (`context/runtime/effects.rs`, the member-read
  recording in `vm.rs`), plus one aligned deadline per unit per context fed
  into `next_task_deadline`. The shell already merges task deadlines into its
  event loop. Tests can drive both with the existing `ManualClock`
  (`scripting/src/clock.rs`).
- **Cost:** A is S; B is M. **Risk:** A low. B must coalesce wakeups across
  the 38 clocks of a shell (one timer per unit per surface, not per reader) and
  must stay off hidden surfaces (the backlog already notes hidden surfaces run
  effects on every update). **Syntax:** none.
- **Removes:** 52 `while true` loops, 38 minute-alignment lines, the
  generation counters in `lock-screen`, the `ticking` flag in `media-card`.
  Also fixes backlog item `d9_glass_clock_tick_p90_ms` measuring ticks that
  change nothing, since a second-aligned tick always changes.
- **Recommendation:** ship A first (it also covers non-clock polling such as
  `AGE_REFRESH_MS` in `glass-notifications`), then B.

### P3. `computed`: derived public values

Before (`app-launcher/src/main.mesh`, abridged):

```luau
filtered = {}
count_label = ""
has_results = false
local catalog = {}
local revision = 0
catalog_revision = 0

effect(function()
    local rows = {}
    for _, app in apps_service.installed or {} do rows[#rows + 1] = row(app) end
    catalog = rows
    -- Written from a local so this effect does not read, and so depend on,
    -- the member it publishes.
    revision += 1
    catalog_revision = revision
end)

effect(function()
    local _ = catalog_revision
    local needle = string.lower(query)
    local list = {}
    for _, entry in catalog do
        if needle == "" or string.find(entry.key, needle, 1, true) then
            list[#list + 1] = entry.row
        end
    end
    filtered = list
    has_results = #list > 0
    count_label = tostring(#list)
end)
```

After:

```luau
local catalog = computed(function()
    local rows = {}
    for _, app in apps_service.installed or {} do rows[#rows + 1] = row(app) end
    return rows
end)

filtered = computed(function()
    local needle = string.lower(query)
    local list = {}
    for _, entry in catalog() do
        if needle == "" or string.find(entry.key, needle, 1, true) then
            list[#list + 1] = entry.row
        end
    end
    return list
end)
```

with `{#if #filtered > 0}` and `{#filtered}` in the template instead of
`has_results` and `count_label`.

Semantics: `computed(fn)` returns a handle. Calling it (`catalog()`) returns
the cached value and records a dependency, so a `local` computed is a private
reactive value (F12). Assigning a handle to a global makes the global read as
the *value* to templates, `bind:this` readers and effects; scripts can also
read the global by name. It recomputes lazily when a recorded input changed and
it is read; it notifies readers only if the result differs as data. Writing to
a computed global is an error naming the computed. No ordering between
computeds exists to get wrong, because evaluation is pull-based.

- **Change:** `context/runtime/effects.rs` already has the read-set recorder
  (`EffectInputs`) and the compound-global `__index` interception added on
  2026-12-15. A computed is an effect whose callback result is stored and whose
  dirtiness is checked on read; the public-global case lives in
  `context/runtime/state.rs` / `sync.rs` so `sync_state_from_lua` publishes the
  value, not the handle. The binding patch path needs the computed listed as
  the member a template expression read (`vm.rs` member-read tables). LSP:
  type a computed global as its return type (`analyzer/script.rs`).
- **Cost:** M. **Risk:** medium. It touches state sync and the binding index;
  the cycle guard must report "computed X reads itself through Y" instead of
  the eight-round settle error; data-equality on large tables has a cost, so
  measure on the launcher catalog (the backlog's effect-cost item applies).
  **Syntax:** none; `computed` is a host function like `effect`.
- **Alternative considered:** rely on template helper functions only (the
  current guidance). They already work and 414 exist, but they recompute per
  reader per frame, cannot be chained without recomputation, and are not
  visible through `bind:this` as values. Keep them for cheap formatting;
  `computed` is for lists and anything read more than once.
- **Removes:** the placeholder half of roughly 1,200 declarations over time,
  all 46 `revision` lines and the 10 `local _ =` lines; resolves the class of
  bug behind the open effect-order item without needing its root cause.

### P4. Typed change payloads, and `bind:` that reads like every other binding

Before (`glass-widgets/src/components/notes-card.mesh`):

```xml
<input class="notes-input" value={draft} oninput={onDraft} onkeydown={onDraftKey} ... />
```
```luau
function onDraft(value)
    draft = tostring(type(value) == "table" and value.value or value or "")
end
```

After:

```xml
<input class="notes-input" bind:value={draft} onkeydown={onDraftKey} ... />
```

Before (`quick-settings/src/main.mesh`):

```luau
local function change_value(event)
    if type(event) == "table" then return event.value end
    return event
end
function onVolumeChange(event)
    local val = math.max(0, math.min(100, math.floor(tonumber(change_value(event)) or 0)))
    sync_volume(val, false)
    if audio and type(audio.set_volume) == "function" then
        audio.set_volume("default", val)
    end
end
```

After (with P1 and the existing `stateBinding`):

```luau
function onVolumeChange(percent)
    audio.set_volume("default", percent)
end
```

- **Change, part 1 (contract):** state in spec 03 and enforce in the dispatch
  path that `oninput`/`onchange`/`onrelease` call `fn(value, event)` where
  `value` is a string for text inputs, a number already clamped to `min`/`max`
  and snapped to `step` for sliders, a boolean for checkbox/switch, the option
  value for select. Find which path (if any) still passes a table first:
  `crates/core/ui/interaction` and the handler-call marshalling in
  `context/runtime/callbacks.rs`. Add one scripting test per element.
- **Part 2 (binding):** accept `bind:value={name}` as the spelling, keeping
  the quoted form valid; accept table-field targets (`bind:value={form.name}`,
  `bind:checked={row.enabled}` inside a keyed `{#for}`), lowered to a generated
  assignment closure in the owning scope. Files:
  `crates/core/ui/component/src/parser/markup.rs` and `handler.rs`,
  `crates/core/frontend/compiler/src/bindings.rs`. Table targets rely on the
  existing in-place-edit tracking of table globals.
- **Cost:** part 1 S, part 2 M. **Risk:** part 1 is a behaviour pin, low.
  Loop-item targets interact with keyed-list patching (two-way bindings in a
  loop body currently force the rebuild path); ship variable and table-path
  targets first, loop items after. **Syntax:** `bind:x={target}` is a second
  spelling of shipped syntax, justified by consistency with every other
  attribute; no new construct.
- **Removes:** 16 unwrap lines, 3 helpers, most of the 32 `tonumber(value)`,
  and one handler function per plain text field (about 25).

### P5. Contract defaults, and `stateBinding` where it applies

Before (`phosphor-rail/src/volume.mesh`):

```luau
effect(function()
    ready = audio ~= nil and audio.available == true
    level = ready and math.clamp(math.floor((audio.percent or 0) + 0.5), 0, 100) or 0
    muted = ready and audio.muted == true
    level_label = ready and string.format("%d%%", level) or "--"
end)
```

After, with `"percent": { "type": "float", "minimum": 0, "maximum": 100,
"default": 0 }` and `"muted": { "type": "boolean", "default": false }` in
`modules/interfaces/audio/module.json`, plus P1 and P3:

```luau
level_label = computed(function()
    return audio.available and mesh.locale.format_percent(audio.percent) or "--"
end)
```

and the template binds `value={audio.percent}` and `aria-pressed={audio.muted}`
directly.

- **Change:** data, not code. Give every scalar state field in the 30
  interface manifests a `default` (the mechanism is `absent_service_state` in
  `context/proxy.rs`; spec 01 already says dropping a default is breaking and
  adding one is additive). Add a `doctor` warning for a required scalar state
  field without one, in the contract compile in
  `crates/core/extension/service/src/contract.rs`. List fields default to `[]`.
  Then declare `stateBinding` on the exactly-confirmable setters that lack it
  (review each: `brightness.set` has one; candidates include
  `power-profile`, `idle`, `input`, `display`, `notifications` DND) and delete
  the consumers' manual pre-writes.
- **Rounding:** 59 `math.floor(x + 0.5)` exist because `percent` is a float.
  Either type it `int` in a 2.0 of the contract, or leave it and use
  `mesh.locale.format_percent` (35 uses already). Recommendation: the latter;
  no contract break.
- **Cost:** S per interface, M overall with the consumer sweep. **Risk:** a
  default hides "not yet published" unless authors check `available`; the
  after-code keeps that check. **Syntax:** none.
- **Removes:** most of the 702 `or <literal>` fallbacks over time and the
  redundant optimistic writes in `quick-settings`, `settings/audio-page`,
  `amber-status`, `pocket`, `prism`, `kiln`, `sorbet`, `switchyard`.

### P6. A pending-value helper for commands a `stateBinding` cannot cover

`media-card`'s seek (about 60 lines: `seek_dragging`, `pending_seek`,
`seek_timeout`, `seek_track`, `commit_seek`, `onSeekStart/onSeek/onSeekRelease`)
and the two glass sliders in `settings/appearance-page` (`onchange` previews,
`onrelease` commits) are the same shape: show the user's value while they drag
and until the provider's observation agrees or a timeout passes.

After:

```luau
local seek = mesh.pending({
    read = position_now,                 -- the provider-owned observation
    commit = function(target) media.seek(target) end,
    settled = function(actual, target) return math.abs(actual - target) <= 2 end,
    timeout = 2500,
    reset_on = function() return track_key() end,   -- drop it when this changes
})
```
```xml
<slider value={seek.value} max={length}
        onpointerdown={seek.begin} onchange={seek.preview} onrelease={seek.commit} />
```

- **Change:** a pure-Luau library module (`modules/libraries/`, like
  `@mesh/volume-presentation`) built on `computed`, `effect` and `task.delay`.
  No core change after P3.
- **Cost:** S after P3. **Risk:** low; it is ordinary module code and
  `media-card`'s existing seek tests define the behaviour. **Syntax:** none.
- **Removes:** about 60 lines in `media-card`, 30 in `glass-dashboard/player`
  and `glass-bar/music-panel`, the release/commit pairs in `appearance-page`.
- This is the remaining half of the backlog's "optimistic pending values"
  line; the other half (`stateBinding`) has shipped and that line should be
  reworded when this lands.

### P7. Errors that name the file, line and expression

Before (reported today, by reading the chunk naming):

```
[string "@mesh/settings"]:412: attempt to index nil with 'props'
```

After:

```
modules/frontend/settings/src/components/prefs-page.mesh:689: attempt to index nil with 'props'
  in handler onRowToggle (onchange on <switch>, line 131)
```

- **Change:** (1) name script chunks `@<module-relative path>` and prepend
  the `<script>` block's line offset as blank lines before compiling, so Luau's
  own line numbers are file lines. The parser has the block span
  (`crates/core/ui/component/src/parser/script.rs`); the chunk is named in
  `context/runtime/context.rs` and cached by source in
  `policy::cached_bytecode` (the padded source is the cache key, so no
  collision). (2) Carry each template expression's source span from
  `crates/core/ui/expression` into the runtime expression table and attach
  `file:line:col` plus the expression text when one fails (`vm.rs`,
  `template.rs`). (3) Same chunk naming for backends
  (`backend/runtime.rs`). (4) Diagnostics for the silent cases in F10.
  **Done (2026-12):** an attribute the element contract and the core property
  vocabulary (`prop.rs`) do not declare is a compile error at the attribute's
  span (`UnsupportedElementAttribute`, also an LSP error), and reading an absent
  top-level `mesh.*` member raises naming the member, file and line
  (`rawget(mesh, "name")` probes). Setting an undeclared or `expose = false`
  prop on a component was already a compile error. **Still open:** comparing a
  proxy `state` table to a scalar (lint, P1), and the "this shell binary
  predates `mesh.locale.upper`; restart it" message for a member inside the
  module's declared `apiVersion`.
- **Cost:** (1) and (3) S; (2) M; (4) S each (the unsettable-prop and missing-member halves are done). **Risk:** low. Tests that
  assert error strings need updating. The inspector and `ScriptDiagnostic`
  gain a `path` and `line`. **Syntax:** none.

### P8. Typed command arguments and scoped helpers for providers

Before (`mpris-media/src/main.luau`):

```luau
function on_command_seek(self)
    local position = tonumber(mesh.service.payload().position)
    if position == nil or position < 0 then
        return { ok = false, error = "invalid position" }
    end
    return control(self, { "position", string.format("%.3f", position) })
end
```

After:

```luau
function on_command_seek(self, position)
    return control(self, { "position", string.format("%.3f", position) })
end
```

Before (`backlight-brightness/src/main.luau`, stream handling):

```luau
local watch_program = nil
function start(self)
    ...
    local started = mesh.watch_path(path)
    if started then watch_program = started.program ... end
end
function on_stream_batch(self, program, _lines)
    if program == watch_program then refresh_state(self) end
end
function on_stream_closed(self, program, _success)
    if program == watch_program then ... end
end
```

After:

```luau
function start(self)
    ...
    local watch = mesh.watch_path(path)
    if watch then
        watch:on_batch(function() refresh_state(self) end)
        watch:on_close(function() mesh.service.set_poll_interval(FALLBACK_POLL_MS) end)
    end
end
```

- **Change:** pass the contract's declared arguments positionally after `self`
  when invoking `on_command_<name>`; the command payload is already validated
  against the signature before dispatch, so range and type checks in the
  provider go away. `mesh.service.payload()` keeps working. Returning nothing
  means `{ ok = true }`; `error("message")` inside a command means
  `{ ok = false, error = message }`. Stream functions return a handle with
  `on_batch`/`on_line`/`on_close`/`close`; the global hooks remain as the
  fallback for handles with no callback. `self.log` prefixes the module name.
  Files: `crates/core/runtime/scripting/src/backend/runtime.rs` (command
  dispatch near the `current_payload` assignments, the stream line adapter),
  `backend/task_io.rs`; the `luau-provider` generator in
  `crates/core/extension/service/src/generator.rs` should emit the typed
  signatures; LSP `analyzer/script.rs` backend completions.
- **Cost:** M. **Risk:** low for arguments (additive). Per-handle stream
  callbacks must respect the generation-owned stream lifecycle in
  `docs/modules/backend-events.md` (a replaced source's queued events must not
  reach the new handle; the trailing stream id added on 2026-12-12 gives the
  key). **Syntax:** none.
- **Removes:** 60 `payload()` reads, most of 106 `tonumber`, 14 log helpers,
  8 `program ==` comparisons, a large share of the 102 `return { ok = … }`.

### P9. Reload that keeps component state

Editing a style or a template line in a running shell resets every component
on that surface to its script defaults: the open popover closes, the typed
query clears, the selected Settings page goes back to the first. JS components
have `saveState()`/`restoreState()`; Luau has nothing.

- **Change:** on a hot reload where only `<template>` or `<style>` changed
  (the source index already fingerprints blocks separately enough to tell:
  spec 03 §0.1), keep the Luau environment and re-run nothing. When `<script>`
  changed, snapshot the instance's public data globals, run the new script,
  then re-assign each snapshot value whose global still exists with the same
  Luau type and was a plain data value; computed globals and functions are
  skipped. Opt out per global is unnecessary if the rule is "same name, same
  type". Files: `crates/core/frontend/runtime/src/component/` reload path,
  `context/runtime/lifecycle.rs` (`assign_global` exists),
  `context/runtime/state.rs`.
- **Cost:** style/template-only reload S to M (depends on how the reload
  snapshot is keyed today); script reload with carry-over M. **Risk:** medium:
  stale state after a script edit can mask bugs, so limit it to the
  development watcher path and log one line listing what was carried. Profile
  switches and restarts must not use it. **Syntax:** none.

### P10. Component tests authors can run

The backlog already has "author-facing component test harness after SH-08"
(in the untitled list at the top of `docs/BACKLOG.md`). The pieces exist: `mesh-shell types --target
luau-mock` generates a mock provider per contract; `ManualClock` holds time;
`PreviewExpressionEvaluator` evaluates templates without capabilities; the
`test-support` feature mounts isolated fixtures. What is missing is a Luau
surface and a command.

```luau
-- modules/frontend/app-launcher/tests/filter.test.luau
local test = require("mesh.test")
test("typing filters the grid", function(h)
    local launcher = h.mount("src/main.mesh", {
        services = { ["mesh.apps"] = { installed = { { id = "a", name = "Alpha" }, { id = "b", name = "Beta" } } } },
    })
    launcher.find("search-input"):type("be")
    h.expect(launcher.all("list-item")).count(1)
    h.expect(launcher.calls("mesh.apps")).empty()
    launcher.find("list-item"):click()
    h.expect(launcher.calls("mesh.apps")[1]).equals({ "activate", "b" })
end)
```

- **Change:** `mesh-shell test <module>` in `crates/tools/cli`, a `mesh.test`
  host library that drives `mesh-core-frontend-runtime` with `test-support`,
  queries by role/`ref`/accessible name through the semantic tree (the same
  model as automation IPC, spec 11), `h.advance(ms)` over `ManualClock`.
- **Cost:** L. **Risk:** the harness API becomes a public contract; keep it to
  mount, find, act, expect, advance, service state and recorded calls.
  **Syntax:** none. Depends on SH-08 per the backlog.

### P11. LSP: what is still missing

Shipped already: proxy member completion and hover from contracts, `props.*`
and `prop()` completion, imported component attributes, backend host API,
manifest schema. Missing, in the order authors would feel it:

1. The P1 lints with quick fixes.
2. Luau type checking of `<script>` against the generated `.d.luau` proxy
   types, so `lock.state == "locked"` is an error at edit time. Investigate
   running `luau-analyze` (or the `luau-lsp` type checker) over a virtual
   document that prepends the declarations; `analyzer/script.rs` today is
   completion-oriented.
3. Completion of `var(--…)` tokens scoped to the active theme and the
   module's own `mesh.theme.tokens`, with resolved colour in hover
   (`analyzer/style.rs`, `knowledge/css.rs`).
4. Go-to-definition from a template identifier to the script declaration and
   from `<Child attr=…>` to the child's `<props>` entry (`definition.rs`).
5. Template-side diagnostics for an identifier no script global, loop local or
   host binding defines (a typo renders `nil` silently today).

- **Cost:** 1 S, 2 L (unknown integration), 3 S, 4 S, 5 M. **Syntax:** none.

### P12. Smaller host additions

Each is S, plain host API, no syntax:

- `mesh.shell.*` returns `false, reason` for an unknown or absent surface
  instead of raising; capability denial and malformed arguments still raise.
  Removes 26 `pcall(mesh.shell.…)`. File: `context/runtime/shell_api.rs`.
- `mesh.locale.format_duration(seconds, style?)` (`"clock"` gives `03:41`,
  `1:02:07`). Removes 21 private `clock()` helpers. Belongs with the "host
  standard library" backlog item.
- `mesh.locale.format_time(ts, { hour_cycle = … })` is already an open backlog
  item; it would let `glass-bar/clock` drop `os.date` and its `pcall` wrapper.
- `task.defer(fn)`: run after the next paint, when `refs` geometry and
  presence are current. Replaces `task.spawn` + `task.sleep(60)` before
  `refs[name]:focus()` (8 occurrences), which is a guess at a frame time.
- `mesh.icon.is_path(value)` or, better, let `<icon name=…>` accept an
  absolute path so the path/name split (6 files plus every
  `icon_path`/`icon_name` row pair) disappears. Check spec 05 before choosing.
- A missing translation key in development renders the key and logs once with
  file and line; `audio-page`'s `raw_t` wrapper exists to avoid the `!!` marker.

### P13. Considered and not recommended

- **Signals with explicit getters/setters** (Solid `createSignal`, Fusion
  `Value`): contradicts "plain Luau data in script state"; the global-write
  tracking already gives the same reactivity without wrappers.
- **QML-style `states`/`transitions` blocks:** `class:` plus CSS transitions
  and `{#if}` cover the shipped uses; no module shows a state machine that
  needs more.
- **A `{#let name = expr}` template block or `$:` labels:** new syntax for
  what `computed` and helper functions do.
- **Private reactive `local`s via compiler rewriting:** changes Luau
  semantics. `local x = computed(...)` and calling `x()` covers the derived
  case; a private *writable* reactive value stays a non-`local` with a module
  prefix until someone shows it hurts.
- **Numeric `{#for i = 1, n}`:** would remove some row tables (tapedeck's
  meters, amber's cells) but those rows also carry labels and flags; domain
  models (module rethink step 4) remove more.

## 3. Prioritized plan

Each step ships alone. "Simplifies" lists shipped modules with the largest
visible reduction, not every file touched.

| # | Step | Proposals | Cost | Simplifies |
| --- | --- | --- | --- | --- |
| 1 | Lints with quick fixes, then one sweep of `modules/frontend`; scripting test that a script sees global `t` | P1 | S + S | every shell; largest in `workbench-workspace`, `phosphor-rail`, `tapedeck-deck`, `amber-status`, `paper-*`, `settings/*` (about 150 files) |
| 2 | `task.every` with error isolation and alignment | P2 A | S | 52 files with loops: all clocks (`glass-bar/clock`, `zenith-bar`, `amber-status`, `pocket/shade`, `lock-screen`, `nocturne-moon`, `ledger`, `spool`, `kiln`), `media-card`, `glass-notifications` |
| 3 | File-and-line runtime errors for scripts, template expressions and backends; compile error for unsettable props | P7 (1)–(3), (4) except the proxy-comparison lint and the stale-binary message | S–M | every multi-component module; most in `settings` (six files under one chunk name), `glass-bar`, `glass-widgets` |
| 4 | Contract defaults for all interfaces, doctor warning, `stateBinding` review, consumer sweep | P5 | M | every service consumer; `quick-settings`, `settings/audio-page`, `phosphor-rail/volume`, the eight volume/brightness popovers |
| 5 | Pin change-handler payload types; `bind:value={x}` spelling and table-path targets | P4 | S + M | `notes-card`, `paper-page`, `draftboard-table`, `phosphor-rail/launcher`, `pocket/launcher`, `settings/keyboard-page`, all slider handlers |
| 6 | `computed` | P3 | M | `app-launcher`, `amber-status`, `tapedeck-deck`, `prose-shell` (15 effects), `ledger-workspace`, `settings/prefs-page` |
| 7 | Typed command arguments, stream handles, `self.log` for providers; regenerate the provider template | P8 | M | all 26 providers with commands; most in `hyprland-wm`, `hyprland-config`, `pipewire-audio`, `nmcli-network-details`, `mpris-media` |
| 8 | Reactive clock (`mesh.clock.*`); `mesh.pending` library; state-preserving reload | P2 B, P6, P9 | M each | clocks become one-liners; `media-card`, `glass-dashboard/player`, `glass-bar/music-panel`, `settings/appearance-page`; every authoring session |

After these: P10 (test harness, behind SH-08) and P11.2 (type checking), both L.

Steps 1, 2 and 3 are independent of each other and of the rest. Step 6 is
easier to adopt after 4 (fewer fallbacks inside each computed). Step 8's
`mesh.pending` requires 6. The module rethink's domain models (its step 4)
should be written after 4 and 6 here, so the models are small `computed`
tables over defaulted fields and not 20-line effects.

Every sweep changes many modules at once. Run each in a worktree (the live
shell hot-reloads the main checkout), check each affected shell in
`tools/headless-shell`, and diff `real_surfaces` failures against a stashed
baseline, per the project's recorded lessons.

## 4. Open questions for the owner

1. **Is `t` meant to be a script global?** It is installed for templates.
   *Recommendation:* yes, document it, and lint the import away. If not, the
   alternative is to leave 148 import lines.
2. **Timer API name and home: `task.every` or `mesh.every`?** JS uses
   `mesh.every`/`mesh.after`; Luau uses `task.delay`. *Recommendation:*
   `task.every` in Luau (same library, same handle type as `task.delay`), and
   accept the cross-language difference since JS has no `task` library. Do not
   add both.
3. **Should a computed global read as a value or a handle?**
   *Recommendation:* value when stored in a global (templates and parents see
   plain data), callable handle when `local`. The cost is one rule to explain;
   the alternative (`filtered()` everywhere, including templates) is the Solid
   shape and less "plain Luau".
4. **Is it acceptable to add defaults to every contract field?** It changes
   what consumers read before the first publication from `nil` to the default.
   *Recommendation:* yes for scalars and lists; keep `nil` only where "unknown"
   is meaningful (for example `power.time_remaining_minutes`), marked optional (`T?`)
   in the contract.
5. **Do `onchange` handlers ever legitimately receive a table today?** If a
   path does (keyboard step, `refs:click()`, a JS bridge), is that a bug?
   *Recommendation:* treat it as a bug, pin `fn(value, event)`.
6. **`bind:value="name"` vs `bind:value={name}`:** keep both, or deprecate the
   quoted form? *Recommendation:* accept both for one release, have the
   formatter rewrite to braces, then reject the quoted form (the project's
   no-backward-compat rule), since nothing shipped uses it.
7. **State-preserving reload: default or opt-in?** *Recommendation:* default
   on the development watcher for template/style-only edits (no semantic
   risk); script-edit carry-over behind a `mesh-shell` development flag until
   it has been lived with.
8. **Should `mesh.shell.show_surface` on an absent surface stop raising?**
   *Recommendation:* yes, return `false, reason`; a shell without Settings is a
   valid composition, not a programming error. Capability denial keeps raising.
9. **Backend command arguments positional or a typed table?**
   *Recommendation:* positional, matching the contract signature and the
   consumer's call; `mesh.service.payload()` stays for the named form.
10. **Luau/JS parity:** should JS get `effect`/`computed` and Luau get
    `saveState`, or do the two stay deliberately different?
    *Recommendation:* do not chase parity now. Luau is the primary authoring
    language and backend-provider language; 14 of 212 components are JS/TS.
    Revisit when the undecided language question in spec 00 §7 is settled.
