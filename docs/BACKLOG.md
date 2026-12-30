# MESH — Active Backlog

The single list of what is open. Specifications describe contracts
([`spec/`](spec/)); guides describe current behavior; history and measurements
live in [`.planning/log/`](../.planning/log/).

**Items here say what to do and why it is not done — nothing else.** Progress
narratives, benchmark numbers, and completed items belong in the log. When an
item lands, delete it from this file and write its record in
[`.planning/log/`](../.planning/log/README.md).

Verify an older item against the source before starting it; later work
sometimes lands without updating a checkbox.

Section letters (A–V) refer to
[`.planning/log/sections.md`](../.planning/log/sections.md); `→ vX.Y` markers
are from the retired milestone scheme and are kept only as rough sequencing.

---

- [ ] Decide whether the platform stylesheet dims `:disabled` controls by default. 59 `.mesh` files disable controls without such a rule; a blanket one would also dim buttons that carry content (`glass-dashboard` `item-copy`) and modules that restyle by colour twice.
- [ ] Disabled controls still look active in `compact-bar`, `atlas-bar`, `atlas-desktop`, `meridian-console`, `prism-shelf`, `kiln-workspace` and `folio-footnotes`, and in `volume-mixer`'s route buttons while routing. Without their service, `glass-dashboard` meters read "0%", Zenith prints "Notifications unavailable" twice and the Lickintosh deck says "Offline".
- [ ] `@mesh/keybind-help` Close is 23×22 px on the Vector profile. Calendar days outside the month fail AA on Tokyo Night in `glass-bar` and `zenith-bar`.
- [ ] Bars and docks at 380 px: the resting dynamic island is 610 px wide on any output, and Amber status, Amber console, Prism shelf and Meridian ribbon overflow (Meridian also at 800 px with twelve apps). So do the Glass bar's `floating`, `paper`, `tapedeck` and `rail` layouts, which no shipped composition mounts that narrow.
- [ ] The workspaces widget's focus ring is cut top and bottom by its 24 px clipped strip in the navigation bar.
- [ ] A text with `max-width` and an ellipsis still counts at its full width in its flex ancestor's automatic minimum width.

- [ ] Continue manual review outside the source sample in the [16-section audit](../.planning/codebase/audits/2026-12-26-whole-codebase/FINAL.md). Automated coverage alone cannot establish correctness.
- [ ] The module library's public site is off: the repository owner has to enable GitHub Pages and set `MESH_LIBRARY` ([guide](guides/publishing-modules.md#turn-on-the-public-site)). Until then `mesh-shell search`, `info` and `install @scope/name` need `MESH_REGISTRY`.
- [ ] The library lists no author signing keys, so its modules stay in the `community` tier (02 §6.4).
- [ ] Authentication agent: verify on live Hyprland with the real polkitd and helper (`pkexec`, `systemctl`, a wrong password, locking during a request), and polkit 127's helper socket. Only a fake polkitd and helper have run it.
- [ ] `mesh-shell askpass` (`SUDO_ASKPASS`, `SSH_ASKPASS`) needs a design that shows that an arbitrary program, not the system, receives the text.
- [ ] Window title bars (`tools/hyprland-titlebars`) and the Windows XP desktop are unverified on a physical Hyprland session: multi-monitor drag, XWayland and fullscreen windows, and coexistence with `hyprglass`. They were checked only in a nested Hyprland 0.57.2.
- [ ] Text without an authored `color` is white: the surface root starts from the core default instead of the theme's `node` colour, and inheritance then overrides `node { color }` everywhere (04 §1). Every shipped component sets its own colour.
- [ ] Runtime-revision restart (`mesh.minRuntime`, 2026-12-25 log) is unverified on live Hyprland: `mesh.packages.restart_shell` executing the rebuilt binary under the compositor's session, and the held-module toast and Settings → Diagnostics Restart button on screen.
- [ ] Verify switching from Forest to Windows XP on physical outputs with the window-list provider active.
- [ ] Nothing checks that a commit adding module-facing runtime surface raises `RUNTIME_REVISION` (01 §3.5); decide whether a CI check over the manifest schema, host API table and built-in contracts is worth it.
- [ ] Settings → Display arrangement: unverified on live Hyprland (harness `ui:drag` tests and `shell.outputs` config/settings plumbing landed 2026-12-20).
- [ ] Settings → Display orientation needs hardware verification of session restoration and timed reversion on multiple physical displays.
- [ ] Decide whether `mesh-shell start` should set `AMD_DEBUG=useaco` on radeonsi (before threads, beside the EGL vendor choice): it kept LLVM's shader compiler out of the process and saved about 31–40 MB RSS in headless Glass (2026-12-14) and 16–39 MiB on an RX 6800 (2026-12-30), but it is a Mesa debug flag and needs live checks on the owner's GPU.
- [ ] `shell.fonts.ui_family` replaces every typography token, so a theme cannot keep a separate display face; decide whether the user's family should apply to body text only.
- [ ] Re-check after the 2026-12-16 overflow-copy placement fix (copies were drawn one box size up-left of their node); if these are gone, delete this item. Content-changing children of absolutely positioned boxes leave stale copies on screen (kiln shelf plank painted twice, a sorbet bubble that grew past its box), sometimes outside the surface's own area; the damage apparently misses their old bounds. Not reproduced on 2026-12-14 (see that day's log): CPU parity tests and headless sway sessions (GPU, scale 1 and 1.5) show no stale pixels; reproduce on Hyprland before changing damage.
- [ ] Full-screen background/bottom-layer surfaces sometimes take over 7 s to appear after a profile switch; the 1px-strip variant was fixed on 2026-12-15 (configure answered within the first frame), but the slow variant was not reproduced. Check on live Hyprland.
- [ ] Decide whether a root surface may ask for the keyboard once when the shell starts. Today none does, so Tab and keybinds need a pointer press or a compositor bind to `mesh-shell focus` (spec 10 §3); taking it at start would pull it from the window the user is typing in.
- [ ] Memory next: mlua's default `require` in every VM (1.15 MB, needs an mlua option); mesh-shell `.text` 37.8 MiB private.
- [ ] Detect newly started external recordings without polling. A scoped process watch sees exits, but a new external process still needs periodic discovery.
- [ ] Confirm on Hyprland that the launcher title no longer reads "Applicatio…" and that typed search text appears at once: stale text widths after a font change and popups painted with another module's font aliases were fixed on 2026-12-22 from tests, without a live reproduction.
- [ ] Text inside a `row` never becomes narrower than its unwrapped width, even in a row of definite width, because its min-content is measured unwrapped; siblings shrink to nothing instead. Wrapping it there needs a visual pass over the shipped modules (109 `min-width: 0`, 28 `nowrap` uses).
- [ ] Overlay-layer surfaces (Settings, dashboard, launcher popups) cannot frost what lies beneath them: `backdrop_frame` (`shell/src/shell/runtime/render/backdrop.rs`) samples the wallpaper only for background layers and reserved bar extents, so without compositor blur (headless sway) a translucent fill shows other surfaces sharp. Liquid Glass fills are now 97–100% opaque; a translucent theme needs compositor blur. Lock surfaces could sample the wallpaper directly (nothing else is visible), which would let the lock screen drop its `<image>` copy.
- [ ] Verify first-open keyboard focus on live Hyprland for Settings, launcher and profile menu. Check Amber CRT’s Shift+F1, F4, F10 and prompt refocus after Escape with working keyboard input.
- [ ] Check on a live Hyprland session that Settings opened from a bar button, the launcher and the profile menu take keys without a click, and amber-crt's F1, F4 and F10 keys and its prompt refocus after Escape. The cause of the headless failures was sway's and is fixed there (2026-12-22 log); the Hyprland path is unchanged and unverified.
- [ ] Host icons with no `-symbolic` variant keep the colours their theme tuned for one panel background (Papirus app-category icons in the Settings nav); let a theme name an icon theme per mode, or pick the light/dark variant of a host theme family by the active colour scheme.
- [ ] Observatory Tab order (UX report 2b): the report's "jumps between unrelated controls" did not reproduce headless (instruments card walks tools, B/s, bit/s, Pause, minus, Today, plus; the shelf walks dots, status, Apps, Shell). Re-test with the Network transfer sample steps visible before closing.
- [ ] Liquid Glass "placeholder bar for about 4 s after a profile switch" (UX report 2a) does not reproduce headless (desk to liquid-glass settles in about 1.3 s; see the 2026-12-18 log entry). It is probably a provider with a slow first snapshot (PipeWire, UPower, weather) adopted after the 250 ms wait and showing contract defaults; check on real hardware with `mesh_timeline` provider snapshot lines.
- [ ] Continue extending the theme and component collection and improving shell interactions after the first ten themes and fifty components.
- [ ] Verify the core-held password input with the owner on a physical multi-output session. The lock screen's wallpaper edges stay blur-faded: `calc()` widths paint nothing, and an oversized or scaled `<image>` has not been tried there since it stopped painting the missing-image marker.
- [ ] `object-fit` is parsed nowhere in core; `<image>` always stretches to its box. `@mesh/lock-screen` declares `object-fit: cover` on its wallpaper. Implement it or remove the declaration.
- [ ] Measure per-target resource-tracking overhead on unchanged, idle frames. The dock profile covers hover during Settings preview loading.
- [ ] Measure end-to-end theme, font-family and size changes across visible surfaces and resource readiness, including compositor presentation feedback; preserve valid retained work and final-value correctness.
- [ ] Isolate hyprglass/compositor GPU cost during widget resize; native-namespace replay confirms plugin draws and removes parent rebuilds, but plugin stage timers remain disabled and display latency is unmeasured.
- [ ] **Component test harness, remaining:** a width for a fit-content widget (`width` only affects surfaces that span; a bar mounts correctly); a screenshot that composes popups onto the parent. Later mounts still spend ~200 ms (debug) on resource and theme preparation a run could share. [Design](../.planning/todos/pending/2026-12-17-component-test-harness.md).
- [ ] **An inner key change in a nested keyed list rebuilds the surface**, as does a changed item whose inner loop iterates a call or a script member. Reconcile the inner loop's keyed children in place (insert, remove, move) instead. Deferred until a shipped surface does this per frame: the saving is about half a millisecond on rare events (2026-12-18 performance log).

