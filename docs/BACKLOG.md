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

- [ ] Window title bars (`tools/hyprland-titlebars`) and the Windows XP desktop are unverified on a physical Hyprland session: multi-monitor drag, XWayland and fullscreen windows, and coexistence with `hyprglass`. They were checked only in a nested Hyprland 0.57.2.
- [ ] `@mesh/glass-dock` uses eight literal colours without `mesh-allow-literal`, so `shipped_ui_and_theme_reads_use_the_semantic_contract_or_local_tokens` fails.
- [ ] A container with only an `aria-label` shows it as a tooltip (hover an empty part of the Windows XP taskbar: "Open windows"); 09 §1 gives tooltips to `title` alone.
- [ ] Text without an authored `color` is white: the surface root starts from the core default instead of the theme's `node` colour, and inheritance then overrides `node { color }` everywhere (04 §1). Every shipped component sets its own colour.
- [ ] Runtime-revision restart (`mesh.minRuntime`, 2026-12-25 log) is unverified on live Hyprland: `mesh.packages.restart_shell` executing the rebuilt binary under the compositor's session, and the held-module toast and Settings → Diagnostics Restart button on screen.
- [ ] Map `InstalledModuleGraph::runtime_incompatibilities()` to the module health record when [02 §5](spec/02-installation.md#5-health) health lands; today it reaches users only through `mesh.packages.runtime` and `mesh.diagnostics` issues.
- [ ] `mesh-shell test` cannot stand in `mesh.diagnostics` or `mesh.packages` ("provided by the shell itself"), so the Diagnostics page rows, its Restart button and the diagnostics toasts have no module tests; let the harness seed core service state.
- [ ] Nothing checks that a commit adding module-facing runtime surface raises `RUNTIME_REVISION` (01 §3.5); decide whether a CI check over the manifest schema, host API table and built-in contracts is worth it.
- [ ] Settings → Display arrangement: unverified on live Hyprland (harness `ui:drag` tests and `shell.outputs` config/settings plumbing landed 2026-12-20).
- [ ] Settings → Display orientation needs hardware verification of session restoration and timed reversion on multiple physical displays.
- [ ] Display profiles (`mesh.display` 1.4) are unverified on live Hyprland (apply in one eval, disabled-output `hl.monitor` rule, passive hotplug auto-apply, restore after a session change). See the 2026-12-18 and 2026-12-20 log entries.
- [ ] Decide whether `mesh-shell start` should set `AMD_DEBUG=useaco` on radeonsi (before threads, beside the EGL vendor choice): it saved about 31–40 MB RSS in headless Glass by keeping LLVM's shader compiler out of the process (2026-12-14 performance log), but it is a Mesa debug flag and needs live checks on the owner's GPU.
- [ ] `shell.fonts.ui_family` replaces every typography token, so a theme cannot keep a separate display face; decide whether the user's family should apply to body text only.
- [ ] Re-check after the 2026-12-16 overflow-copy placement fix (copies were drawn one box size up-left of their node); if these are gone, delete this item. Content-changing children of absolutely positioned boxes leave stale copies on screen (kiln shelf plank painted twice, a sorbet bubble that grew past its box), sometimes outside the surface's own area; the damage apparently misses their old bounds. Not reproduced on 2026-12-14 (see that day's log): CPU parity tests and headless sway sessions (GPU, scale 1 and 1.5) show no stale pixels; reproduce on Hyprland before changing damage.
- [ ] Full-screen background/bottom-layer surfaces sometimes take over 7 s to appear after a profile switch; the 1px-strip variant was fixed on 2026-12-15 (configure answered within the first frame), but the slow variant was not reproduced. Check on live Hyprland.
- [ ] Material layers above 4 MP (`MAX_LAYER_PIXELS`) silently drop the effect at 2880×1800.
- [ ] On-demand layer surfaces get keyboard focus only from a click: at Desk start no MESH surface holds focus, so Tab and keybinds do nothing until the bar is clicked (sway and Hyprland both give layer focus on pointer press). Document a compositor bind to `mesh surface focus`, or decide whether a root may ask for focus once at start.
- [ ] A widget-board overflow copy (an `xdg_popup` drawn for a card past the board's edge) stacks above the bar's own popups, so the board can cover an open bar menu; overflow copies need a stacking rule below popups that belong to other surfaces.
- [ ] Provider settings cannot be written while their backend is outside the active graph (`apply_provider_setting`, `shell/profile.rs`); `mesh.packages` does not list the modules used by each composition, so Settings hard-codes which modules draw a wallpaper.
- [ ] Memory next: Luau per-VM size-class pages (~15 MB over 17 VMs at Desk) and mlua's default `require` in every VM (1.15 MB, needs an mlua option); mesh-shell `.text` 37.8 MiB private.
- [ ] `wf-recorder` runs `pgrep -x wf-recorder` every 30 s to notice recordings started outside MESH. No host API observes processes or lists `/proc` (`mesh.read_file` needs a known path and `fs.watch` cannot see a process appear), so it stays a poll until one exists.
- [ ] Graphite's promoted launcher popup does not repaint typed search text until the next key (same shared launcher repaints fine in other shells); the launcher title is sometimes measured before its font loads ("Applicatio…"). Neither reproduces in headless sway as of 2026-12-16 (see log); check on Hyprland before changing core.
- [ ] Fit-content layer roots are still laid out at the 1px placeholder before the first configure, and text without a `max-width` in a content-sized container still measures unwrapped.
- [ ] Desktop preset previews show the theme palette. Publish resolved roots and surface anchors in `mesh.packages.profile_details` to preview bar and dock positions too.
- [ ] Overlay-layer surfaces (Settings, dashboard, launcher popups) cannot frost what lies beneath them: `backdrop_frame` (`shell/src/shell/runtime/render/backdrop.rs`) samples the wallpaper only for background layers and reserved bar extents, so without compositor blur (headless sway) a translucent fill shows other surfaces sharp. Liquid Glass fills are now 97–100% opaque; a translucent theme needs compositor blur. Lock surfaces could sample the wallpaper directly (nothing else is visible), which would let the lock screen drop its `<image>` copy.
- [ ] Verify first-open keyboard focus on live Hyprland for Settings, launcher and profile menu. Check Amber CRT’s Shift+F1, F4, F10 and prompt refocus after Escape with working keyboard input.
- [ ] Host icons with no `-symbolic` variant keep the colours their theme tuned for one panel background (Papirus app-category icons in the Settings nav); let a theme name an icon theme per mode, or pick the light/dark variant of a host theme family by the active colour scheme.
- [ ] Observatory Tab order (UX report 2b): the report's "jumps between unrelated controls" did not reproduce headless (instruments card walks tools, B/s, bit/s, Pause, minus, Today, plus; the shelf walks dots, status, Apps, Shell). Re-test with the Network transfer sample steps visible before closing.
- [ ] Liquid Glass "placeholder bar for about 4 s after a profile switch" (UX report 2a) does not reproduce headless (desk to liquid-glass settles in about 1.3 s; see the 2026-12-18 log entry). It is probably a provider with a slow first snapshot (PipeWire, UPower, weather) adopted after the 250 ms wait and showing contract defaults; check on real hardware with `mesh_timeline` provider snapshot lines.
- [ ] Continue extending the theme and component collection and improving shell interactions after the first ten themes and fifty components.
- [ ] Settings pages and shell surfaces: add the controls that have no backend yet (Wi-Fi static IP/DNS and metered connections, Bluetooth per-device rename, per-app sound routing, keyboard layouts, screen reader, sticky keys, banner position, notification grouping, lock-screen content, privacy indicators, device rename). [Design](../.planning/todos/pending/2026-11-08-settings-and-shell-surfaces.md).
- [ ] Session lock follow-ups: verify `mesh-shell lock` on live Hyprland (only unit tests and the testing backend cover it; every-output lock UI shipped 2026-12-20). A `transform` on the lock screen's wallpaper `<image>` paints the missing-image marker instead of the image, so its edges stay blur-faded (no oversize/scale workaround works; `calc()` widths paint nothing).
- [ ] Measure per-target resource-tracking overhead on unchanged, idle frames. The dock profile covers hover during Settings preview loading.
- [ ] Validate independent text size and shell scale in a running shell, including controls, profile switching, popup geometry and accessibility. [Design](../.planning/todos/pending/2026-11-06-shell-scaling.md).
- [ ] Measure end-to-end theme, font-family and size changes across visible surfaces and resource readiness, including compositor presentation feedback; preserve valid retained work and final-value correctness.
- [ ] Isolate hyprglass/compositor GPU cost during widget resize; native-namespace replay confirms plugin draws and removes parent rebuilds, but plugin stage timers remain disabled and display latency is unmeasured.
- [ ] Measure per-module signature verification cost during graph loading; signed modules currently launch serial verifier processes. [Audit](../.planning/codebase/audits/2026-10-27-whole-codebase/INTERIM.md).
- [ ] **Component test harness, remaining:** a width for a fit-content widget (`width` only affects surfaces that span; a bar mounts correctly); a screenshot that composes popups onto the parent; `mesh.packages` and other shell services cannot be given test state (one `test` profile). `tap()`/`click()` on Pocket's dock buttons reach no button (Enter works; the real pointer does), so pointer-activation tests there fall back to keys. Cause: a mount without `width` leaves a full-screen root at 1×1, so hit testing culls the dock; a fix that sizes a collapsed root to the output is on branch `worktree-agent-ae4ece9751e1dddbc` but its regression test still fails. Later mounts still spend ~200 ms (debug) on resource and theme preparation a run could share. [Design](../.planning/todos/pending/2026-12-17-component-test-harness.md).
- [ ] **An inner key change in a nested keyed list rebuilds the surface**, as does a changed item whose inner loop iterates a call or a script member. Reconcile the inner loop's keyed children in place (insert, remove, move) instead. Deferred until a shipped surface does this per frame: the saving is about half a millisecond on rare events (2026-12-18 performance log).
- [ ] Correlate input and service changes with `display_latency` (commit to presentation feedback is recorded); still missing is the link from the originating input or service event to that commit, and the compositor presentation timestamp. [Audit](../.planning/codebase/audits/2026-10-27-whole-codebase/INTERIM.md).
- [ ] Retire profile-inferred dependencies that only an interface-blocked root needed; the profile closure enables them as roots before graph resolution blocks the frontend, so they stay active. [Audit](../.planning/codebase/audits/2026-10-27-whole-codebase/INTERIM.md).
- [ ] Align icon coverage advice with live alias, dash fallback and owner-scoped resolution; advice can report gaps for icons that resolve. [Audit](../.planning/codebase/audits/2026-10-27-whole-codebase/INTERIM.md).

- [ ] Build interchangeable shell compositions, configurable `.mesh` components and independently switchable themes that can realize the diverse [shell references](reference/shells/); the full range is not yet available.
      Support live shell and theme switching and hot reload with a polished transition effect, respecting reduced-motion preferences.
      Plan, shell list and order: [reference shells](../.planning/todos/pending/2026-10-27-reference-shells.md).
- [ ] Crossfade the appearance-switch cases that still snap: open popovers and tooltips (only parent surfaces keep a pre-switch frame), surfaces whose size changes with the switch (a font change on a content-measured bar), and icons whose new raster lands after the fade. Mixed frames also repaint the whole surface each frame (~+150 ms CPU per Glass switch, 2026-12 performance log); repainting only once and mixing two retained frames would be cheaper.
- [ ] Patch changed props through retained child bindings; parent-preserving child-subtree refresh is shipped, but the child template and conservative surface finalization still run.
- [ ] Finish the keybind system: "reassign all" in the help window; `mesh-shell keys hints` for compositor binds (`keys help` and `surface` commands ship); ordinal keys for repeated items; verify key hints on a live GPU surface and in promoted popups. The Settings keyboard page (`key_priority`, hint mode, corner) and inline remap in the help window ship. Design and status: [keybind system](../.planning/todos/pending/2026-10-28-keybind-system.md).
- [ ] Verify `@mesh/hyprland-config` on a live Hyprland session: `hyprctl eval` of the generated binds, `hl.unbind` replacing earlier binds, the guarded include across `hyprctl reload`, and theme switches regenerating it. Also verify the window looks every shell now applies: square windows in Amber CRT/Paper/Tapedeck, `decoration.shadow.sharp` accepted by `hl.config`, shadow/blur turning off and back on across a shell switch, and Settings → Appearance → Windows writing the `window` overrides. Only unit tests and a stub `hl` API have run it.
- [ ] Verify the `glass` part on live Hyprland: `hyprctl plugin load`/`unload` of hyprglass (unload was never run), `hl.plugin.load` from the include at startup, `MESH_GLASS_APPLY()` with Glass-bar strength, and switching Glass → another shell → Glass. Then drop `~/.config/hypr/custom/hyprglass.lua` from the owner's dotfiles.
- [ ] Implement `hyprland_global_shortcuts_v1` so compositor binds can use `hl.dsp.global("mesh:<action>")` instead of starting `mesh-shell` per press; today binds exec the CLI.
- [ ] Let the generated Hyprland include drop chords MESH replaces from the `@mesh/hyprland-keybinds` cheatsheet; it lists both the original and the MESH bind for a chord.


- [ ] Investigate intermittent fractional retained-layout parity: the full shell matrix can disagree
      with full layout at `fractional/1024/1024/0`, while an isolated rerun passes.
      Also diagnose forced-reference collapse at `grow/1024/1024/0` in debug; release passes.

- [ ] Prevent scheduler contention from exhausting the frontend callback wall-clock budget before
      a component initializes; the inspector can render an error placeholder under CPU contention.

## Shell design capabilities

Scope and source evidence: [capability assessment](../.planning/todos/pending/2026-11-13-design-capabilities.md).

- [ ] Verify and document kerning/tabular-number shaping, tracking and leading end to end; feature plumbing and spacing exist, but real-font measurement/paint and fallback behavior need coverage.
- [ ] Add font metric sizing and readable text measures (x-height adjustment, `ch`/`ex` or equivalent), plus optical/baseline alignment guidance; current dimensions do not expose font-relative measures.
- [ ] Design bounded widow avoidance/balanced UI wrapping; ordinary wrapping does not establish last-line quality or locale-safe balancing.
- [ ] Define layout-shift prevention for delayed resources and font replacement, with intrinsic-size reservation and stable counter/placeholder examples; verify existing sizing mechanisms before adding APIs.
- [ ] Define touch-target sizing/hit expansion and theme affordance checks; cover overlaps, transforms, clipping, semantic bounds and actual touch delivery rather than relying on scrollbar hit slop.
- [ ] Investigate an intermittent default-parallel renderer test hang. Four GPU scene workers stalled together in a futex wait and pass in isolation.
- [ ] Safe-area insets from compositor-side occlusion: components read MESH-owned per-output insets and the work area as `surface.safe_area` / `surface.work_area` (2026-12-20); still open are insets from foreign layer surfaces and windows, and a defined fallback on compositors that do not report them.
- [ ] Combobox follow-ups ([10 §1.1](spec/10-keyboard.md#11-editable-combobox)): ship a themed combobox component in `@mesh/overlay-kit`; move the other launchers (`app-launcher`, `launchpad`, `pocket-workspace`, `dynamic-island` search) from hand-written Enter/arrow handling to `listbox`; inline completion and multiple selection are unbuilt.
- [ ] Carry the combobox `active_descendant` relation through the frame semantic snapshot (`elements/src/frame.rs`) and the AccessKit adapter; only `AccessibilityTree` publishes it, and `select`/`option` still project as a menu.
- [ ] Verify progressive-disclosure focus, semantics and lazy-child lifetime; publish nested/advanced-settings patterns using existing details/popovers rather than a new element.
- [ ] Complete resolved-trigger animation origins and stable-key stagger authoring; origins/delays exist, but constrained popup placement, dynamic lists and reduced-motion behavior need a documented contract.
- [ ] Verify interruptible animation lifecycle across keyframes, delays and surface show/hide; sampled transition reversal exists, while cancellation/completion and rapid-toggle behavior need coverage.
- [ ] Add explicit perceptual color interpolation with OKLCH hue/alpha/gamut rules; OKLCH parsing already exists and does not imply perceptual interpolation or wide-gamut presentation.
- [ ] Design scoped shared-element transitions with ready destinations, geometry/clip mapping, cancellation, focus and reduced motion; start within one surface before proving cross-surface support.
- [ ] Layout animation stage 4, rest: moved nodes already replay their scene recordings, but every moved node is still a dirty display entry (full `collect_display_entries` past the sparse threshold) and a full-surface repaint (`surface_pixels_invalid`). Express painted rects relative to the parent so a moved subtree is one dirty root, then restore partial damage; first confirm the frame-time win of the recording change on a quiet machine (2026-12-14 performance log). [Design](../.planning/todos/pending/2026-12-09-layout-animation.md).

## Change-proportional frame pipeline — next implementation priority

Frame cost scales with tree size times about ten passes, not with what
changed; scoping single passes buys only 3–10% each. Do these in order before
other performance work. Evidence, the Qt Quick / GTK4 comparison, exit
criteria and the items folded in here:
[design](../.planning/todos/pending/2026-10-21-change-proportional-pipeline.md).

- [ ] **P3 / D1 (deferred pending runtime tracking):** Record compound-table
      writes instead of comparing every compound global as JSON. Indirect list
      reads still compare every item.

## 2026-09-30 block review and module-architecture direction

Ordered by implementation priority: finish a tier before starting the next
unless an item says otherwise. IDs point into the
[block review](../.planning/codebase/audits/2026-09-30-block-review/REPORT.md)
(evidence and tests). The `A*` module-architecture items have landed; see the
October log.

### Priority 8 — Structural mechanics

- [ ] **UI-09 (remaining elements):** Migrate buttons, toggles, tabs and menus onto the per-element behaviour table in `mesh-core-interaction` (input caret/selection and slider Home/End/Page landed 2026-12-20).

## Dynamic island follow-ups (found 2026-12-16)

- [ ] **Outside-click dismissal for layer surfaces:** an expanded island closes on Escape or its own
      controls, not on a click elsewhere; a layer-shell root has no outside-pointer signal. Needs a
      core focus-grab or outside-press event for top-level surfaces (popups already have one).

## Glass shell follow-ups (found 2026-10-20)

- [ ] Restyle the Glass profile's layout after the liquid-glass desktop reference: one frosted top bar with system readouts, tray and a quick-icons pill, a top-right control center of pill tiles, and a left column of media, clock, weather and calendar widgets. The frosted material and its tokens have landed; the bar, control center and widget layout have not. [Design](../.planning/todos/pending/2026-12-09-liquid-glass-desktop.md).
- [ ] **Settings theme switch may not repaint:** reported 2026-10-21 as needing a tab change; not
      reproduced on `1d50170a` (layer and window roles, file and click paths). Capture a repro.
- [ ] **Effects miss some writes:** a component `effect()` that reads a public field set by its Re-check after the 2026-12-15 table-read fix; if `notes` and `widgets` now re-run their effects, remove the `@mesh/glass-widgets` workarounds and delete this item.
      parent's markup (a table, as `notes`) ran once with the default and never re-ran, and a root
      handler run through `call_namespaced_handler` wrote `widgets` without re-running the effect that
      reads it; template bindings and input-dispatched handlers were fine. `@mesh/glass-widgets` works
      around both (template-derived note rows, explicit `refresh_board`).
- [ ] **Absolute component roots:** `position: absolute` on a component's root element is resolved
      against an in-flow wrapper, so it lands after its parent's in-flow siblings; hosts wrap it in a
      positioned box today. Either position the root itself or document the wrapper.
- [ ] **Layout-animation ghosts on layer surfaces:** re-check after the 2026-12-16 overflow-copy placement fix; absolutely placed component roots whose position
      fields arrived after mount left stable stale copies of the cards on the live `glass-widgets`
      surface (headless sway, not with reduced motion). Reproduce with a field-positioned child.
- [ ] **Click headless controls by accessible name:** testers hunt pixel coordinates. A
      `headless-shell click-text` needs a raw `tree.find` ([11 §3.1](spec/11-automation-ipc.md))
      returning output-space geometry; the shell knows surface-local bounds but not where the
      compositor placed layer surfaces (anchors, margins, exclusive zones) or popups.
- [ ] **Module health, the rest of [02 §5](spec/02-installation.md#5-health):** the install-time probe, a `mesh-shell doctor` report over the health records, probes of native libraries, fonts and binary versions, and `unsupported_operation` reporting `degraded`. The runtime record, reports and re-checks are shipped.
- [ ] **Health reports from frontend components:** `mesh.diagnostics.healthy()/degraded()/unavailable()` exists for backend providers only; a component's health comes from supervision. Needs a typed frontend effect through the ABI and a report that ends with the instance.
- [ ] **Refresh graph findings after a dependency returns:** the committed graph keeps its build-time `missing_required_binary` diagnostics, so the debug inspector's graph view and `unmet_backend_requirement` statuses stay stale until the next graph commit; module health itself follows the probe.
- [ ] **Hot reload after a manifest gains an interface:** merging the widget board (new
      `mesh.system` read and capability) into a running shell raised a "frontend runtime
      @mesh/glass-widgets#default" diagnostic on the live desktop; a fresh start loads it cleanly.
      Capture the diagnostic and reload the component's grants with its source.
- [ ] **Initial queries on differing outputs:** before Wayland reports placement,
      a new surface has no unambiguous output-size hint. Resolve first-paint
      container queries without guessing an output or sizing content from a placeholder.

## Glass shell core gaps (found 2026-10-17)

- [ ] **Parallel GPU tests deadlock in Mesa:** `mesh-core-render` GPU scene-worker tests intermittently hang in
      `eglDestroyContext` on radeonsi. Serialize EGL context creation and teardown, or run those tests one at a time.
- [ ] **Windows under reserved glass:** a bar or dock that samples the wallpaper does not see a floating window
      or a workspace animation beneath it. The geometry provider would need window rectangles that follow drags.
      Multi-output source sampling remains untested.
- [ ] **Liquid merging:** neighbouring glass panes cannot flow into one shape. It needs a container whose
      children share one smooth-union distance field for the lens, fill, border, hit testing and blur regions.
      Add `saturate()` and `brightness()` to `backdrop-filter`, covering the live-filter and raster lens paths too.

## Performance gate repair

`finalized_memo_and_selector_dependency_profile` is fixed (recovered from 0.68–0.70× to 59–62×; 2026-12-20 performance log); run the full `tools/check-performance` gate on a quiet machine to check and record all later metrics (including the Lane 1 context overhead).

## Adaptive component ecosystem

One widget in any shell and any design language: context keys, layered layout preferences (dock side), patterns, skins and content templates, language/palette axes, fit report and composition lint, anchored overlays, morph forms.
[Design](../.planning/todos/pending/2026-12-16-adaptive-component-ecosystem.md) (§7 execution plan and module inventory, §12 code findings). Approved in full 2026-12-16; in progress by lanes 1–13.

- [ ] **Side props that need the script read (lane 2b):** `side=` on launchers, profile switchers and popovers (`glass-bar`, `phosphor-rail`, others) and Zenith's `edge` frame-part prop still restate the edge; mirrored popovers rely on the compositor's flip and overlap the rail by its margin.

## Module system rethink

Bundles as the distribution unit, domain UI modules with named exports, headless
models shared across shells, host presets.
[Design](../.planning/todos/pending/2026-12-16-module-system-rethink.md) (§7
migration plan, §8 open questions for the owner).

- [ ] Domain models (step 4, ecosystem lane 3): all 11 Luau domain models (audio, brightness, power, clock, Bluetooth, network, media, workspaces, system, weather, notifications) and `settings/prefs-page.mesh` are ported; only `media-pill` (TypeScript) still reads `mesh.media` directly because the models are Luau.
- [ ] Step 2 is partial (75 of 327 bindings removed): sole-provider inference covers only required `uses.interfaces`, and most shell UI declares domain interfaces optional, so 226 bindings are the only thing that starts their providers. Either let activation start a sole provider for optional interfaces (spec 01 §5) or move them to step 3's host preset.
- [ ] Owner decisions in §8 (bundle name and file, host preset, theme binding,
      shells kept in core) before steps 3, 5–7 and 9–14.
- [ ] Record a release frame-cost measurement for the named component export child-only prop refresh (`refresh_local_component_props` landed 2026-12-20).

## Authoring model

Goal: components written as plain Luau, with the framework owning dependency
tracking, validation and scheduling.
[Review and evidence](../.planning/todos/pending/2026-10-10-authoring-model.md).

- [ ] Authoring ergonomics plan ([design](../.planning/todos/pending/2026-12-16-authoring-ergonomics.md)): lint sweep of redundant `pcall(require)`/`import("mesh.i18n")`, the rest of P7 (4) (proxy `state`-versus-scalar comparison lint, "binary predates `mesh.x`" message), typed change payloads with `bind:value`, porting the rest of F1 to `computed()` and finishing the import sweep (158 `.mesh` files under `modules/frontend` still use `effect`, not all as derived values; modules without component tests need one first), provider handler arguments. Owner questions in its last section.
- [ ] Narrow compound public inputs and captured template-helper dependencies;
      tables and function calls still use conservative invalidation.
- [ ] Pending values for non-confirmable proxy methods: `stateBinding` covers confirmable ones; media seeks use `media.seeker()`. Decide whether a general `mesh.pending` helper has another user.
- [ ] Effect order changes outcomes: any `effect` that reads `props` (even `local w = props.card_width`) registered
      before `media-card`'s media effect makes `desktop_seek_drag_keeps_preview_until_release_and_acknowledgement`
      show 140 after the acknowledged 141 sample; every earlier step matches. Find why the media effect misses it.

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
- [ ] Connect live frame textures to compositor-portable window capture with
      core-owned consent, DMA-BUF buffers and fences, and a shared-memory fallback. [Design](../.planning/todos/pending/2026-11-25-native-window-capture.md)


## 2026-09-01 whole-codebase audit — new open tasks

New findings from the 2026-09-01 audit synthesis, sorted by audit section and
grouped where one implementation should resolve several findings. Detailed
evidence and test workloads are in the linked reports.

### Section 02 — Module system and installation

- [ ] **S02-LOGIC-003 / S02-LOGIC-011:** Bind activation candidates to the
      same store generation and independently verified source revision; source
      revision provenance remains lock-only. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/02-module-system-and-installation.md)
- [ ] **S02-LOGIC-013:** Add generation-aware package garbage collection that
      retains active, rollback, and in-flight journal objects while reclaiming
      only unreferenced immutable content. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/02-module-system-and-installation.md)
- [ ] **S02-PERF-001 / S02-PERF-002 / S02-PERF-004:** Move blocking
      package/Git preparation off the shell request path, avoid broad no-op
      backups, and share parsed manifests/passes. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/02-module-system-and-installation.md)
- [ ] **S02-PERF-003:** Replace whole-catalog authoring refresh hashing with
      watcher/content-index revisions and retain full hashing as a recovery
      fallback. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/02-module-system-and-installation.md)

