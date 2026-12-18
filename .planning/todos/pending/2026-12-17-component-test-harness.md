# Component tests authors can run (`mesh-shell test`)

Backlog: "Component test harness" in `docs/BACKLOG.md`. Origin: authoring
ergonomics P10 (`2026-12-16-authoring-ergonomics.md`) and the 2026-10-27 audit's
"reusable component scenarios" proposal. SH-08 (the frontend runtime crate) has
landed, so the harness is no longer blocked.

## What an author writes

`tests/*.test.luau` inside a module:

```luau
local test = require("mesh.test")

test("muting asks the provider", function(h)
    local ui = h.mount({
        size = { 360, 120 },
        services = { ["mesh.audio"] = { percent = 42, muted = false } },
    })
    h.expect(ui:text()).contains("42%")
    ui:find({ name = "Mute" }):click()
    h.expect(ui:calls("mesh.audio")[1].method).equals("set_muted")
    h.service("mesh.audio", { muted = true })
    h.advance(300)
    h.expect(ui:find({ name = "Unmute" })).exists()
end)
```

and runs `mesh-shell test modules/frontend/volume-widget` (or a module id).
Output: one line per test, a summary, exit 1 on any failure; `--json` for
tools, `--filter <text>` to pick tests.

## How it runs

- **Real shell, no backends.** The harness builds a `Shell` with the testing
  presentation engine over a private config directory: a copy of the active
  root graph (its `modulesDir` re-pointed at the real modules), isolated
  settings and state, and a one-root profile mounting the module under test.
  Discovery, graph resolution, the compiler, theme, locale, icons and
  capability grants are the shipped paths. Backend providers are never spawned.
- **Stand-in services.** `h.service(name, state)` merges into a stand-in state
  that starts from the contract defaults and is delivered as an ordinary service
  update. Service calls the component makes are taken out of its request stream,
  recorded for `ui:calls`, and answered with the method's contract result
  (`{ ok = true }` when it declares none), or with `h.reply(name, method, value)`.
- **Time.** The harness holds a `ManualClock` on its thread; `h.advance(ms)`
  moves it, runs due tasks and ticks, and renders. Nothing reads wall time.
- **Input.** Semantic targeting only, as in spec 11 §4.1: `find` resolves
  `{ ref, role, name, text, class, key }` against the last tree, and
  `click`/`focus`/`set_value` route through the component's element-action
  path (`synthesize_click`, real focus transfer). The public
  `ShellComponent::apply_element_action(node_key, action, args)` added for this
  is the same entry the automation IPC needs.
- **Assertions.** `h.expect(v)` with `equals`, `contains`, `count`, `exists`,
  `truthy`, `falsy`; `ui:text()`, `ui:diagnostics()`, element `text`, `role`,
  `name`, `rect`, `attrs`. A failed expectation raises an error with the
  values; the runner reports the test's own source line.

Test scripts run in their own Luau VM (mlua), not in the component's realm, so a
test cannot reach component internals: it sees what a user or a provider sees.

## Stages

1. **Landed 2026-12-17** (see the log): mount, text, find/click/focus/
   set_value, stand-in state and calls, `advance`, diagnostics, CLI with
   `--filter`/`--json`; piloted on `volume-widget`. Guide:
   `docs/testing/component-tests.md`.
2. **Landed 2026-12-17** as `ui:measure(label, fn, { runs, warmup })`:
   frames, render and per-stage time, node visits per pass, as
   `{ min, median, max }` over the runs; printed by `mesh-shell test`.
3. Pixels **landed 2026-12-17**: `ui:screenshot(path)`, `ui:expect_image`
   with tolerance, `--update-images`. Scale per mount, host width, `ui:surface_requests` and optimistic `stateBinding` stand-ins landed 2026-12-18. Promoted popovers landed 2026-12-18: queries and `ui:text()` include open child surfaces, element and `ui:tap(x, y, surface)` pointer input routes to them in their own coordinates, `ui:popups()`, per-surface screenshots. (Keyboard landed 2026-12-17: `ui:press`,
   `ui:type`; locale and theme already work through `settings`/`theme`.)

## Risks

The Luau API is a public contract once shipped: keep it to mount, find, act,
expect, advance, service state and recorded calls. Document it in
`docs/testing/` with the first stage, and mark it shipped there and in spec 03.