- [ ] Build interchangeable shell compositions, configurable `.mesh` components and independently switchable themes that can realize the diverse [shell references](reference/shells/); the full range is not yet available.
      Support live shell and theme switching and hot reload with a polished transition effect, respecting reduced-motion preferences.
      Plan, shell list and order: [reference shells](../.planning/todos/pending/2026-10-27-reference-shells.md).
- [ ] Patch changed props through retained child bindings; parent-preserving child-subtree refresh is shipped, but the child template and conservative surface finalization still run.
- [ ] Verify keyboard reassignment and hints on live GPU surfaces and promoted popups. [Design](../.planning/todos/pending/2026-10-28-keybind-system.md).
- [ ] Verify `@mesh/hyprland-config` on a live Hyprland session: `hyprctl eval` of the generated binds, `hl.unbind` replacing earlier binds, the guarded include across `hyprctl reload`, and theme switches regenerating it. Also verify the window looks every shell now applies: square windows in Amber CRT/Paper/Tapedeck, `decoration.shadow.sharp` accepted by `hl.config`, shadow/blur turning off and back on across a shell switch, and Settings → Appearance → Windows writing the `window` overrides. Also the typed window rules on XWayland, fullscreen and multi-monitor windows. Checked only in nested Hyprland 0.57.2.
- [ ] Verify the `glass` part on live Hyprland: `hyprctl plugin load`/`unload` of hyprglass (unload was never run), `hl.plugin.load` from the include at startup, `MESH_GLASS_APPLY()` with Glass-bar strength, and switching Glass → another shell → Glass. Then drop `~/.config/hypr/custom/hyprglass.lua` from the owner's dotfiles.
- [ ] Verify keyed layer motion on live Hyprland and shortcut re-registration across a real compositor reconnect.

- [ ] Investigate intermittent fractional retained-layout parity: the full shell matrix can disagree
      with full layout at `fractional/1024/1024/0`, while an isolated rerun passes.
      Also diagnose forced-reference collapse at `grow/1024/1024/0` in debug; release passes.

- [ ] Prevent scheduler contention from exhausting the frontend callback wall-clock budget before
      a component initializes; the inspector can render an error placeholder under CPU contention.

## Shell design capabilities

Scope and source evidence: [capability assessment](../.planning/todos/pending/2026-11-13-design-capabilities.md).