### Section 03 — Service contracts

- [ ] **S03-PERF-001 / S03-PERF-002 / S03-PERF-003 / S03-PERF-004:** Publish immutable service catalogs once per graph
      generation, reuse compiled dispatch/schema data and per-turn service
      views, and bound pending calls/events; add the specified fan-out/load
      measurements before changing representations. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/03-service-contracts.md)
- [ ] **S03-DEAD-001 / S03-DEAD-003:** Make compiled contracts the canonical
      source for the Luau proxy, operation authorization and LSP; shell
      validation already uses them. Keep raw declarations only behind explicit
      compatibility/tooling adapters. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/03-service-contracts.md)

### Section 05 — Localization and i18n

- [ ] Reduce remaining localized component-mount runtime and tree setup cost;
      storage recovery filtering is bounded, but host API installation and child runtime setup remain expensive.

### Section 06 — Host resources and icon packs

- [ ] **S06-PERF-001 / S06-PERF-002 / S06-PERF-003:** Measure and narrow icon/font resolution and resource
      invalidation by pack, alias, revision, and requesting owner while keeping
      deterministic fallback order. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/06-host-resources-and-icon-packs.md)

### Section 07 — Component language

- [ ] **S07-PERF-001 / S07-PERF-002 / S07-DEAD-002:** Share lexical/component
      AST work and CSS value/selector lowering between runtime and tooling,
      measuring incremental parse and dependency/style validation workloads. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/07-component-language.md)

