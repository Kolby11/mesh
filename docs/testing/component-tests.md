# Component tests

A module can carry tests for its components in `tests/**/*.test.luau`. Run
them with:

```bash
mesh-shell test                          # the module in the current directory; at the repo root, every module with tests/
mesh-shell test modules/frontend/volume-widget
mesh-shell test @mesh/volume-widget      # a module id from the root graph
mesh-shell test . --filter mute          # tests whose name contains "mute"
mesh-shell test . --json                 # machine-readable results
```

Each test prints `ok` or `FAIL` with its time; a failure shows the file and
line of the failed expectation. The command exits 1 when any test fails.

The module is mounted from a root graph: `MESH_MODULE_GRAPH_PATH` when set,
else the `config/module.json` of the checkout holding the working directory,
so running from a git worktree tests that worktree's modules. A module
directory must be the one that graph installs; a copy the graph does not
install is refused rather than tested against the original's sources. A
directory holding only `tests/` runs those tests against the installed
module.

With a separate `mesh.installDir` (runtime revision 8), component tests
and profile checks stage the installed modules in a private configuration.
They use the active generation for managed packages, retain local forks
and verify the copied files against their reviewed digests. The private
shell applies the original package lock and trust policy. A remount reuses
that private copy. Edits to a managed package's working tree become visible
after an approved update.

## What a test runs against

Every `h.mount()` builds a private headless shell: the real module graph,
compiler, theme, locale, icons and capability grants, with the module under
test as the only root. Nothing touches the running desktop or your settings:

- **No backends.** Provider modules never start. Every interface the shell
  does not provide itself is served by a stand-in whose state you set with
  `h.service` and whose calls you read with `ui:calls`. Interfaces the shell
  provides (`mesh.settings`, `mesh.theme`, `mesh.packages`, …) are the real
  ones over a private settings file. Supplying state for a shell service
  explicitly in `h.mount({ services = ... })` or `h.service` switches that
  interface to a recording stand-in for the mount. For example, seed
  `mesh.packages` before testing a restart button. The stand-in records
  the authorized call without restarting the shell. `mesh.auth-agent` and `mesh.automation`
  are stand-ins all the same, so a test can give their dialogs a request; typing
  a password shows nothing there, because no real request holds it.
  `service:supports(feature)` answers for the provider the graph selects; an
  interface the module uses optionally has one only when the root graph's
  `mesh.providers` names it.
- **Held time.** The clock does not move unless the test calls
  `h.advance(ms)`, which runs `task.delay`/`task.every` callbacks,
  transitions and animations frame by frame. `os.time()`, `os.date()`,
  JavaScript's `Date.now()` and `new Date()` read the same held clock;
  `h.now()` returns it in seconds, for timestamps a service publishes.
- **Semantic input.** Tests find elements by `ref`, role, accessible name,
  text, class or tag, and act on them the way `refs.<name>` actions do: a
  click goes through the same dispatch as a pointer release, focus moves
  real keyboard focus.

The module must be part of the root graph (`mesh-shell list`). A
component-only module mounts as a root of its own; it has no placement, so
geometry reflects its intrinsic size.

## Writing a test

```luau
local test = require("mesh.test")

test("clicking mutes through the audio service", function(h)
    local ui = h.mount({ services = { ["mesh.audio"] = { percent = 42, muted = false } } })
    ui:find({ ref = "volumeButton" }):click()
    local calls = ui:calls("mesh.audio")
    h.expect(calls).count(1)
    h.expect(calls[1].method).equals("set_muted")
end)
```

A test file may `require` only `"mesh.test"` and the libraries its module provides (`mesh.provides.libraries`), such as `require("@mesh/settings/arrange")`. Each test gets a fresh shell.

### `h` — the harness