- [ ] Add baseline alignment for rows and optical-centring guidance for icons; `align-items` aligns boxes only (spec 06 §3.1).
- [ ] Design bounded widow avoidance/balanced UI wrapping; ordinary wrapping does not establish last-line quality or locale-safe balancing.
- [ ] Define layout-shift prevention for delayed resources and font replacement, with intrinsic-size reservation and stable counter/placeholder examples; verify existing sizing mechanisms before adding APIs.
- [ ] Define touch-target sizing/hit expansion and theme affordance checks; cover overlaps, transforms, clipping, semantic bounds and actual touch delivery rather than relying on scrollbar hit slop.
- [ ] Safe-area insets from compositor-side occlusion: components read MESH-owned per-output insets and the work area as `surface.safe_area` / `surface.work_area` (2026-12-20); still open are insets from foreign layer surfaces and windows, and a defined fallback on compositors that do not report them.
- [ ] Combobox follow-ups ([10 §1.1](spec/10-keyboard.md#11-editable-combobox)): ship a themed combobox component in `@mesh/overlay-kit`; move the other launchers (`app-launcher`, `launchpad`, `pocket-workspace`, `dynamic-island` search) from hand-written Enter/arrow handling to `listbox`; inline completion and multiple selection are unbuilt.
- [ ] Decide whether a component in an `{#if}` stops when the block goes false. Today it keeps its state, effects and service subscriptions until the surface unloads; only items leaving a keyed `{#for}` unmount. Stopping them saves work but loses state that shipped pages may rely on.
- [ ] Reduce broad display-list collection for translated subtree descendants whose absolute bounds change. Check release timings on a quiet machine and keep conservative damage for clips and compositing.

## Change-proportional frame pipeline — next implementation priority

Frame cost scales with tree size times about ten passes, not with what
changed; scoping single passes buys only 3–10% each. Do these in order before
other performance work. Evidence, the Qt Quick / GTK4 comparison, exit
criteria and the items folded in here:
[design](../.planning/todos/pending/2026-10-21-change-proportional-pipeline.md).

- [ ] **P3 / D1 (deferred pending runtime tracking):** Record compound-table
      writes instead of comparing every compound global as JSON. Indirect list
      reads still compare every item.

## Dynamic island follow-ups (found 2026-12-16)

- [ ] **Module actions live check:** on Hyprland, a bind running `mesh-shell action @mesh/dynamic-island search`
      opens the panel, typing reaches the field, and the closing press leaves the keyboard with the window.
- [ ] **Light dismiss live check:** verify the shell-wide focus grab on Hyprland (window, desktop and bar
      presses, popups inside an island, typing continues while an edge-opened island is unused) and the
      keyboard-leave fallback on sway or KDE; add touch.

## Glass shell follow-ups (found 2026-10-20)

- [ ] Restyle the Glass profile's layout after the liquid-glass desktop reference: one frosted top bar with system readouts, tray and a quick-icons pill, a top-right control center of pill tiles, and a left column of media, clock, weather and calendar widgets. The frosted material and its tokens have landed; the bar, control center and widget layout have not. [Design](../.planning/todos/pending/2026-12-09-liquid-glass-desktop.md).
- [ ] **Layout-animation ghosts on layer surfaces:** re-check after the 2026-12-16 overflow-copy placement fix; absolutely placed component roots whose position
      fields arrived after mount left stable stale copies of the cards on the live `glass-widgets`
      surface (headless sway, not with reduced motion). Reproduce with a field-positioned child; since 2026-12-22 such a root is laid out by its parent, so check whether it still happens.
- [ ] **Output-space geometry for semantic nodes:** `tree.find` reports surface-local boxes, so `headless-shell click-text` activates a control without a pointer (no hover, press styles or hit test). Clicks at the real place need where the compositor put each layer surface and popup.
- [ ] **Automation socket slots:** 16 connections that never say hello hold every slot; a further client waits without an answer. Decide between a deadline for the first hello and slots per granted client.
- [ ] **`node_ref` of unkeyed list items** is positional, so an old ref can name the item that moved into that place instead of answering `stale_node` ([11 §3.1](spec/11-automation-ipc.md)). Needs a tree revision or node identity in the ref.
- [ ] **Bare `masked` on an `<input>`** is masked for assistive technology and automation, but the painter and `text_input_state` look at `type="password"` only. Shipped `<password>` sets both.
- [ ] **Module health, the rest of [02 §5](spec/02-installation.md#5-health):** the install-time probe, a health report without a running shell, probes of native libraries, fonts and binary versions, and `unsupported_operation` reporting `degraded`.
- [ ] **Health reports from frontend components:** `mesh.diagnostics.healthy()/degraded()/unavailable()` exists for backend providers only; a component's health comes from supervision. Needs a typed frontend effect through the ABI and a report that ends with the instance.
- [ ] **Refresh graph findings after a dependency returns:** the `unmet_backend_requirement` candidate status (`backend/candidates.rs`) still comes from the graph's build-time binary diagnostics; check whether it goes stale after a binary returns.
- [ ] **Hot reload after a manifest gains an interface:** a manifest or source that lands before its capability approval leaves
      `capability_resolution_failed` on the module and `profile_switch_rejected` on `@mesh/shell` after the approval arrives. Resolve both when a later candidate commits.
- [ ] **Initial queries on differing outputs:** before Wayland reports placement,
      a new surface has no unambiguous output-size hint. Resolve first-paint
      container queries without guessing an output or sizing content from a placeholder.

## Glass shell core gaps (found 2026-10-17)

- [ ] **Windows under reserved glass:** a bar or dock that samples the wallpaper does not see a floating window
      or a workspace animation beneath it. The geometry provider would need window rectangles that follow drags.
      Multi-output source sampling remains untested.
- [ ] **Liquid merging:** neighbouring glass panes cannot flow into one shape. It needs a container whose
      children share one smooth-union distance field for the lens, fill, border, hit testing and blur regions.
      Add `saturate()` and `brightness()` to `backdrop-filter`, covering the live-filter and raster lens paths too.

## Performance gate repair

- [ ] Repeat `tools/check-performance` on a quiet machine to check ICU formatter and shared theme defaults variability and Lane 1 context overhead.

## Adaptive component ecosystem

One widget in any shell and any design language: context keys, layered layout preferences (dock side), patterns, skins and content templates, language/palette axes, fit report and composition lint, anchored overlays, morph forms.
[Design](../.planning/todos/pending/2026-12-16-adaptive-component-ecosystem.md) (§7 execution plan and module inventory, §12 code findings). Approved in full 2026-12-16; in progress by lanes 1–13.

- [ ] Verify inward-facing panels against the compositor on each screen edge, including output changes and desktop roots that host several panel geometries.

## Module system rethink

Bundles as the distribution unit, domain UI modules with named exports, headless
models shared across shells, host presets.
[Design](../.planning/todos/pending/2026-12-16-module-system-rethink.md) (§7
migration plan, §8 open questions for the owner).

- [ ] Domain models (step 4, ecosystem lane 3): all 11 Luau domain models (audio, brightness, power, clock, Bluetooth, network, media, workspaces, system, weather, notifications) and `settings/prefs-page.mesh` are ported; only `media-pill` (TypeScript) still reads `mesh.media` directly because the models are Luau.
- [ ] Add shared domain UI and regions (steps 5–7). A separate gallery repository (14) needs the owner's publication decision.

## Authoring model

Goal: components written as plain Luau, with the framework owning dependency
tracking, validation and scheduling.
[Review and evidence](../.planning/todos/pending/2026-10-10-authoring-model.md).

- [ ] Authoring ergonomics plan ([design](../.planning/todos/pending/2026-12-16-authoring-ergonomics.md)): lint sweep of redundant `pcall(require)`/`import("mesh.i18n")`, the rest of P7 (4) (proxy `state`-versus-scalar comparison lint, "binary predates `mesh.x`" message), typed change payloads with `bind:value`, porting the rest of F1 to `computed()` and finishing the import sweep (158 `.mesh` files under `modules/frontend` still use `effect`, not all as derived values; modules without component tests need one first), provider handler arguments. Owner questions in its last section.
- [ ] Narrow compound public inputs and captured template-helper dependencies;
      tables and function calls still use conservative invalidation.
- [ ] Pending values for non-confirmable proxy methods: `stateBinding` covers confirmable ones; media seeks use `media.seeker()`. Decide whether a general `mesh.pending` helper has another user.

## Runtime architecture direction

Larger changes to the runtime model under scripts; the platform model stays.
Each needs a design and a measured prototype before it is adopted.
[Direction note](../.planning/todos/pending/2026-10-10-runtime-architecture-direction.md)
(suggested order inside).

- [ ] **D4:** Providers send typed field patches instead of whole snapshots, and
      no JSON on the frame path. Validation, ranges/defaults and `.d.luau`
      generation have shipped, and LSP proxy types use the same mapping.

## Native providers and bulk data channels

Proposed direction, not yet in the spec: MESH stays a curated platform for shell
experiences, adds out-of-process native providers, and adds typed bulk channels.
[Design note](../.planning/todos/pending/2026-10-28-native-providers-and-bulk-channels.md)
(scope, language evaluation, concerns to settle first, suggested order).

- [ ] Accept or amend the direction and update 00 §7, 01 and `AGENTS.md`; the
      spec still says module execution stays in-process and no native tier is committed.
- [ ] Add a capability-gated host standard library for Luau (JSON, date/time,
      regex, fuzzy matching, HTTP) and `require` of vendored pure-Luau packages;
      Luau's library gap is the motivation for considering QuickJS + TypeScript.
- [ ] Contract-declared sample streams bound directly to elements;
      `cava-visualizer` republishes whole-array state through Luau every frame
      (consumers now bind it straight to a `shape type="bars"`).
- [ ] Windowed keyed collections for large lists, paired with the virtualized
      list under Performance; providers currently publish whole lists as state.
- [ ] Out-of-process native provider protocol and `mesh-provider` Rust SDK,
      proven on `backlight-brightness`; contract-generated Rust bindings exist, but no
      wire protocol, SDK runtime or native tier does.
- [ ] Confirm DMA-BUF negotiation and fallback to shared memory with a portal-selected window on an incompatible layout. Exercise picker cancellation and early exit in the same session.

## 2026-09-01 whole-codebase audit — new open tasks

New findings from the 2026-09-01 audit synthesis, sorted by audit section and
grouped where one implementation should resolve several findings. Detailed
evidence and test workloads are in the linked reports.

### Section 02 — Module system and installation

- [ ] Decide whether `mesh-shell gc` should run by itself (after a package commit, or when idle) and whether the rollback window of ten archived locks should be configurable. It is manual today. Owner decision.
- [ ] **S02-PERF-004 (rest):** a graph load verifies every store-managed module twice, one after the other (`ModuleStore::activation_snapshot`, then `store.object` in `installed_graph/load.rs`). Measure, then verify once. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/02-module-system-and-installation.md)
- [ ] **S02-PERF-003:** the authoring refresh now reuses the graph's source digests; measure it and close this item if whole-catalog hashing is gone. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/02-module-system-and-installation.md)

### Section 03 — Service contracts

- [ ] **S03-PERF (rest):** `require` builds a new proxy on every call (21 µs, against 9 µs for a one-argument call) and reading an array field converts the whole array each time (133 µs for 32 records). Decide whether a context keeps one proxy per interface. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/03-service-contracts.md)
- [ ] **S03-DEAD-001 (rest):** the proxy still reads the raw declaration for state defaults, event names and method grants; acquisition and dispatch authorize methods by two rules that differ for an empty method policy; `BackendCommandRegistry` parses types again on every command. Compile one per-method and per-event policy and have all three read it. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/03-service-contracts.md)
- [ ] `mesh-shell update` reports provider breaks from the consumer diff reversed, so a new state field with a default counts as breaking. Give providers their own rules.
- [ ] A valid value over 65,536 JSON nodes is rejected with a type message ("expected Row[], got array"). Report the budget.