### Section 08 — UI element core

- [ ] **S08-PERF-001 / S08-PERF-002 / S08-PERF-003:** Measure and narrow retained layout/style work,
      text measurement caching, and semantic/layout snapshot traversal for
      localized changes while preserving stale-geometry safety. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/08-ui-element-core.md)

### Section 09 — Interaction and motion

- [ ] **S09-PERF-001 / S09-PERF-002 / S09-PERF-003:** Measure repeated hit-test/dispatch traversal,
      compiled animation timelines, and reduced-motion/visibility invalidation;
      share dirty revisions with rendering. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/09-interaction-and-motion.md)

### Section 10 — Frontend compiler and host

- [ ] **S10-PERF-001 / S10-PERF-002 / S10-PERF-003:** Cache tree/style preparation and recursive imports by
      content revision, and narrow effect/state observation summaries after
      measuring rebuild and service-update workloads. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/10-frontend-compiler-and-host.md)

### Section 11 — Luau runtime and sandbox

- [ ] **S11-PERF-001 / S11-PERF-002 / S11-PERF-003:** Measure shared-realm contention, host-boundary JSON
      conversion, and stream lock/overflow behavior under bounded workloads
      before changing runtime sharing or conversion paths. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/11-luau-runtime-and-sandbox.md)

### Section 12 — Rendering and paint