| Call | Does |
| --- | --- |
| `h.mount(options?)` | Mounts the module and returns `ui`. Options: `services` (initial stand-in state per interface), `props` (the module's global props), `settings` (private profile settings, e.g. `{ shell = { i18n = { locale = "sk" } } }`), `theme` (theme module id), `icons` (icon pack chain; defaults to the module's `mesh.uses.resources.icons`), `output` (`{ width, height }` of the output the surface is on, 1920×1080 by default; `@container` queries see it until the surface is measured, after which they see the surface's own size, as in a running shell), `connector` (the output's connector name, which scripts read as `surface.output`; `"TEST-1"` by default), `safe_area` (`{ top, right, bottom, left }` logical pixels other surfaces reserve on the output; the module's own exclusive zone adds to them in `surface.safe_area`, and `surface.work_area` is the rest), `width` (logical width the compositor answers the surface's configure with; a surface that spans its width, like a bar, lays out at it so `@container (max-width)` rules apply, a fit-content surface ignores it; without `width`, a root that fills its output, or a side rail that leaves its height to the compositor, gets the output's space less `safe_area` and its margins), `scale` (the compositor's preferred scale, 0.5 to 4; screenshots are that many times the logical size), `entrypoint`. |
| `h.remount(options?)` | Unmounts the module and mounts it in a new shell that keeps `self.storage` and held time, as a shell restart does, and returns the new `ui`. Without `options` it repeats the last mount's. Stand-in state, replies and recorded calls start over. |
| `h.service(interface, state)` | Merges `state` into the stand-in's state and publishes it. A completed call to a method whose contract declares a `stateBinding` also updates the bound field (from the argument, or toggled), as the shell's optimistic path does for a real provider. Fields you never set read their contract defaults; `available` is `true` once the stand-in has published. To remove a field, set it to `h.none` (a Luau table cannot hold `nil`). |
| `h.emit(interface, event, payload)` | Delivers an interface event. |
| `h.reply(interface, method, result)` | Answers later calls of that method with `result` instead of `{ ok = true }`. |
| `h.health(module_id, report)` | Sets what an installed module reports about its own health, as its provider would through `mesh.diagnostics`: `{ state = "healthy" \| "degraded" \| "unavailable", reason?, fix_suggestion?, degraded_features?, recoverable? }`. The real `mesh.diagnostics` then lists it under `modules`. |
| `h.advance(ms)` | Moves held time forward, rendering each 16 ms frame. |
| `h.expect(value)` | Starts an expectation (below). |

### Testing embedded components

Use `h.mount({ fixture = "picker.mesh" })` for a component that needs
slots, handlers or list data from a parent. Put that parent in
`tests/picker.mesh` and import the actual component with a local
`require("../src/main.mesh")`. The fixture becomes the root of this
private mount. It uses the tested module's declared dependencies,
capabilities and resources. No public component export or installed
manifest change is needed.

The fixture path is relative to the installed module's `tests/`
directory. It must name a regular `.mesh` file. Parent traversal, absolute
paths and symbolic links are rejected. Choose either `fixture` or
`entrypoint`. A parameterless `h.remount()` repeats the same mount.
Use `h.remount({})` to return to the default component.

### `ui` — the mounted surface