### Section 05 — Localization and i18n

- [ ] Reduce remaining localized component-mount runtime and tree setup cost;
      storage recovery filtering is bounded, but host API installation and child runtime setup remain expensive.

### Section 07 — Component language

- [ ] **S07-PERF-001 / S07-PERF-002 / S07-DEAD-002:** the editor parses once per keystroke but reparses the whole file; reuse unchanged blocks by content, and share CSS lowering between `css_token_usage`, the component style parser and theme CSS. Measure with `editing_benchmark` in release. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/07-component-language.md)

### Section 08 — UI element core

- [ ] **S08-PERF-001 / S08-PERF-002 / S08-PERF-003:** Measure and narrow retained layout/style work,
      text measurement caching, and semantic/layout snapshot traversal for
      localized changes while preserving stale-geometry safety. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/08-ui-element-core.md)

### Section 10 — Frontend compiler and host

- [ ] **S10-PERF-001 / S10-PERF-002 / S10-PERF-003:** Cache tree/style preparation and recursive imports by
      content revision, and narrow effect/state observation summaries after
      measuring rebuild and service-update workloads. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/10-frontend-compiler-and-host.md)

### Section 11 — Luau runtime and sandbox

- [ ] **S11-PERF-001 / S11-PERF-002 / S11-PERF-003:** Measure shared-realm contention, host-boundary JSON
      conversion, and stream lock/overflow behavior under bounded workloads
      before changing runtime sharing or conversion paths. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/11-luau-runtime-and-sandbox.md)

### Section 12 — Rendering and paint

- [ ] **S12-PERF-002 / S12-DEAD-001:** Measure sparse retained display-list
      invalidation and consolidate proof, profiling, and production frame
      evidence into one bounded metrics model. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/12-rendering-and-paint.md)

### Section 13 — Surface policy and configuration

- [ ] **S13-PERF-001 / S13-PERF-002 (rest):** `register_graph_settings_schemas` rebuilds the schema registry of every module on each settings write; reuse it while the graph is unchanged. Measure in release first (`settings_write_phase_profile`). [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/13-surface-policy-and-configuration.md)

### Section 15 — Shell core and orchestration

- [ ] **S15-LOGIC-001:** Close the post-commit control-plane failure seam so
      settings, theme, locale, graph, pointer, runtime, and diagnostics either
      commit as one generation or expose a typed degraded/recovery state. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/15-shell-core-and-orchestration.md)
- [ ] **X-LOGIC-02 / X-LOGIC-03:** Bind candidate module identities and
      `ActiveSnapshot` to committed activation/control-plane revisions, and
      refresh or replace retained roots when policy or catalog state changes. [Cross-section audit](../.planning/codebase/audits/2026-09-01-whole-codebase/cross-section-findings.md)
- [ ] **S15-PERF-001 / S15-PERF-002:** Benchmark shell-loop fairness and
      profile/catalog preparation across module, surface, provider, and message
      loads before changing scheduling or sharing. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/15-shell-core-and-orchestration.md)
- [ ] Replace split profile/runtime mutation with one revisioned activation
      coordinator: immutable candidate graph/interfaces/resources, full root and
      provider identities, ready hidden replacements, atomic commit, and
      post-commit retirement. [Audit](../.planning/log/sections/15-shell-core-and-orchestration/improvements.md).

## Performance

Full history, baselines, and the **rejected-experiments table** are in
[`.planning/log/performance-log.md`](../.planning/log/performance-log.md).
Check it before starting: several of the obvious approaches below have already
been measured and reverted.

Every optimization lands with a representative benchmark, and a checked relative
gate where the win is structural.