- [ ] A negative-scale transform (`scaleY(-1)`) on `<shape type="bars">` paints nothing; `@mesh/atlas-desktop` still mirrors its spectrum that way. `rotate(180deg)` works.
- [ ] **S12-PERF-002 / S12-DEAD-001:** Measure sparse retained display-list
      invalidation and consolidate proof, profiling, and production frame
      evidence into one bounded metrics model. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/12-rendering-and-paint.md)

### Section 13 — Surface policy and configuration

- [ ] **S13-PERF-001 / S13-PERF-002:** Compile effective surface policy by
      revision and expose field-group diffs so geometry-only changes do not
      trigger unrelated downstream work; measure merge, commit, and damage cost. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/13-surface-policy-and-configuration.md)

### Section 14 — Wayland platform and presentation

- [ ] **S14-PERF-002 / S14-PERF-003:** Separate region/geometry-only protocol
      work from paint and measure bounded input conversion/queue behavior while
      preserving ordering, damage, and acknowledgement semantics. [Audit](../.planning/codebase/audits/2026-09-01-whole-codebase/sections/14-wayland-platform-and-presentation.md)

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
- [ ] CPU/SHM mode repaints a whole in-surface glass panel for a small change inside it: one Amber console cursor blink costs about 37 ms of raster-worker time at 2880x1800 with Liquid Glass (SkSL lens on the CPU, 2026-12-16 idle entry). Bound blur-expanded damage to the changed node's sampling radius, or cache the lens output per panel.
- [ ] Meters fed by `mesh.system` no longer glide in Frost, Material and Observatory. Check the same in Prism, and re-measure what Observatory costs at rest now that its charts are single shapes (2026-12-24 performance log). Layout-animation stage 4 above would make gliding affordable again.
- [ ] A theme's `node { transition: none }` does not override Material's default transition in a running shell, though it does in the component harness (`@mesh/prompt`, probably `@mesh/amber-crt`), so every state change there animates for about 240 ms.
- [ ] Decorative stepped loops cost 1.5–4% of a core at rest (Phosphor sweep and ping, Nocturne twinkle: 4 frames a second each). Pause `animation: … infinite` on a surface the session has left idle, or give authors a per-animation frame budget.
- [ ] Diagnose the intermittent launcher scroll pixel change outside the viewport. Capture header resources and animation state when the comparison fails.
- [ ] A window resize still costs ~17 ms of shell-thread time per frame on Settings (`live_scroll_resize_load`): after the relayout every pass walks the whole tree (frame snapshot capture, retained fingerprints, display-list rebuild, annotation). Scope them to the layout's changed set.
- [ ] Settings scroll frames cost ~2 ms on the shell thread but present at most every vblank only while the GPU keeps up; display latency is 11–14 ms on the glass Settings surface. Measure GPU raster time per scene and what the glass backdrop costs while content scrolls.
- [ ] The parallax wallpaper picker misses a 120 Hz vblank on about a quarter of its scroll frames (`live_parallax_scroll_load`) while the shell thread needs 3.6–3.9 ms; measure GPU raster of the skewed panoramas.
- [ ] Starting helpers costs about 210 ms of kernel CPU at `desk` startup: the parent-death hook rules out `posix_spawn`, so each start forks the whole
      shell. Needs a spawn path that shares memory until exec, or a small launcher process (2026-12-25 performance log).