| Call | Returns |
| --- | --- |
| `ui:text()` | Every displayed `<text>` content, in document order. |
| `ui:find(query)` | The one matching element; fails when none or several match. |
| `ui:query(query)` | The one matching element or `nil`; fails when several match. |
| `ui:all(query)` | Every matching element. |
| `ui:calls(interface?)` | Service calls in order, to stand-ins and to the shell's own services alike: `{ interface, method, args, status }`. `status` is `completed`, `queued` (a shell-provided call still in flight), or the rejection the shell applied (`capability_denied`, `invalid_service_command_payload`, …): stand-ins never bypass the capability and contract checks. |
| `ui:surface_requests(action?)` | The `show_surface` / `hide_surface` / `toggle_surface` requests the shell applied, in order: `{ action = "show" \| "hide" \| "toggle", surface }`, with `surface` as the request named it. Pass an action to filter. |
| `ui:hide()`, `ui:show()` | Hide or show the mounted surface through the shell, keeping the component, services and clock. Advance time for any transition. While hidden, queries see the last painted frame. Show the surface to check how it reopens. |
| `ui:accessibility_issues(options?)` | Accessibility defects of the surface and its open child surfaces as they are now: `{ rule, severity, key, tag, attribute?, element?, message }`, `severity` `error` or `hint` ([rules](../spec/09-accessibility.md#6-diagnostics)). `{ keyboard = true }` also tabs through the surface once, which moves the focus and lets 700 ms pass per stop. |
| `ui:diagnostics()` | Active diagnostics of the module: `{ code, severity, message }`. |
| `ui:press(key, mods?)` | Presses and releases `key` on the surface's focused element, through the shell's real keyboard path. `key` is a DOM key name (`Enter`, `Tab`, `Escape`, `ArrowDown`, `a`); `mods` is `{ ctrl, shift, alt }`. |
| `ui:type(text)` | Delivers `text` as committed text input to the focused element, as an input method does; `oninput` fires. |
| `ui:hover(x, y, surface?)`, `ui:tap(x, y, surface?)`, `ui:wheel(x, y, dy, dx?, surface?)`, `ui:leave(surface?)` | Real pointer input at surface coordinates (the space of `rect`): a move, a primary-button press and release, a wheel turn (positive `dy` scrolls up, as in `onscroll` events) or the pointer leaving the surface. They go through hit testing, hover state, `open-on="hover"` and click-opened popovers, unlike `el:click()`, which activates the element directly. `surface` names a child surface (see `ui:popups()`) and the coordinates are then its own. |
| `ui:drag(x0, y0, x1, y1, steps?, surface?)` | A primary-button drag from the first point to the second in `steps` moves (4 by default); `el:drag_by(dx, dy, steps?)` starts at the element's centre. |
| `ui:popups()` | The component's child surfaces, `{ surface, node_key, kind, closing }`: promoted popovers, tooltips and windows. A popover is a child surface only while open (click or hover its trigger first). |

A query is a table of fields that must all match, or a string as shorthand
for `{ name = "…" }`:

| Field | Matches |
| --- | --- |
| `ref` | The element's `ref` attribute. |
| `role` | Its semantic role: `button`, `slider`, `text-input`, `checkbox`, …; ARIA spellings such as `img` and `textbox` match too |
| `name` | Its exact [published accessible name](../spec/09-accessibility.md), including labels resolved through `aria-labelledby`. A container uses its authored name. An unnamed popover takes its trigger's name. Read `attrs["aria-label"]` to check the attribute itself. |
| `text` | A `<text>` element whose content contains the string. |
| `class`, `tag`, `key` | A class, the tag, or the element's runtime key. |
| `hidden = true` | Also elements that are hidden or not displayed. |

### Popovers

A `<popover>` the shell promotes (every one, in the headless shell) is an
`xdg_popup` child surface; so are tooltips and nodes that overflow the surface
(the carousel's edge cards). Open a popover as a user does: `trigger:tap()` for
`open-on="click"`, `trigger:hover()` for `open-on="hover"`; a tap runs the
frames the popup needs, so it can be read straight after. A press acts on the
geometry the surface has at that moment, so let entrance animations finish
first (`h.advance(1000)` after mounting a bar whose pill animates in).

Queries and `ui:text()` see the tree with each child surface's content in
place of the parent's hidden copy of it, in authored order. An element inside
a child surface has `surface` set to the child's id and a `rect` in that
surface's coordinates (shadow padding included), so `el:tap()`, `el:hover()`
and `el:wheel()` deliver pointer input to the child surface at the translated
point, as the compositor would. `el:click()` and the key actions find the
element by key as always. `ui:screenshot(path, surface)` and
`ui:expect_image(path, { surface = … })` capture the child's own buffer; the
parent's screenshot does not contain it, because the compositor composites
popups.

```luau
ui:find({ class = "island-trigger" }):tap()
ui:find({ role = "button", name = "Next track" }):tap()
h.expect(ui:calls("mesh.media")[1].method).equals("next")
```

### Elements

An element is a snapshot: `key`, `tag`, `role`, `name`, `text`, `classes`,
`ref`, `rect` (`{ x, y, width, height }` in logical surface coordinates after
ancestor scrolling), `visible`, `opacity` (0 to 1: the element's own times its
ancestors', so a dimmed disabled control reads lower than an enabled one),
`focusable`, `focused`, `disabled`, `checked`, `expanded`, `selected`,
`pressed`, `value` and `attrs`. Masked inputs omit `value`, `attrs.value` and
the ARIA value attributes `aria-valuenow` and `aria-valuetext`. Find the element
again after an action to read new state. Actions: `el:click()` (runs `onclick` or the item's activation; on a native `<switch>` or `<checkbox>` it also takes the focus, as a press does), `el:focus()`, `el:blur()`, `el:press(key,
mods?)` and `el:type(text)` (focus it, then as `ui:press`/`ui:type`), `el:set_value(v)`
(like assigning `refs.x.value`, it fires no `oninput`), `el:scroll_to(top,
left?)`, `el:scroll_into_view()`, and the pointer at the element's centre:
`el:hover()`, `el:tap()`, `el:wheel(dy, dx?)`.
These actions use the current location. After scrolling, find the element
again to read its updated rectangle. Each child surface starts its own
coordinate space, independent of scrolling above its trigger.

### Measuring the work an action causes

`ui:measure(label, fn, { runs = 10, warmup = 2 })` calls `fn` `warmup +
runs` times. Before each call it lets the surface settle; after it, it
renders until the surface is idle again and records what the shell did for
this surface in between. `fn` must be repeatable: toggle a value rather than
set it once. It returns, and `mesh-shell test` prints, the spread of each
metric across the measured runs as `{ min, median, max }`:

| Field | Is |
| --- | --- |
| `frames` | Frames the surface rendered. |
| `render_ms` | Shell time rendering the surface: script effects, build, style, layout and paint. |
| `stages_ms.<stage>` | Time per stage (`tree_build`, `style_restyle`, `layout`, `retained_display_list_update`, `paint`, …); a stage that took no measurable time is absent. |
| `visits` | Nodes examined over all passes. |
| `node_visits.<pass>` | Nodes examined per pass (`layout_producer`, `restyle_scan`, `binding_patch`, …); a pass that examined nothing is absent. |

```luau
test("a level change repaints without rebuilding the widget", function(h)
    local ui = h.mount({ services = { ["mesh.audio"] = { percent = 42 } } })
    local level = 42
    local m = ui:measure("level change", function()
        level = if level == 42 then 43 else 42
        h.service("mesh.audio", { percent = level })
    end)
    h.expect(m.frames.max).equals(1)
    h.expect(m.stages_ms.tree_build).equals(nil)
end)
```

Budget counts (frames, visits, which stages ran) rather than milliseconds:
counts are the same on every machine and in debug and release builds, while
times are only comparable on one machine and build. Times are what to read
when a count changes.

### Pixels

`ui:screenshot(path)` writes the surface's last painted frame as a PNG.
`ui:expect_image(path, { tolerance = 2, max_diff_ratio = 0 })` compares the
frame with the reference image at `path`:

- When the reference does not exist yet, it is written and the check passes;
  commit it with the test. Use `require_reference = true` in CI to fail
  when a reference is missing. An explicit `--update-images` can still
  create it. `max_diff_ratio` must be finite and between 0 and 1 inclusive.
- A pixel differs when any channel (straight-alpha RGBA) differs by more
  than `tolerance`; the check fails when more than `max_diff_ratio` of the
  pixels differ, or the size changed. The failing frame is written next to
  the reference as `<name>.actual.png`, and the message says how many
  pixels differ.
- `mesh-shell test --update-images` rewrites every reference it reaches.

References are limited to 32 megapixels. The harness skips symbolic links
when collecting tests and rejects them in image paths. It writes complete
PNGs by atomic replacement. Paths are relative to the module directory, e.g.
`tests/images/muted.png`. Frames are rendered on the CPU (at the mount's `scale`, 1 by default), so they
are stable on one machine. In the Nix dev shell, `mesh-shell test` uses
`MESH_TEST_FONTCONFIG_FILE` to include DejaVu Sans for the Settings accent
fixtures. Unset the variable to use the host font inventory. Text still
depends on font and rasterizer versions, so prefer
images of icons, shapes and colors, and assert text with `ui:text()`.

### Expectations

`h.expect(v)` returns an object whose checks raise an error naming both
values: `equals(x)` (deep), `differs(x)`, `contains(x)` (substring, or a list
item, or a list item containing the substring), `lacks(x)`, `count(n)`,
`exists()`, `missing()`, `truthy()`, `falsy()`, `above(n)`, `below(n)`,
`matches(pattern)`. Checks chain: `h.expect(name).contains("42").lacks("%%")`.