The items below are local fixes. The large wins are the
[change-proportional frame pipeline](#change-proportional-frame-pipeline--next-implementation-priority)
at the top of this file; prefer it over further single-pass scoping.

- [ ] Confirm on the owner's Hyprland session that the shell stays on the GPU: after restarting it on a build with GPU fault recovery, run `mesh-shell debug render-path` at rest and after a compile-heavy stretch. The 2026-12-16 fault-recovery entry (performance log) explains the old permanent fallback but the live cause was never read from its log. A worker stuck forever in a driver call still leaves the path suspended and blocks shell exit on the join.
- [ ] CPU/SHM mode repaints a whole in-surface glass pane for a small change above it: hovering a Settings sidebar row damages the whole sidebar (about 9 ms a frame at 2880x1800), because blur damage expansion does not know the change is above the pane. A turn in which several surfaces paint also replays without the blur cache or lens tiles. Two designs are in the [2026-12-30 log](../.planning/log/2026-12.md).
- [ ] GPU only: a box with a border on some sides inside a `scale` transform shows a one-pixel frame on the others (Cyanotype's `PLAN` title), and Amber CRT's 320-stop scanline gradient has uneven bands. Two attempted fixes did not pass or did not reproduce it ([2026-12-30 log](../.planning/log/2026-12.md)).
- [ ] A module `material` that hashes with `fract(sin(x) * 43758.5453)` (Cyanotype's paper) differs between CPU and GPU by up to 17 levels: decide whether core offers materials a stable noise helper.
- [ ] Meters fed by `mesh.system` no longer glide in Frost, Material and Observatory. Check the same in Prism, and re-measure what Observatory costs at rest now that its charts are single shapes (2026-12-24 performance log). Layout-animation stage 4 above would make gliding affordable again.
- [ ] A theme's `node { transition: none }` does not override Material's default transition in a running shell, though it does in the component harness (`@mesh/prompt`, probably `@mesh/amber-crt`), so every state change there animates for about 240 ms.
- [ ] Diagnose the intermittent launcher scroll pixel change outside the viewport. Capture header resources and animation state when the comparison fails.
- [ ] A window resize on Settings still misses a 120 Hz frame on the shell thread (`live_scroll_resize_load`, performance log). Layout, annotation and retained sync are already scoped; profile again before choosing the next pass.
- [ ] Settings scroll frames cost ~2 ms on the shell thread but present at most every vblank only while the GPU keeps up; display latency is 11–14 ms on the glass Settings surface. Measure GPU raster time per scene and what the glass backdrop costs while content scrolls.
- [ ] The parallax wallpaper picker misses a 120 Hz vblank on about a quarter of its scroll frames (`live_parallax_scroll_load`) while the shell thread needs 3.6–3.9 ms; measure GPU raster of the skewed panoramas.
- [ ] `child_surface_reuses_buffer_for_unchanged_authoritative_generation` fails in about half of the full parallel shell test runs and never
      with one test thread; find the process-wide state another test changes. `a_lone_painting_surface_rasterizes_in_place` does it more rarely;
      the process-wide resource revision, which repaints every surface, is the likely one.
- [ ] The build that merged the December 22 sweep keeps about 14 MB more RssAnon after six profile switches than the one before it, and returns
      about 40 MB of freed heap later. Find both causes (2026-12-25 performance log).
- [ ] Profile round trips keep about 80 MB RssAnon at Desk (133 → 217 MiB after three trips) without a leak: about 20 MB is radeonsi's LLVM compilers (see the `useaco` decision) and about 28 MB resident free heap ([2026-12-30](../.planning/log/performance-log.md)). Untried: building the replacement profile after the old one is dropped, or a separate allocator region for the shared Luau realm.
- [ ] Fresh Desk RssAnon is 132–138 MiB on an RX 6800 where the 2026-12-14 log has 98–104 on another setup; find out whether that is the GPU or growth.
- [ ] Diagnose intermittent missing Appearance navigation in Settings on battery during the GPU replay. The translated tab was present with zero layout bounds after presentation.
- [ ] Reduce retained CPU copies for small wallpaper blurs on large interior panes and transformed surfaces. Evaluate GPU-only reuse after upload.
- [ ] A launcher keystroke that narrows 300 results to 111 costs ~8 ms (`launcher_typing_profile`, `MESH_TYPING_QUERY="n 2"`): 19 of the 20 results shown are new, so row reuse saves little. The rest is per-row build cost (~110 µs), the rest of the dock (1.4 ms) and restyling the reused rows (2026-12-11 and 2026-12-22 performance log).
- [ ] Demand-driven providers idle only when nothing reads them, but hidden Glass surfaces read `mesh.system` (glass-dashboard), `mesh.wallpapers` (glass-wallpapers) and `mesh.time` plus visited pages' services (Settings `prefs-page`) inside effects, which count as demand, and recorded reads never expire. Decide how display-only effects of hidden surfaces stop holding demand without breaking OSD-style surfaces, and let recorded reads expire. [Design](../.planning/todos/pending/2026-12-10-demand-driven-providers.md).
- [ ] The live Island shell held 354 MB RssAnon; headless reached 188–194 MiB after ten Settings opens over IPC. Compare again after restarting on a build that reclaims after IPC commands.
- [ ] Capture the reported shell memory peak in its original workload. The release Glass replay covers startup and short surface-visibility cycles.
- [ ] Measure the shipped lists under automatic windowing with real data sets. By reading the markup: the dock
      launcher's list mode (`app-list`, one `button` per app) and its wrapping grid window;
      the Settings font list is a paged `<scroll>` ("show more"), so it rarely reaches 100 rows; the inspector
      `{#for row in …}` tables are the likely large ones. None has a fixture with a realistic count.
- [ ] Measure variable-height window selection and compiler allocation with 2,000 and 20,000 mixed-size rows; the driver scans prefix pitches and the compiler materializes the full iterable. [Design](../.planning/todos/pending/2026-11-07-virtualized-lists.md).
- [ ] Reconcile the initial child count in windowed_list_rebuilds_its_window_around_the_scroll_position with same-paint viewport sizing and verify the remaining scroll assertions.
- [ ] Uneven windowed lists still show an approximate scrollbar thumb and extent until rows are measured; the
      visible row is anchored, but the thumb can move as estimates are replaced.
- [ ] A windowed list settles in the same paint only on raster canvases; a GPU canvas still presents the
      unsettled first frame. Check that a second scene submission in one `paint` is safe, then drop the raster
      restriction in `paint_settled`.

- [ ] The per-turn wallpaper eligibility check still costs about 3.3 µs per idle turn against 0.2 µs without it (`backdrop_eligibility_turn_cost`): placement identity clones the output name and re-hashes geometry rows each call. Surface records need a mutation revision before the result can be cached safely.
- [ ] Raster lens tiles skip grain, transformed panes and panes over about 390k px; measure large wallpaper-glass panels on CPU.

- [ ] A `transition` declaration in the platform stylesheet (`platform-defaults.css`, spliced ahead of the theme's
      `node` rule) changes 27 `mesh-core-frontend-runtime` results, e.g. `script_write_to_props_reprojects_into_css`
      reads 20 px instead of 36 px; an `opacity`-only rule does not. Find why before giving the profile hand-off a
      platform-wide fade; today only themes that declare it (`liquid-glass`, `glossy-glass`) fade the old shell.

- [ ] Under compositor-drawn glass (Hyprland), a fading node's glass does not follow its opacity: toasts entering or
      leaving show full-strength, sometimes square-cornered glass for 2–3 frames. In-shell glass fades correctly
      (slowed Glass toasts, headless, 2026-12-23); reproduce on Hyprland.
- [ ] Some component tests still set `motion_policy.reduced_motion` directly, which does not run them with reduced motion; move them to `tests/common.rs::reduce_motion`.
- [ ] Verify popup moves and growth under Sway 1.11 on non-spanning layer axes. The parent lacks output-relative coordinates for those axes.
- [ ] A popup's gap is part of the positioner's anchor rectangle (`with_mirrored_offset`, and promoted tooltips), so for
      a trigger near its surface's edge the rectangle reaches outside the parent's window geometry. xdg-shell forbids
      that; sway accepts it. Check other compositors, and clamp the rectangle if one rejects it.

### Scan findings

From the 2026-11-11 code scan; none is measured. The fixed part of that scan is in the
[performance log](../.planning/log/performance-log.md).

- [ ] Measure the compositor-side cost saved by reusing `wl_buffer`s per GPU target; the client-paced
      `scene_pipelining_profile` cannot see dmabuf import time.

### Render sweep findings

From a read-only code sweep on 2026-10-19; nothing below is measured yet.
Verify each against `navigation_hover_profile`, `appearance_frame_cost_profile`
or `gpu_frame_cost_workload` before landing. Roughly in order of payoff.

- [ ] Measure direct opacity for other single primitives and raster reuse for
      animated opacity/transform groups. Single solid fills and image-only leaves already draw directly.
- [ ] Skia context: one flush plus fence per surface per frame instead of one per
      frame. A persistent Skia shader cache needs `GrContextOptions::PersistentCache`,
      which `skia-safe` 0.97 does not bind; driver GL program caches already persist.
- [ ] Avoid retransferring older cells during glyph atlas batch merges if direct GPU subimage updates can preserve immutable scene playback and improve on measured batch publication.
- [ ] Service updates run Lua per message, not per frame.
- [ ] Measure and remove remaining full passes on sparse frames during batch
      index rebuild, topology checks, backdrop-region and layer-scope collection.

### Scroll and animation frames

From the 2026-09-30 Settings scroll session profile; evidence and A/B numbers
in the [performance log](../.planning/log/performance-log.md). Roughly in order
of payoff.

- [ ] Scopes over a non-uniform backdrop (gradient, image, partial cover) still
      replay the whole viewport when they scroll; a
      transparent content raster could cover them ([design](../.planning/todos/pending/2026-09-30-scroll-raster-cache.md)).
- [ ] Extend parent-backdrop sampling to blend and foreground-filter groups, and opacity groups with descendants that also read or blend with the backdrop.
- [ ] Extend bounded blur reuse to GPU backdrops and foreground filter layers. Narrow replay when only content above the pane changes. [Blur engine design](../.planning/todos/pending/2026-09-30-in-surface-blur-engine.md).

### Style

- [ ] Typed style declarations: 97.5% of declarations in an Appearance rebuild
      now apply typed. `font-family`, `color`/`background` with fallbacks, and
      the per-node `transition` shorthand parse remain on the string path.
      Restyle time is now mostly node resolution and `ComputedStyle` copying,
      not declaration application. _(detail: "P2 — typing & interning")_
      _(detail: "P2 — architecture")_

### Threading

- [ ] Bring child popup surfaces into the parallel CPU raster phase and move
      the SHM copy off the shell thread; both still run inside reconcile/present.
- [ ] Tile-parallel raster for large damage, above a measured threshold only.
- [ ] Move the remaining blocking file IO off the shell thread: the graph reads
      behind user-initiated profile switches and package operations
      (`runtime/request.rs`, `backend/lifecycle.rs`; about 75-90 ms each on the
      shipped graph), i18n catalog mounts, and icon/SVG cache-miss rasterization
      on the paint path. Settings apply and theme reload already measure under
      0.1 ms.
- [ ] Handler sync still reads compound table globals, because nested in-place
      mutations never assign through `_ENV`. Eliminating those reads needs
      recursively tracked tables or Rust-owned reactive values (R).
      _(detail: "P1 — boundary & dispatch")_
- [ ] Storage reads still clone per Lua access. Needs shared immutable JSON
      values or lock avoidance — two cache designs were measured and reverted
      (I; see log).

### Rendering and paint

- [ ] Replace the static wallpaper input with eligible presented MESH surface content and its damage dependencies.
      Cross-surface refraction over foreign content still needs compositor support. Phases 2 and 4 of the [design](../.planning/todos/pending/2026-10-23-live-glass-backdrop.md).
- [ ] Complete paint semantics for opacity layers, four-edge borders,
      four-corner radii, text physical scaling, and stable equal-z ordering;
      add retained and pixel regressions. [Section 12 audit](../.planning/log/sections/12-rendering-and-paint/improvements.md).
- [ ] Replace path-only font/glyph/text caches and synchronous icon/font decode
      with generation-aware bounded resources and an asynchronous paint-safe
      resource broker. [Section 12 audit](../.planning/log/sections/12-rendering-and-paint/improvements.md).
- [ ] Make partial-present capability, layer balance, diagnostics, and
      backend fidelity explicit contracts; derive compositor blur and uploaded
      damage from the validated frame spans. [Section 12 audit](../.planning/log/sections/12-rendering-and-paint/improvements.md).

### Presentation

- [ ] Direct Skia paint into the mapped SHM canvas for full-present frames,
      keeping `PixelBuffer` as the retained compare copy (H). Design:
      [`.planning/todos/pending/2026-08-02-direct-shm-paint.md`](../.planning/todos/pending/2026-08-02-direct-shm-paint.md).

### Startup and catalog

- [ ] Glass's first paint still takes 300–430 ms from "core running": the bar
      alone is 120–190 ms wall for 75–110 ms CPU, the rest futex waits on the
      helper-spawn and resource threads. Tree builds share one Luau realm, so
      they cannot move off the shell thread as they are (2026-12-16 log).
- [ ] A surface's first paint resolves every node's style a second time to find animation diagnostics (`record_runtime_style_diagnostics_for_node`). Resolve only declarations that can produce one; a custom property can carry an animation token, so the filter must follow `var()`.
- [ ] A profile switch's commit still publishes theme and package state on the shell thread (about 10 and 8 ms), and a package transaction still waits there for the active-profile `fsync`.
- [ ] Narrow frontend catalog index rebuilds to graph deltas. Compiled sources
      now survive live graph changes by manifest/source fingerprint, but slot
      and validation indexes still rebuild across the catalog.

### Architecture

- [ ] Decide which [obsolete-code candidates](../.planning/codebase/audits/2026-12-25-obsolete-code/report.md)
      to remove: public items nothing references, unused dependencies, renderer experiments and merged branches.
      Found by a textual scan, so compile each removal with all features.
- [ ] Experimental persistent-scene/database renderer that extends retained
      identity into raster resources and tiles, measured against the Skia-GL
      path. [Plan](../.planning/todos/pending/2026-09-20-persistent-scene-renderer.md).

## First-wave follow-ups (2026-12-24)

- [ ] A service first read inside a handler reads as unavailable until its next publication; `prompt-shell` and `amber-console` read at setup to avoid it. The core cause is not confirmed.
- [ ] The Material theme gives every `text` a fixed 22 px height and most themes extend it, so wrapping text is cut off unless its module sets `height: auto`. Change
      the theme default and re-check each shell's layout.
- [ ] Cyanotype's drawing polls its size every 5 s because element metrics are not observed; make them, or the surface's logical size, reactive.
- [ ] Type `mesh.insights` `usage` and `lyrics`; they are still JSON strings that `modern-bar`, Orbit's activity card and the lock screen decode themselves.
- [ ] Owner decision: `@mesh/coinbase-quotes` is off by default, as quotes were under `modern-insights`, so Orbit's market card says quotes are off until `enabled` is set; Dark Modern enables it. Decide whether Orbit should too.
- [ ] `mesh.quotes` carries one instrument per provider setting and no display name unless the user sets one; add an instrument list and names if a card needs several.
- [ ] Component harness: remount with the same scoped storage, so persistence is tested through the component; each `h.mount()` gets a fresh state directory.
- [ ] Map `edit-redo` in `@mesh/icons-material-symbols` for the Material toolbar.
- [ ] Material widget grid toward the 08 artboard: drag a widget back to the picker to remove it; device and photo widgets; a session widget needs new grants. On-grid buttons shrink to about 23 px next to the open picker at 1366 px. [Design](../.planning/todos/pending/2026-10-27-reference-shells.md).
- [ ] `ics-calendar` publishes nothing when its files exceed 64 KB together; reading them in pieces needs a changed exact `sh` grant (owner decision).
- [ ] Backend host API has no scoped file write or directory listing; `xdg-autostart` writes through a fixed `sh` script.
- [ ] Eleven profiles name wallpapers missing from `~/Pictures/Wallpapers/`; ship them or drop the paths. Profiles are owner state.
- [ ] Scripting test that a `.mesh` script sees global `t` without importing it; only component tests cover it.

## 2026-12-24 whole-codebase audit — new findings

From source review only; nothing here was reproduced.

- [ ] Continue the whole-codebase audit: every section now has a report, but 10 (compiler, host machinery, frontend modules), 11 (backend supervisor), 12 (GPU scene path, backdrop), 14 (state, input, popups), 15 and 16 (tests) have unread slices, and the cross-section review and inventory reconciliation remain. [Coverage](../.planning/codebase/audits/2026-11-06-whole-codebase/00-coverage.md).
- [ ] **S11-LOGIC-35:** The owner has to approve the `exec.stdin` grants (and the "MESH Hotspot" `connection add` grant) of `@mesh/nmcli-network-details` and `@mesh/wl-clipboard-history`. Until then Wi-Fi passphrases and copied-back text stay readable in the process list; afterwards remove the older grants and the `plain_args`/`PLAIN_COPY` fallbacks.
- [ ] Check the masked settings row of a `"secret"` prop in a release build; the component harness cannot stand in for `mesh.packages`.
- [ ] Many UI manifests request `theme.read` or `locale.read` without naming the service in their source; confirm and trim.
- [ ] **S11-LOGIC-33:** `modern-insights` runs `collect.py` by a path relative to the shell's working directory, and its exec grant names that relative path. The host does not know a backend's directory: fixing it means passing the module root through `mesh-core-backend` and the shell's backend lifecycle into the script context, resolving a module-relative argument in `exec`, `exec_stream` and `can_exec`, and an `exec.argv` grant form that names the path relative to the module and rejects escapes. Default off. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] Owner approval for the optional wallpaper directory cache-check script. Without it, the backend uses its process fallback.
- [ ] Verify the 2026-12-24 provider fixes on hardware: non-UTF-8 SSIDs, a real Bluetooth scan, `cm` presets on live Hyprland, volume limits. They ran only against a mocked host.
- [ ] Twelve providers still read in `start` and again on the first poll: atspi-accessibility, backlight-brightness, bluetoothctl-bluetooth, hyprland-keybinds, hyprland-wm, ics-calendar, mpris-media, networkmanager-network, nmcli-network-details, pipewire-sounds, upower-power, wf-recorder. Copy the skip from timedatectl-time, or add a host call that declines the first poll (API decision).
- [ ] `sysfs-hardware` spawns `cat` for files `mesh.read_file` could read; it needs `fs.read` grants (owner decision).
- [ ] Before S11-DEAD-21, S11-PERF-25 and S11-PERF-26 can land: backends need library `require` or a host-resolved Hyprland socket directory; launchers must read state from `apps.apps` before `installed` loses its flags (`mesh.apps` 2.0); themes need a `wallpapers` manifest entry that core passes to the provider.
- [ ] **S11-PERF-25 (rest):** `mesh.apps` resends the whole `installed` list on focus changes, because running and focus flags sit on each row; move them out of the rows and update the launchers. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S11-PERF-26 (rest):** `wallpaper-directory` hard-codes Prism's ribbon image and its English name; move it to a theme contribution. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S11-DEAD-21:** Six Hyprland providers each carry their own session-probe, socket and `eval` helpers (two `sh` spawns per start each). [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S10-DEAD-02:** Decide whether to retain the five public `UiTag` variants with no constructor. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/10-frontend-compiler-and-host.md)
- [ ] Scroll-only frames leave the scroll owner's scrollbar-salted display entry stale (next full reconcile damages its whole box), and non-test debug builds empty the entry map on such frames. [Audit S12-LOGIC-36](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/12-rendering-and-paint.md)
- [ ] A material or primitive change on a surface with a scroll viewport is excluded from the sparse display-list path and rebuilds the batch index; find out why the guard exists and measure. [Audit S12-PERF-31](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/12-rendering-and-paint.md)
- [ ] Decide whether an explicit MESH_BACKEND=layer-shell should fail instead of falling back to the dev window. [Audit S14-LOGIC-32](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/14-wayland-platform-and-presentation.md)
- [ ] Surface transition plans, policy provenance and the per-resolution SurfacePolicyCompiler have no production reader. Adopt them or delete them. [Audit S13-DEAD-31](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/13-surface-policy-and-configuration.md)
- [ ] Decide the fate of the optional renderer adapters, RenderObjectTree and other test-only public API. [Audit S12-DEAD-31..33](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/12-rendering-and-paint.md)
- [ ] An input keeps its typed text when a single handler (or `bind:value` with its `onchange`) stores and resets the bound value in one call and the value was already the reset one. The script's net state is unchanged, so detecting it needs write tracking; modules call `set_value` meanwhile.
- [ ] `hovered_absolute_bubbles_damage_every_frame_they_leave` failed once in two full runs (`music/1`, 10 stale pixels at x=142). Hold its wall clock and find out whether the damage is really missing.
- [ ] Sounds: listen to the six packs on real speakers, and check battery, Bluetooth, recorder and lock cues against real services. `screen-capture` never plays because no shipped service takes screenshots, and failed administrator authentication has no cue because reading `mesh.auth-agent` would need its elevated grant.
- [ ] Sounds: Bluetooth cues play only while something shows Bluetooth state, because observing creates no demand.
- [ ] Settings → Appearance reads `system_resources` inline, which `mesh.theme` drops above 24 KiB, so its icon and font lists may be empty with the full module inventory; read them from details as the Sound page does.
- [ ] `play_sound` in the PipeWire and PulseAudio audio providers has no shell caller left; remove it or give it one.
- [ ] **S15-LOGIC-38:** Decide whether a provider that fails while starting is retried or failed over; only supervised restarts re-enter supervision, so a transient startup error leaves the interface down for the session (`backend/lifecycle.rs:1381-1398`). Spec 01 §5 covers only "active" providers. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/15-shell-core-and-orchestration.md)
- [ ] **S16-PERF-25 / S16-PERF-22:** Every LSP save rescans host fonts and icon themes for one list of pack ids (`module_registry.rs:162`, `313`); the CLI re-stages unchanged Git modules because `is_unchanged` runs before the candidate version is known (`update.rs:521`, `552`). Both unmeasured. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/16-developer-and-authoring-tools.md)
- [ ] **S15-DEAD-23:** Stop naming shipped modules in core's debug benchmark targets and attributing `mesh.packages` diagnostics to `@mesh/settings`. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/15-shell-core-and-orchestration.md)
- [ ] **S11-LOGIC-37:** A state snapshot that fails after a callback awaited a host operation is reported as a task error: the failure streak never advances and a suspended command reports completed, so the provider runs on stale state and warns on every poll, while a handler that never yields is stopped after three. Attribute the snapshot result to the settled callback. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S14-LOGIC-40:** The dev-window fallback emits minifb key names (Left, LeftShift) instead of the shell's, never emits PointerLeave, and sleeps up to a frame per window in pump; fix or keep it out of non-development builds (see S14-LOGIC-32). [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/14-wayland-platform-and-presentation.md)
- [ ] **S14-PERF-32 / S12-PERF-34 / S11-PERF-28:** Unmeasured: every xdg_toplevel configure forces a full redraw, including activation-only ones; zero-byte first-sight markers in the lens and rim caches evict real tiles on the CPU path; every backend command batch is cloned before coalescing. Measure before changing. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/)
- [ ] **S14-DEAD-34 / S12-DEAD-34:** Possibly unused: the legacy CompositorHandler::frame path and complete_legacy_frame_callback; SceneRenderThread::wait_completed and shutdown (test callers only); an empty mod tests in dev_window.rs. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/)
- [ ] **Moving a layer surface without resizing it (fixed 2026-12-24):** confirm on live Hyprland that a dock moved with `dock_side` still hovers, clicks and opens popups; the cause was inferred from logs and only sway was available.
- [ ] In `atlas-bar`, an absolutely positioned child with `right: -12px` was laid out at the container's right edge and pulled the row's centring with it. The notch now uses in-flow ears; the core cause was not investigated.
- [ ] `:disabled` styles can stay painted after a button is enabled during startup (Vector picker, 3 of 4 headless starts at 1366x768; it now dims by class). Find the cause in core.
- [ ] The Glass date panel's "Add World Clocks…" does nothing and "No Events" is hard-coded; `glass/date_panel.rs` asserts both.
- [ ] `glass-dock`'s `rail` layout is unused and hard-codes the right edge; support both sides or remove it.
- [ ] Run a real screen reader against MESH: AT-SPI publication was tested with a D-Bus client on a private bus only, never with Orca and never on live Hyprland.
- [ ] `accesskit_unix` is held at 0.22 (AccessKit 0.24): 0.24 needs zbus 5.19, which `mesh-core-scripting` pins at `~5.12.0`, and Rust 1.87. Raise them together. The release binary's size with the adapter is unmeasured.
- [ ] Automation IPC: surface and widget promote/demote, `shell.publish` and a `mesh tree` command are still target ([11](spec/11-automation-ipc.md)).
- [ ] Give the consent and authentication prompts a presentation other surfaces cannot imitate.
- [ ] The Settings privacy page can exceed the script time budget on first open in a loaded debug build; measure it in release.
- [ ] `text_shadow_paints_alike_on_gpu_and_recorded_scenes` differs by up to three colour levels in 112 pixels; find out why.
- [ ] `@mesh/debug-inspector` logged an `effect` handler failure in the `anserin` profile; reproduce it.
- [ ] `mesh-shell doctor --accessibility` sees only the open Settings page; let it walk pages, as the module's tests do.
- [ ] Try the shipped shells with a real screen reader, and walk the deeper popups of Forest, Minimal and Orbit by keyboard.
- [ ] Run the rewritten `tools/check-performance` against real cargo: one shared build has only been tested with a stand-in, the 6 GB free-disk limit is an estimate, and all shell gates now run with the allocation counter, so baselines may need a second look.
- [ ] `config/profiles/amber-crt.json` and `prompt.json` select another shell's theme (Liquid Glass, Tapedeck). Owner state; reset them or confirm.
- [ ] `@mesh/navigation-bar` needs a `locale.read` grant in `config/module.json` for its translated settings page (owner decision).
- [ ] **Island gaps left:** screenshot/OCR flows, a shader reveal, one island per output, and a scripted file shelf using native file drag and drop.
- [ ] The island timer counts ticks, so it probably pauses during suspend (unverified).
- [ ] Show `player_name` instead of the raw MPRIS player name in `zenith-dashboard`, `compact-controls` and `folio-spread`.
- [ ] The compact island's equalizer draws about 63 frames a second while music plays; decide on a lower rate (owner decision).
- [ ] Owner: approve or decline @mesh/xdg-places' optional xdg-open grant (High) in config/module.json; until then Tapedeck's tapes list and manage shortcuts but open answers open_not_permitted. Then try it on live Hyprland: right-click, focus return, a real open.
- [ ] Host API to open a path with its default application (exec.open-path → mesh.open_path, or file arguments for mesh.launch_app). @mesh/xdg-places uses a fixed sh script around xdg-open because launch_app takes no files and mesh.dbus_call cannot pass the fd the portal's OpenFile needs.
- [ ] Move the remaining hand-drawn confirmations and menus (Tapedeck session menu, the other shells' power menus, tray drill-down, Settings keep/revert) onto @mesh/overlay-kit and give Paper and Liquid Glass a first consumer.

## 2026-12-30 parallel sweep — follow-ups

- [ ] **Package previews hold the control-plane lock while fetching.** `plan_install` keeps a `PackageTransaction` open during Git fetches, so a settings write waits for the download.
- [ ] **Interrupted fork rebase cleanup.** `roll_back_rebase` deletes its staging directory in directory order; a crash after `originals` but before the journal makes `recover_fork` fail for good. Delete the journal first. Rebase takes no package lock, so two rebases of one fork can undo each other. Found by reading.
- [ ] **Default rollback after a branch.** After 2 → 1 and a new change 3, `rollback` selects 2 rather than 1. Needs the parent generation in `mesh.lock`. Found by reading.
- [ ] **Settings repair and a pending graph candidate.** A settings-only file event does not reconcile when the profile is unchanged, so a graph candidate rejected for broken settings waits for another graph event. Found by reading.
- [ ] **A revisited Settings page recreates every keyed row runtime**, about 15% of a page switch. `docs/spec/03-components.md` unmounts keyed children missing from the new tree; `docs/frontend/elements.md` says only an item leaving a keyed `{#for}` unmounts. Decide whether a hidden page keeps its rows (memory, live effects, service demand) and align the two documents.
- [ ] `continuous` axis motion (trackpoint, button scrolling) is scaled like a wheel; check on hardware whether it should be 1:1. The dev-window backend passes minifb's wheel delta through without inverting it, so it seems to scroll backwards.
- [ ] Negative `animation-delay` and `transition-delay` are clamped to 0, and a fractional `animation-iteration-count` parses as 1. Both need the style types in `mesh-core-elements` to carry them.
- [ ] A transition with zero duration and a positive delay applies at once; CSS holds the old value for the delay. Following CSS would delay state changes in themes that zero the duration tokens but keep authored delays (`@mesh/glass-bar`). Owner decision.
- [ ] Under reduced motion each style animation pass clears every keyframe instance, so a restyle of an animated node recompiles its stops. Keep the finished instances instead.
- [ ] `hyprland-input` and `hyprland-display` drop events that arrive while `on_poll` reads. Clearing `dirty` first needs a live Hyprland check that their own restores do not re-trigger it.
- [ ] `hyprland-wm`, `hyprland-surface-geometry` and `hyprland-display` publish empty state after one failed socket query; keep the last state and retry as `hyprland-apps` does.
- [ ] `status-notifier-tray` re-reads every item over D-Bus each 10 s although its signal subscriptions are live. `mpris-media` never restarts a `playerctl --follow` that exits and reads `prefer_spotify` only at start. `networkmanager-network` maps unknown connectivity to "none".
- [ ] Verify on hardware: long Wi-Fi, VPN and Bluetooth attempts, a PipeWire restart, a returning backlight.
- [ ] An entity in template text is lost: `<text>a &amp; b</text>` parses to two text nodes without the `&` (quick-xml reports `GeneralRef` separately and `parse_markup_impl` ignores it).
- [ ] The LSP formatter changes `amber-console/src/main.mesh:212` again on a second pass; the long nested call comes back different from stylua.
- [ ] While a new block name is being typed between two blocks, the tooling scanner drops every later block, so script symbols and completion vanish until the tag is complete.
- [ ] Template go-to-definition resolves any word, also plain text, to a script symbol of the same name.
- [ ] Text fields cannot paste: the Wayland backend never reads a selection offer. Needs a clipboard read and filtering of control characters.
- [ ] Text fields have no undo, double-click word selection or Shift+click.
- [ ] Caret, selection and pointer placement measure the logical prefix, so they are wrong in right-to-left and mixed-direction values. Needs cluster positions from the shaped layout ([07 §7](spec/07-i18n.md)).
- [ ] `number-input` accepts `.` and `-` anywhere and rejects the decimal comma of a Slovak numpad.
- [ ] A warm text-layout cache hit costs about 2 µs per measure (`label_page_and_ticking_list_profile`); find what it spends beyond two key hashes.
- [ ] A settings reload rejected for an unreadable profile warns again on every check until the file is fixed; log it once per file state.
- [ ] Verify output hot-plug on a live compositor: roots now stay on their output, tested only on the testing backend.
- [ ] `<icon size>` host lookups ignore the device scale, so PNG-only themes use the 1× directory at scale 2.
- [ ] Text in a tight row does not shrink to its longest word. A fix existed and was left out: it added about 3 ms of layout to each Settings resize frame and no shipped profile visibly needed it.