- [ ] Profile round trips keep about 65 MB RssAnon after the first Glass visit (Desk 98 → 163 MiB, 2026-12-14 performance log). Live heap grows only ~21 MB once and does not leak per trip; the rest is glibc retention from Glass allocations interleaved with long-lived ones. Try building the replacement profile's components after the old ones are dropped, or a separate allocator region for the shared Luau realm.
- [ ] Diagnose intermittent missing Appearance navigation in Settings on battery during the GPU replay. The translated tab was present with zero layout bounds after presentation.
- [ ] The backdrop keeps one output-sized prepared wallpaper copy per small blur radius on the CPU (20.7 MiB each at 2880×1800; radii below 4 px round to half pixels). Derive blurred copies at reduced size and keep GPU-uploaded copies GPU-only.
- [ ] A launcher keystroke that narrows 300 results to 111 costs about 8 ms (2026-12-24 performance log). Row reuse and instance-scoped rebuild were both tried and removed; rebuild-level finalization is most of what remains.
- [ ] A theme switch rebuilds every surface's tree: `theme_changed` drops all retained caches and invalidates script state, so `theme_switch_frame_cost_profile` spends 12.8 ms of a 25.9 ms first paint in `tree_build`. Restyling the retained tree instead was tried and paints stale colors: the flat restyle pass resolves `prop()` only from the surface root's props, so it first needs per-instance restyle of embedded components and their module theme layers (2026-12-11 performance log).
- [ ] Demand-driven providers idle only when nothing reads them, but hidden Glass surfaces read `mesh.system` (glass-dashboard), `mesh.wallpapers` (glass-wallpapers) and `mesh.time` plus visited pages' services (Settings `prefs-page`) inside effects, which count as demand, and recorded reads never expire. Decide how display-only effects of hidden surfaces stop holding demand without breaking OSD-style surfaces, and let recorded reads expire. [Design](../.planning/todos/pending/2026-12-10-demand-driven-providers.md).
- [ ] A wheel notch scrolls `dy * 28` px, and Wayland's continuous axis value for one notch is usually 15, so one notch may move ~420 px. Check against a real mouse and use `value120`/discrete steps if so.
- [ ] The live Island shell held 354 MB RssAnon where a headless session at the same output size reaches 150–173 MiB after heavy panel use. Compare again after a restart on the 2026-12-24 build, which reclaims after interaction.
- [ ] Capture the reported shell memory peak in its original workload. The release Glass replay covers startup and short surface-visibility cycles.
- [ ] Sibling `{#if}` branches that each produce a node sit at the same child position and so share node identity
      (id, key, transitions, hover, focus, caches). In Settings, swapping lazily built pages made the engine animate
      the old page's laid-out size into the new, not-yet-laid-out nodes: a 435 → 0 width transition read its own
      collapsed layout back as the target, so text stayed zero-wide and the surface asked for frames forever.
      Settings is fixed by giving each page its own slot column. A minimal pair of swapped branches does not
      reproduce it, so find the smallest trigger (embedded components laid out a frame after mount) and decide
      whether `{#if}` branches should carry their own identity, as `{#for}` blocks do.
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

- [ ] Hidden surfaces run their Luau effects on every service update: hidden `glass-dashboard` 1.5–2.2 ms per visualizer
      frame, hidden `radial-launcher` 1.6–2.5 ms per apps update (`glass_service_delivery_profile`). Defer effects on hidden
      surfaces that have no shell-side reaction, or narrow the effects themselves; this conflicts with "hidden surfaces still react".
- [ ] The per-turn wallpaper eligibility check still costs about 3.3 µs per idle turn against 0.2 µs without it
      (`backdrop_eligibility_turn_cost`): placement identity clones the output name and re-hashes geometry rows each call.
      Key the whole `BackdropFrame` on geometry-snapshot, placement and visibility revisions.
- [ ] Raster lens tiles skip grain, transformed panes and panes over about 390k px; measure large wallpaper-glass panels on CPU.

- [ ] A `transition` declaration in the platform stylesheet (`platform-defaults.css`, spliced ahead of the theme's
      `node` rule) changes 27 `mesh-core-frontend-runtime` results, e.g. `script_write_to_props_reprojects_into_css`
      reads 20 px instead of 36 px; an `opacity`-only rule does not. Find why before giving the profile hand-off a
      platform-wide fade; today only themes that declare it (`liquid-glass`, `glossy-glass`) fade the old shell.

- [ ] A frontend component that recovers from quarantine through a later hot reload comes back without its
      root surface styles until it is re-shown: `@mesh/glass-widgets` reserved its 320 px height at the top edge
      (margin and `exclusive-zone: none` lost), pushing every window down. Re-apply the surface's resolved
      placement when a quarantined component recompiles.

- [ ] A node that declares `animation` no longer transitions `transform` or `opacity`; toasts split into a slot that
      slides and a card that animates. Decide the CSS-compatible composition of the two and fix it.
- [ ] Under compositor-drawn glass (Hyprland), a fading node's glass does not follow its opacity: toasts entering or
      leaving show full-strength, sometimes square-cornered glass for 2–3 frames. In-shell glass fades correctly
      (slowed Glass toasts, headless, 2026-12-23); reproduce on Hyprland.

### Scan findings

From the 2026-11-11 code scan; none is measured. The fixed part of that scan is in the
[performance log](../.planning/log/performance-log.md).

- [ ] `synchronize_callback_references` re-evaluates every bound reference handler after each state sync, one per
      `{#for}` row. Needs a gate that still sees raw function globals reassigned in `_ENV`.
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
- [ ] Rotation transforms allocate a temp `PixelBuffer` and repaint the subtree
      per frame. Low priority until rotation ships; scratch-buffer reuse was
      measured and rejected (see log).

### Startup and catalog

- [ ] Glass's first paint still takes 300–430 ms from "core running": the bar
      alone is 120–190 ms wall for 75–110 ms CPU, the rest futex waits on the
      helper-spawn and resource threads. Tree builds share one Luau realm, so
      they cannot move off the shell thread as they are (2026-12-16 log).
- [ ] A profile switch loads the candidate graph on the shell thread
      (70–150 ms) and its commit still takes 170–210 ms, mostly the theme
      publish and service seeding; neither runs on a worker yet.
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

- [ ] Add component tests for the modules that still have none, by priority: `language-widget`/`language-popover`, `app-launcher` (needs a host to mount in), `debug-inspector`, `folio-footnotes`, `observatory-instruments`, `navigation-bar`, `halo-orb`. The last two rounds found 22 user-visible bugs in 25 modules.
- [ ] A service first read inside a handler reads as unavailable until its next publication; `prompt-shell` and `amber-console` read at setup to avoid it. The core cause is not confirmed.
- [ ] A popover that opens upwards animates a height change from its top edge, so a shrinking one briefly covers its trigger (Prompt opts out with `transition: none`).
      Anchor the layout animation to the popup's gravity edge.
- [ ] Windows XP's clock calendar was reported not to open on live Hyprland; it opens in headless sway, also after profile switches. Reproduce on Hyprland.
- [ ] The Material theme gives every `text` a fixed 22 px height and most themes extend it, so wrapping text is cut off unless its module sets `height: auto`. Change
      the theme default and re-check each shell's layout.
- [ ] A popover declared inside a clipped zero-size box opens, but its controls take neither keyboard focus nor `click()`; check eligibility from the open popup's root (cause read from code, not confirmed).
- [ ] Kiln and Workbench power cards: choosing an action by keyboard leaves nothing focused until Tab, and their disabled rows do not say the session service is missing.
- [ ] The Frost start menu moves focus 60 ms after a pane swap, so a faster Tab can be overridden; focus the pane when it mounts.
- [ ] Slovak text: the shared volume label reads "Hlasitost", the Frost menu cuts off "(aktuálna)", and Folio's date reads "24 december".
- [ ] Folio's lead track title cuts a very long word without an ellipsis.
- [ ] Graphite: the last letter of some handwritten lines is clipped ("for now", "two-point box"), and the margin clock shows no AM/PM with a 12-hour clock.
- [ ] Cyanotype's drawing polls its size every 5 s because element metrics are not observed; make them, or the surface's logical size, reactive.
- [ ] Expose a surface's visibility to scripts so tickers can stop while hidden (`zenith-dashboard`'s media page).
- [ ] Observatory's lunar almanac keeps the date it was mounted with after midnight.
- [ ] Owner approval: `service.wm.control` for `@mesh/window-switcher` in `config/module.json`; without it Enter activates the window's application instead of the exact window.
- [ ] Check `@mesh/window-switcher` on live Hyprland: `focus_window` over the request socket, and order and selection while the overlay holds keyboard focus. Only mocked so far.
- [ ] Type `mesh.insights` `usage` and `lyrics`; they are still JSON strings that `modern-bar`, Orbit's activity card and the lock screen decode themselves.
- [ ] Owner decision: `@mesh/coinbase-quotes` is off by default, as quotes were under `modern-insights`, so Orbit's market card says quotes are off until `enabled` is set; Dark Modern enables it. Decide whether Orbit should too.
- [ ] `mesh.quotes` carries one instrument per provider setting and no display name unless the user sets one; add an instrument list and names if a card needs several.
- [ ] Component harness: remount with the same scoped storage, so persistence is tested through the component; each `h.mount()` gets a fresh state directory.
- [ ] Component harness: `el:click()` on a native `<switch>` does not fire `onchange` (`el:tap()` and Space do). Fix it or document it.
- [ ] Map `edit-undo` and `edit-redo` in `@mesh/icons-material-symbols`; the Material toolbar shows Undo and Redo as text only.
- [ ] Material widget grid toward the 08 artboard: drag a widget back to the picker to remove it; device and photo widgets; a session widget needs new grants. On-grid buttons shrink to about 23 px next to the open picker at 1366 px. [Design](../.planning/todos/pending/2026-10-27-reference-shells.md).
- [ ] A focused element scrolled out of view gets no `onkeydown` (seen in the component harness); fix it or document it.
- [ ] Component harness: `h.mount` cannot give the height of a surface that spans its output's height, so `paper-margin`'s drawer is untested at real output heights.
- [ ] `ics-calendar` publishes nothing when its files exceed 64 KB together; reading them in pieces needs a changed exact `sh` grant (owner decision).
- [ ] Paper's agenda clips the time after some dates ("Sun Dec 27,") and says "Nothing in the calendar" when the calendar cannot be read.
- [ ] Publish `mesh.keybinds` to any consumer, not only while `@mesh/keybind-help` is visible (`sync_keybind_service_state`), so the island can list shell keybinds.
- [ ] Frontend `self.storage` flushes only on unmount, so notes written since then are lost if the shell is killed; flush dirty storage on an idle turn.
- [ ] Backend host API has no scoped file write or directory listing; `xdg-autostart` writes through a fixed `sh` script.
- [ ] `settings` `appearance-accent` image tests depend on the host's fallback font (body text falls back to another sans here) and predate the two new pages. Give the test a bundled font, then regenerate both images.
- [ ] Eleven profiles name wallpapers missing from `~/Pictures/Wallpapers/`; ship them or drop the paths. Profiles are owner state.
- [ ] Scripting test that a `.mesh` script sees global `t` without importing it; only component tests cover it.

## 2026-12-24 whole-codebase audit — new findings

From source review only; nothing here was reproduced.

- [ ] Continue the whole-codebase audit: every section now has a report, but 10 (compiler, host machinery, frontend modules), 11 (backend supervisor), 12 (GPU scene path, backdrop), 14 (state, input, popups), 15 and 16 (tests) have unread slices, and the cross-section review and inventory reconciliation remain. [Coverage](../.planning/codebase/audits/2026-11-06-whole-codebase/00-coverage.md).
- [ ] **S11-LOGIC-35:** `nmcli-network-details` passes Wi-Fi and hotspot passphrases in argv, readable in `/proc/<pid>/cmdline`. A fix over NetworkManager's D-Bus settings API is on branch `hold/wifi-passphrase-dbus`; it needs the owner to approve High grants that also permit `GetSecrets`. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S11-LOGIC-33:** `modern-insights` runs `collect.py` by a path relative to the shell's working directory, and its exec grant names that relative path. The host does not know a backend's directory: fixing it means passing the module root through `mesh-core-backend` and the shell's backend lifecycle into the script context, resolving a module-relative argument in `exec`, `exec_stream` and `can_exec`, and an `exec.argv` grant form that names the path relative to the module and rejects escapes. Default off. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] Owner approval: optional grants in `config/module.json` for `bluetoothctl-bluetooth` (read-only BlueZ properties) and `wallpaper-directory` (its cache check script). Without them both fall back to one process per device or image.
- [ ] Verify the 2026-12-24 provider fixes on hardware: non-UTF-8 SSIDs, a real Bluetooth scan, `cm` presets on live Hyprland, volume limits. They ran only against a mocked host.
- [ ] The backend host polls immediately after `start`, so providers that read in `start` read twice (hyprland-apps, -input, -display, -surface-geometry, power-profiles-daemon). Let core skip the first tick; existing tests rely on an immediate poll.
- [ ] `wallpaper-directory` scans and makes previews at start even with no consumer; its Rust tests mock no `has_consumers`.
- [ ] `sysfs-hardware` spawns `cat` for files `mesh.read_file` could read; it needs `fs.read` grants (owner decision).
- [ ] Before S11-DEAD-21, S11-PERF-25 and S11-PERF-26 can land: backends need library `require` or a host-resolved Hyprland socket directory; launchers must read state from `apps.apps` before `installed` loses its flags (`mesh.apps` 2.0); themes need a `wallpapers` manifest entry that core passes to the provider.
- [ ] **S11-PERF-25 (rest):** `mesh.apps` resends the whole `installed` list on focus changes, because running and focus flags sit on each row; move them out of the rows and update the launchers. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S11-PERF-26 (rest):** `wallpaper-directory` hard-codes Prism's ribbon image and its English name; move it to a theme contribution. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S11-DEAD-21 / S11-DEAD-22:** Six Hyprland providers each carry their own session-probe, socket and `eval` helpers (two `sh` spawns per start each); the doc comment in `scripting/src/lib.rs` still describes `mesh.state.set` and `mesh.service.bind`, which do not exist. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S10-DEAD-02 / -03 / -04:** Five `UiTag` variants have no constructor; `RuntimeGenerationIndex::register` and `sync` are identical; the compiler's `props_settings_schema` wrapper is test-only. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/10-frontend-compiler-and-host.md)
- [ ] Tooltip popups derive extent and window geometry three ways and only creation honours constraint_margin; a configure sets a larger extent than the shell paints, so the tooltip may present stretched and offset. Not reproduced. [Audit S14-LOGIC-33](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/14-wayland-platform-and-presentation.md)
- [ ] A hidden on-demand root with output: "every" (@mesh/monitor-identify) retires one output instance and mounts another each time the active output changes, because its home follows the active output. Keep the home stable. [Audit S13-LOGIC-31](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/13-surface-policy-and-configuration.md)
- [ ] Scroll-only frames leave the scroll owner's scrollbar-salted display entry stale (next full reconcile damages its whole box), and non-test debug builds empty the entry map on such frames. [Audit S12-LOGIC-36](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/12-rendering-and-paint.md)
- [ ] Text and input paint origins are clamped to zero, so text in a box translated past the left or top edge detaches from its box. [Audit S12-LOGIC-37](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/12-rendering-and-paint.md)
- [ ] GPU fault strikes are forgiven 60 s after resume rather than after a presented frame, so a worker that fails late on an idle desktop restarts forever. [Audit S14-LOGIC-36](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/14-wayland-platform-and-presentation.md)
- [ ] Switching font alias sets between surfaces advances the global resource-completion epoch and clears every surface's scene recordings; key recordings by alias set instead. Measure reuse with two surfaces. [Audit S12-PERF-22](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/12-rendering-and-paint.md)
- [ ] A material or primitive change on a surface with a scroll viewport is excluded from the sparse display-list path and rebuilds the batch index; find out why the guard exists and measure. [Audit S12-PERF-31](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/12-rendering-and-paint.md)
- [ ] Icon-font glyph masks are keyed by tint and a cold glyph is rasterized twice, so a colour transition queues a job and clears the recording cache each frame. [Audit S12-PERF-32](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/12-rendering-and-paint.md)
- [ ] Decide whether an explicit MESH_BACKEND=layer-shell should fail instead of falling back to the dev window. [Audit S14-LOGIC-32](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/14-wayland-platform-and-presentation.md)
- [ ] Surface transition plans, policy provenance and the per-resolution SurfacePolicyCompiler have no production reader, and the policy crate's role-change predicate lacks the lock rule the config crate enforces. Adopt them or delete them. [Audit S13-DEAD-31/32](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/13-surface-policy-and-configuration.md)
- [ ] Remove unused presentation and platform items (CompositorCapabilities, StubCompositor, StubClipboard, take_dismissed_popups, tests of local closures in backend/tests/scale.rs) and rename StubSurface, which is the shell's live surface record. [Audit S14-DEAD-31..33](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/14-wayland-platform-and-presentation.md)
- [ ] Decide the fate of the optional renderer adapters, RenderObjectTree and other test-only public API. [Audit S12-DEAD-31..33](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/12-rendering-and-paint.md)
- [ ] A selected provider that publishes another snapshot while its selection is being saved appears to start a second write, which is refused and fails the switch (`capture_pending_backend_update_at_identity`). Found by reading; needs a test.
- [ ] Find why three release tests fail independently of the 2026-12-24 work: shell `settings_scroll_frames_through_the_shell_stay_paint_only`, `frontend_module_activation_mounts_shipped_surface_live` and `theme_font_catalog_is_paged_and_read_authorized`.
- [ ] An input bound to a script value keeps its typed text when the script sets and resets the value within one frame, because the reset is detected by comparing painted values. Modules must call `set_value`; fix it in the input projection.
- [ ] Four more release tests fail at `b2c033e27`: shell `large_theme_snapshot_details_are_authorized_revisioned_and_lossless` (the theme list no longer fits the inline
      snapshot), frontend-runtime `dashboard_inbox_distinguishes_unavailable_empty_and_populated_states`, `media_wedges_hit_only_their_painted_sector` and
      `settings_detail_pages_render_service_data`. Decide for each whether the test or the module is wrong.
- [ ] `hovered_absolute_bubbles_damage_every_frame_they_leave` failed once in two full runs (`music/1`, 10 stale pixels at x=142). Hold its wall clock and find out whether the damage is really missing.
- [ ] **S15-LOGIC-37 / S15-DEAD-21:** The startup sound is dispatched before any provider has a command handler, so it never plays; the other five `shell.sounds` settings have no consumer. Dispatch on `mesh.audio` readiness and wire or remove the rest. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/15-shell-core-and-orchestration.md)
- [ ] **S15-LOGIC-38:** Decide whether a provider that fails while starting is retried or failed over; only supervised restarts re-enter supervision, so a transient startup error leaves the interface down for the session (`backend/lifecycle.rs:1381-1398`). Spec 01 §5 covers only "active" providers. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/15-shell-core-and-orchestration.md)
- [ ] **S15-PERF-23:** Dropping a pending profile preparation joins its resource worker on the shell thread; a second switch stalls for the unit in progress (`discovery.rs:606-617`). Measure, then hand the join to the reclaim worker. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/15-shell-core-and-orchestration.md)
- [ ] **S16-PERF-25 / S16-PERF-22:** Every LSP save rescans host fonts and icon themes for one list of pack ids (`module_registry.rs:162`, `313`); the CLI re-stages unchanged Git modules because `is_unchanged` runs before the candidate version is known (`update.rs:521`, `552`). Both unmeasured. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/16-developer-and-authoring-tools.md)
- [ ] **S15-LOGIC-39 / S15-LOGIC-40 / S15-LOGIC-41:** Low: the session can lock with an empty user name when `getpwuid` fails; `discover_modules` resets every module's lifecycle record on package operations; `module_config::atomic_write` skips the directory sync. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/15-shell-core-and-orchestration.md)
- [ ] **S16-LOGIC-34 / S16-LOGIC-35:** Low: style hover returns the previous `prop()` call's documentation for anything after it; the CLI lacks the `superseded` profile-switch status and has no IPC read timeout. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/16-developer-and-authoring-tools.md)
- [ ] **S15-DEAD-23:** Stop naming shipped modules in core's debug benchmark targets and attributing `mesh.packages` diagnostics to `@mesh/settings`. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/15-shell-core-and-orchestration.md)
- [ ] **S11-LOGIC-38 (rest):** a storage write of a value that cannot be converted should raise, and backend storage diagnostics (`drain_storage_diagnostics`) have no production caller. The unsafe title cut that triggered it is fixed. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S11-LOGIC-37:** A state snapshot that fails after a callback awaited a host operation is reported as a task error: the failure streak never advances and a suspended command reports completed, so the provider runs on stale state and warns on every poll, while a handler that never yields is stopped after three. Attribute the snapshot result to the settled callback. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/11-luau-runtime-and-sandbox.md)
- [ ] **S14-LOGIC-38:** Masked inputs keep text-input-v3 enabled with no content type, and no input sends its caret rectangle, so an input method can compose and learn password text (lock screen included) and candidate windows have no anchor; a text-input leave does not clear a visible preedit. Effect depends on the input method; not reproduced. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/14-wayland-platform-and-presentation.md)
- [ ] **S14-LOGIC-39:** Removing the keyboard capability or seat while a focus grab is pending releases the grab without reapplying the surface config, leaving the layer surface keyboard-exclusive until its next render. Rare; not reproduced. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/14-wayland-platform-and-presentation.md)
- [ ] **S14-LOGIC-40:** The dev-window fallback emits minifb key names (Left, LeftShift) instead of the shell's, never emits PointerLeave, and sleeps up to a frame per window in pump; fix or keep it out of non-development builds (see S14-LOGIC-32). [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/14-wayland-platform-and-presentation.md)
- [ ] **S14-PERF-32 / S12-PERF-34 / S11-PERF-28:** Unmeasured: every xdg_toplevel configure forces a full redraw, including activation-only ones; zero-byte first-sight markers in the lens and rim caches evict real tiles on the CPU path; every backend command batch is cloned before coalescing. Measure before changing. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/)
- [ ] **S14-DEAD-34 / S12-DEAD-34:** Possibly unused: the legacy CompositorHandler::frame path and complete_legacy_frame_callback; SceneRenderThread::wait_completed and shutdown (test callers only); an empty mod tests in dev_window.rs. [Audit](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/)
- [ ] **Moving a layer surface without resizing it (fixed 2026-12-24):** confirm on live Hyprland that a dock moved with `dock_side` still hovers, clicks and opens popups; the cause was inferred from logs and only sway was available.
- [ ] A closed `<popover>` inside a scroll container adds its box to the container's scroll extent, though `docs/frontend/elements.md` says it takes no space. `folio-spread` works around it by placing the launcher outside the scroller.
- [ ] In `atlas-bar`, an absolutely positioned child with `right: -12px` was laid out at the container's right edge and pulled the row's centring with it. The notch now uses in-flow ears; the core cause was not investigated.
- [ ] The component harness does not stretch a top-anchored background surface to the `output` height, so `@container (max-height)` rules always match in tests.
- [ ] `:disabled` styles can stay painted after a button is enabled during startup (Vector picker, 3 of 4 headless starts at 1366x768; it now dims by class). Find the cause in core.
- [ ] `glass-wallpaper` shows a flat background when the configured image is missing; it needs a fallback.
- [ ] The Glass date panel's "Add World Clocks…" does nothing and "No Events" is hard-coded; `glass/date_panel.rs` asserts both.
- [ ] `glass-dock`'s `rail` layout is unused and hard-codes the right edge; support both sides or remove it.
- [ ] The component harness mounts its surface without an output, so the shell's safe-area pass clears the `safe_area` and `work_area` a test sets (output_placement.rs, harness/component.rs); `tapedeck-shelf`'s "a short output gets a second column" fails for it, though the rack does widen in a headless session. Place the harness root on its output.
- [ ] Element-level accessibility diagnostics (spec 09 §6, Target): a missing name on an interactive control, role misuse, invalid state or level values and unlabelled popover/dialog containers are accepted silently.
- [ ] The `click` element action (`refs.x:click()`, the test harness, assistive technology) runs only `onclick`/`onactivate`; it does not toggle a checkbox, switch, radio or option as a pointer press does, so those offer no press on AT-SPI (09 §3).
- [ ] Ten shipped modules, `@mesh/volume-widget` among them, declare `mesh.accessibility.role: "button"` on a surface that contains the real button, so a screen reader hears two buttons with one name (the outer one offers no action). Give those surfaces a container role or a label.
- [ ] Run a real screen reader against MESH: AT-SPI publication was tested with a D-Bus client on a private bus only, never with Orca and never on live Hyprland.
- [ ] Publish the caret, the selection and edits of text inputs to AT-SPI; a text run carries the content only (09 §3).
- [ ] `accesskit_unix` is held at 0.22 (AccessKit 0.24): 0.24 needs zbus 5.19, which `mesh-core-scripting` pins at `~5.12.0`, and Rust 1.87. Raise them together. The release binary's size with the adapter is unmeasured.
- [ ] Accessibility bounds inside a promoted popup sit at the trigger's anchor rectangle; carry the position `xdg_popup.configure` reports to the publisher.
- [ ] Owner decision: the semantic tree still holds a masked input's value (harness queries read it, and the automation IPC would); AT-SPI publication drops it at conversion. Decide whether to withhold it at the source.
- [ ] The Reduce motion switch in `@mesh/settings` zeroes duration tokens and never sets `shell.motion.reduced`, so keyframes, `@context (motion: reduced)` and layout motion ignore it. Core reads the setting; the page does not write it.
- [ ] The LSP parses any JSON file it does not recognise as a `.mesh` component and reports errors; ignore such files.
- [ ] Run the rewritten `tools/check-performance` against real cargo: one shared build has only been tested with a stand-in, the 6 GB free-disk limit is an estimate, and all shell gates now run with the allocation counter, so baselines may need a second look.
- [ ] `config/profiles/amber-crt.json` and `prompt.json` select another shell's theme (Liquid Glass, Tapedeck). Owner state; reset them or confirm.
- [ ] Component tests cannot press keys in a surface whose root is `height: 100%` unless `h.mount` gets `width` and `output`: it measures 1 px tall, so an input clipped by `overflow: hidden` never gets `onkeydown`.
- [ ] Draftboard `ruler-top`: with service stand-ins mounted, the day scale (`.dt-day`) is not found by queries, while it is found without services. Cause unknown (harness or core).
- [ ] `@mesh/navigation-bar` needs a `locale.read` grant in `config/module.json` for its translated settings page (owner decision).
- [ ] **Island gaps left:** live window images in the Workspaces miniatures (needs native window capture), screenshot/OCR flows, a shader reveal, one island per output, and the file shelf, which is blocked: components have no drop target or file source.
- [ ] A new component's effects run before props without a `<props>` declaration are applied, and do not rerun (`ensure_runtime_for_compiled`, `component/runtime.rs`), so other modules may open with default values.
- [ ] Test harness: `class` queries miss elements in some swapped-in components, sometimes intermittently.
- [ ] Add a short-output Dynamic Island test once the harness keeps `surface.work_area`; its panels scroll there, checked by hand on the Clock panel only.
- [ ] The island timer counts ticks, so it probably pauses during suspend (unverified).
- [ ] Show `player_name` instead of the raw MPRIS player name in `zenith-dashboard`, `compact-controls` and `folio-spread`.
- [ ] The compact island's equalizer draws about 63 frames a second while music plays; decide on a lower rate (owner decision).
- [ ] Owner: approve or decline @mesh/xdg-places' optional xdg-open grant (High) in config/module.json; until then Tapedeck's tapes list and manage shortcuts but open answers open_not_permitted. Then try it on live Hyprland: right-click, focus return, a real open.
- [ ] Host API to open a path with its default application (exec.open-path → mesh.open_path, or file arguments for mesh.launch_app). @mesh/xdg-places uses a fixed sh script around xdg-open because launch_app takes no files and mesh.dbus_call cannot pass the fd the portal's OpenFile needs.
- [ ] Move the remaining hand-drawn confirmations and menus (Tapedeck session menu, the other shells' power menus, tray drill-down, Settings keep/revert) onto @mesh/overlay-kit and give Paper and Liquid Glass a first consumer.
- [ ] A `fit`-height box with `overflow-y: auto` and `max-height` grows back to its content height (`resolve_fit_extents` in `layout/lowering.rs`); authors must write `height: auto`.
- [ ] A component whose template root is another component loses that component's prop defaults (`prop(width)` resolved to 0 for the overlay dialog); cause not traced.
- [ ] Escape in a popover nested inside another picks which one to close from hash-map order (`disclosure_escape`); it should close the innermost. From source, not reproduced.
- [ ] Bubblegum's calendar with three events should run about 45 px past the bottom of a 768 px output (calculated, not observed).
- [ ] Accessible names: visible text outranks aria-label on every element, so a popover, menu or dialog is named by all its text. Decide whether an authored aria-label should win on containers.
- [ ] Script-opened grab="click" popovers get no xdg_popup grab on wlroots ("without a live triggering seat/serial"); record aux-press and key serials or document the limit.
