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

- [ ] Decide whether `mesh-shell start` should set `AMD_DEBUG=useaco` on radeonsi (before threads, beside the EGL vendor choice): it saved about 31–40 MB RSS in headless Glass by keeping LLVM's shader compiler out of the process (2026-12-14 performance log), but it is a Mesa debug flag and needs live checks on the owner's GPU.
- [ ] Opening and closing the debug inspector still adds about 100 MB VmRSS in a headless Glass session (2026-12-14: ~50 MB anonymous, ~50 MB file pages). It is live heap, not glibc slack: `malloc_info` found under 20 MB free across both arenas afterwards. Find what the inspector and its CPU-canvas switch leave behind.
- [ ] Descendant selectors (`.a .b`), hit while authoring the 2026-12-13 redesigns: the selector type has no combinator form, matching never sees ancestors, and retained restyle, memo keys and paint-only hover classification assume a rule affects only its own node (2026-12-15 log). `currentColor` with inheritance covers the common `.btn:hover .glyph` case.
- [ ] A `<text>` with a `border` places glyphs at the padding edge rather than the content box (selection highlight shares the offset), and inputs keep the old vertical text placement.
- [ ] `shell.fonts.ui_family` replaces every typography token, so a theme cannot keep a separate display face; decide whether the user's family should apply to body text only.
- [ ] A pointer leaving a surface for another one can leave the first surface's tooltip and hover state behind; press-dismiss and hide-time leave are fixed (2026-12-14 log), the cross-surface case is unreproduced.
- [ ] The shell panics (`retain_finalization_from`, `elements/src/tree.rs`, child-count assertion from `finalize_component_memo`) when a child component's `{#for}` over a table prop goes from empty to non-empty inside a popover while the parent passes no other changed prop; reproduced headless with the Prompt command line's output list as a child component (2026-12-16 log). `@mesh/prompt-shell` keeps that list in the parent template until this is fixed.
- [ ] An `<input>` placed as a sibling after an `{#if}` chain stops receiving typed text after the first character when that chain changes branch (seen headless in the Frost start-menu search, 2026-12-16 log); `@mesh/frost-shell` wraps the chain in a container as a workaround. Also: a `{#for}` variable that shares a name with a script-local function resolves to the function without a diagnostic.
- [ ] Re-check after the 2026-12-16 overflow-copy placement fix (copies were drawn one box size up-left of their node); if these are gone, delete this item. Content-changing children of absolutely positioned boxes leave stale copies on screen (kiln shelf plank painted twice, switchyard station row, a sorbet bubble that grew past its box), sometimes outside the surface's own area; the damage apparently misses their old bounds. Not reproduced on 2026-12-14 (see that day's log): CPU parity tests and headless sway sessions (GPU, scale 1 and 1.5) show no stale pixels; reproduce on Hyprland before changing damage.
- [ ] Full-screen background/bottom-layer surfaces sometimes take over 7 s to appear after a profile switch; the 1px-strip variant was fixed on 2026-12-15 (configure answered within the first frame), but the slow variant was not reproduced. Check on live Hyprland.
- [ ] Material layers above 4 MP (`MAX_LAYER_PIXELS`) silently drop the effect at 2880×1800.
- [ ] Under sway, a surface opened from another surface gets no keys until clicked when no MESH surface holds compositor focus (headless Orbit, first Settings open after start; a second open works). `request_keyboard_focus` needs `hyprland_focus_grab_v1` and otherwise falls back to xdg-activation, which sway ignores for layer surfaces; a temporary `exclusive` mode was tried and did not take focus on that first open (2026-12-14 log). Not caused by the session-lock routing, which is unchanged while unlocked.
- [ ] On-demand layer surfaces get keyboard focus only from a click: at Desk start no MESH surface holds focus, so Tab and keybinds do nothing until the bar is clicked (sway and Hyprland both give layer focus on pointer press). Document a compositor bind to `mesh surface focus`, or decide whether a root may ask for focus once at start.
- [ ] A widget-board overflow copy (an `xdg_popup` drawn for a card past the board's edge) stacks above the bar's own popups, so the board can cover an open bar menu; overflow copies need a stacking rule below popups that belong to other surfaces.
- [ ] Profiles created from a `paired` composition (`resources.themeBinding`) should start with its theme pinned, replacing the hand-written pins in `config/profiles`; the switch from a paired to a following shell then needs no user step to keep each shell's design.
- [ ] Settings' host-theme nav icons still arrive one by one on first open (about six in 0.8 s, all by 1.6 s, headless Desk, 2026-12-16 log) although the theme index is now parsed at idle: window-capable surfaces are not prewarmed, so their lookups start on show. Find whether the per-name lookup (symbolic miss walking every inherited theme directory) or the resource worker's one-job pacing dominates, then prewarm or batch it.
- [ ] Provider settings cannot be written while their backend is outside the active graph (`apply_provider_setting`, `shell/profile.rs`); `mesh.packages` publishes no theme or used modules for compositions, so Shell Layout guesses each shell's theme and Settings hard-codes which modules draw a wallpaper.
- [ ] `keyed_list_item_patches_preserve_pixels_and_structural_fallbacks`, `keyed_loop_bindings_capture_locals_and_reconcile_collection_writes` and `glass_exit_settles_before_the_root_opacity_duration` (wall-clock bound, fails under heavy host load) fail intermittently in the full frontend-runtime run (`--test-threads=8`) and pass alone; find the shared state or timing they depend on.
- [ ] Memory next: Luau per-VM size-class pages (~15 MB over 17 VMs at Desk) and mlua's default `require` in every VM (1.15 MB, needs an mlua option); mesh-shell `.text` 37.8 MiB private.
- [ ] Idle helper spawns left after the 2026-12-16 polling fix: `hyprland-keybinds` re-reads its three config files through `sh`/`cat` every 60 s (could watch them with `mesh.watch_path`), `wf-recorder` runs `pgrep` every 30 s to notice outside recordings (no process-observation host API), and `hyprland-display` reads the hyprsunset temperature with `hyprctl` every 60 s in Hyprland (its socket protocol is unverified).
- [ ] `showcase_workspaces_mount_their_localized_controls` fails intermittently on main (passed in one full run, failed in another); find the order dependence.
- [ ] Graphite's promoted launcher popup does not repaint typed search text until the next key (same shared launcher repaints fine in other shells); the launcher title is sometimes measured before its font loads ("Applicatio…"). Neither reproduces in headless sway as of 2026-12-16 (see log); check on Hyprland before changing core.
- [ ] `tabs` maps to the Toolbar role, `aria-orientation` is not exposed and set positions are not automatic, so the Settings sidebar's arrow keys are undiscoverable.
- [ ] Fit-content layer roots are still laid out at the 1px placeholder before the first configure, and text without a `max-width` in a content-sized container still measures unwrapped.
- [ ] Shell Layout previews show only theme colours, guessed per profile (Glass shows "Glossy Glass", not its Liquid Glass; Desk shows "Frutiger Aero" while it pins Material): `mesh.packages` lists profile ids only. Publish each profile's composition, theme and roots with surface anchors so the cards can draw where bars and docks sit.
- [ ] Overlay-layer surfaces (Settings, dashboard, launcher popups) cannot frost what lies beneath them: `backdrop_frame` (`shell/src/shell/runtime/render/backdrop.rs`) samples the wallpaper only for background layers and reserved bar extents, so without compositor blur (headless sway) a translucent fill shows other surfaces sharp. Liquid Glass fills are now 97–100% opaque; a translucent theme needs compositor blur. Lock surfaces could sample the wallpaper directly (nothing else is visible), which would let the lock screen drop its `<image>` copy.
- [ ] In headless sway a surface opened from another surface (Settings from a bar button) and promoted popovers (launcher, profile menu) receive no keys until clicked, so Escape and typing do nothing; report 2's tester typed into Orbit's profile popover with an earlier binary. Check on Hyprland and against the earlier build. In the UX report 3 session no surface received injected keys at all, even after a click or `mesh-shell focus`, so amber-crt's F1 (shell help moved to Shift+F1 in that composition), F4 and F10 keys and the prompt refocus after Escape are unverified.
- [ ] Host icons with no `-symbolic` variant keep the colours their theme tuned for one panel background (Papirus app-category icons in the Settings nav); let a theme name an icon theme per mode, or pick the light/dark variant of a host theme family by the active colour scheme.
- [ ] UX report 2b leftovers: Kiln, Nocturne and Observatory Tab order jumps between unrelated controls; the shared shell-switch popover meets the screen edge in Spool and Cyanotype; Nocturne's moon clock bleeds past the top-right edge and its status icons are about 12 px; Ledger's "NEW ENTRY" stamp does not read as an app launcher; Sorbet's expanded volume bubble covers Apps and Alerts.
- [ ] Tooltips slid to fit the output sit flush against its edge (Amber CRT's clock date), so their border and shadow clip; keep a margin when constraining. Slider focus rings are a hard rectangle around rounded tracks (Pocket); follow the track's radius.
- [ ] UX report 2a leftovers: Liquid Glass shows a placeholder bar for about 4 s after a profile switch; Desk's first Tab does nothing until the bar is clicked and its clock is an inert Tab stop; Pocket's app row is cut after six icons with no "more" cue; the Glass notes field's startup focus could not be checked headless (no injected keys arrive).
- [ ] Continue extending the theme and component collection and improving shell interactions after the first ten themes and fifty components.
- [ ] Settings pages and shell surfaces: add the controls that have no backend yet (Wi-Fi static IP/DNS and metered connections, Bluetooth per-device rename, per-app sound routing, keyboard layouts, screen reader, sticky keys, banner position, notification grouping, lock-screen content, privacy indicators, default apps, startup apps, device rename); build the window switcher. [Design](../.planning/todos/pending/2026-11-08-settings-and-shell-surfaces.md).
- [ ] Session lock follow-ups: verify `mesh-shell lock` on live Hyprland (only unit tests and the testing backend cover it); show the lock UI on every output instead of the first. A `transform` on the lock screen's wallpaper `<image>` paints the missing-image marker instead of the image, so its edges stay blur-faded (no oversize/scale workaround works; `calc()` widths paint nothing).
- [ ] Finish the remaining shell artboard details: Bubblegum's desktop calendar and task cards, Paper's agenda, Tapedeck's file shortcuts, and the context-menu and dialog treatments. Calendar events and tasks need providers. [Design](../.planning/todos/pending/2026-11-08-settings-and-shell-surfaces.md).
- [ ] Measure per-target resource-tracking overhead on unchanged, idle frames. The dock profile covers hover during Settings preview loading.
- [ ] Validate independent text size and shell scale in a running shell, including controls, profile switching, popup geometry and accessibility. [Design](../.planning/todos/pending/2026-11-06-shell-scaling.md).
- [ ] Measure end-to-end theme, font-family and size changes across visible surfaces and resource readiness, including compositor presentation feedback; preserve valid retained work and final-value correctness.
- [ ] Implement the Material reference shell (`08-material-desktop`): editable desktop widget grid, widget picker, editing toolbar, side rail and dock, with a composition/profile and token-based theme. [Design](../.planning/todos/pending/2026-10-27-reference-shells.md).
- [ ] Give `@mesh/material` its own composition once `08-material-desktop` lands; the theme recommends `@mesh/desk` until then.
- [ ] **Styleable control parts:** add scrollbar (`::track`, `::thumb`) and input (`::placeholder`, `::caret`, `::selection`) parts; the renderer still hardcodes their looks, and neither fits the child-node model. [Design](../.planning/todos/pending/2026-10-29-control-parts.md).
- [ ] Isolate hyprglass/compositor GPU cost during widget resize; native-namespace replay confirms plugin draws and removes parent rebuilds, but plugin stage timers remain disabled and display latency is unmeasured.
- [ ] Continue the whole-codebase audit: sections 01–09 have review reports; sections 10–16 plus cross-section review and final inventory reconciliation remain.
      Resume the three review layers and file coverage in [the current inventory](../.planning/codebase/audits/2026-11-06-whole-codebase/00-coverage.md); [section 10](../.planning/codebase/audits/2026-11-06-whole-codebase/sections/10-frontend-compiler-and-host.md) remains partial.
- [ ] Measure per-module signature verification cost during graph loading; signed modules currently launch serial verifier processes. [Audit](../.planning/codebase/audits/2026-10-27-whole-codebase/INTERIM.md).
- [ ] **Component test harness, remaining:** per-mount scale (pixels are scale 1 only); a host width for bar widgets (mounted alone, a widget's `@container (max-width)` sees its own fit-content surface; needs a spanning placement with a compositor-answered width); promoted popover content is reported hidden and pointer input reaches only the main surface; `mesh.packages` and other shell services cannot be given test state (one `test` profile); stand-ins skip optimistic `stateBinding` updates; `hide_surface` is not observable. Later mounts still spend ~200 ms (debug) on resource and theme preparation a run could share. [Design](../.planning/todos/pending/2026-12-17-component-test-harness.md).
- [ ] **A changed item of a keyed list with nested keyed loops rebuilds the surface** (unchanged items are skipped since 2026-12-17). Patch the item in place when its inner loops keep their keys, rebinding inner locals from the new item.
- [ ] Correlate input and service changes with `display_latency` (commit to presentation feedback is recorded); still missing is the link from the originating input or service event to that commit, and the compositor presentation timestamp. [Audit](../.planning/codebase/audits/2026-10-27-whole-codebase/INTERIM.md).
- [ ] Retire profile-inferred dependencies that only an interface-blocked root needed; the profile closure enables them as roots before graph resolution blocks the frontend, so they stay active. [Audit](../.planning/codebase/audits/2026-10-27-whole-codebase/INTERIM.md).
- [ ] Align icon coverage advice with live alias, dash fallback and owner-scoped resolution; advice can report gaps for icons that resolve. [Audit](../.planning/codebase/audits/2026-10-27-whole-codebase/INTERIM.md).

- [ ] Build interchangeable shell compositions, configurable `.mesh` components and independently switchable themes that can realize the diverse [shell references](reference/shells/); the full range is not yet available.
      Support live shell and theme switching and hot reload with a polished transition effect, respecting reduced-motion preferences.
      Plan, shell list and order: [reference shells](../.planning/todos/pending/2026-10-27-reference-shells.md).
- [ ] Animate appearance switches: crossfade theme/mode changes, icon-theme changes and font-family changes instead of snapping, honouring reduced motion.
      Today each switch swaps tokens, icon resolutions or glyph metrics in one frame. Design: [appearance transitions](../.planning/todos/pending/2026-10-28-appearance-transitions.md).
- [ ] Patch changed props through retained child bindings; parent-preserving child-subtree refresh is shipped, but the child template and conservative surface finalization still run.
- [ ] Finish the keybind system: a settings page for `key_priority`, hint mode and corner; inline remap and "reassign all" in the help window; `mesh-shell keys hints` for compositor binds (`keys help` and `surface` commands ship); ordinal keys for repeated items; verify key hints on a live GPU surface and in promoted popups. Design and status: [keybind system](../.planning/todos/pending/2026-10-28-keybind-system.md).
- [ ] Verify `@mesh/hyprland-config` on a live Hyprland session: `hyprctl eval` of the generated binds, `hl.unbind` replacing earlier binds, the guarded include across `hyprctl reload`, and theme switches regenerating it. Also verify the window looks every shell now applies: square windows in Amber CRT/Paper/Tapedeck, `decoration.shadow.sharp` accepted by `hl.config`, shadow/blur turning off and back on across a shell switch, and Settings → Appearance → Windows writing the `window` overrides. Only unit tests and a stub `hl` API have run it.
- [ ] Verify the `glass` part on live Hyprland: `hyprctl plugin load`/`unload` of hyprglass (unload was never run), `hl.plugin.load` from the include at startup, `MESH_GLASS_APPLY()` with Glass-bar strength, and switching Glass → another shell → Glass. Then drop `~/.config/hypr/custom/hyprglass.lua` from the owner's dotfiles.
- [ ] Implement `hyprland_global_shortcuts_v1` so compositor binds can use `hl.dsp.global("mesh:<action>")` instead of starting `mesh-shell` per press; today binds exec the CLI.
- [ ] Let the generated Hyprland include drop chords MESH replaces from the `@mesh/hyprland-keybinds` cheatsheet; it lists both the original and the MESH bind for a chord.
- [ ] Connect Orbit's market, activity and usage cards to real data sources and complete their reference visuals; those sources and graph/grid views are not implemented yet.
- [ ] Verify Orbit's desktop-card appearance and component interactions on a clear Wayland desktop, including narrow outputs; live activation and profile switching work, but the cards were obscured by windows.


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
- [ ] Expose authoritative safe-area/usable-content insets to components, distinguishing output work areas, surface-local constraints and occlusion; define unsupported-compositor fallback and multi-output/scale updates.
- [ ] Implement accessible editable combobox behavior using input/listbox/popup primitives where possible; existing `select`/menu behavior does not establish IME, active-option and async filtering semantics.
- [ ] Verify progressive-disclosure focus, semantics and lazy-child lifetime; publish nested/advanced-settings patterns using existing details/popovers rather than a new element.
- [ ] Complete resolved-trigger animation origins and stable-key stagger authoring; origins/delays exist, but constrained popup placement, dynamic lists and reduced-motion behavior need a documented contract.
- [ ] Verify interruptible animation lifecycle across keyframes, delays and surface show/hide; sampled transition reversal exists, while cancellation/completion and rapid-toggle behavior need coverage.
- [ ] Add explicit perceptual color interpolation with OKLCH hue/alpha/gamut rules; OKLCH parsing already exists and does not imply perceptual interpolation or wide-gamut presentation.
- [ ] Design scoped shared-element transitions with ready destinations, geometry/clip mapping, cancellation, focus and reduced motion; start within one surface before proving cross-surface support.
- [ ] Finish layout animation for content-measured layer surfaces (stage 3: size the surface to the start/end envelope once, keep the exclusive zone final). In-surface boxes and promoted popups animate already; a layer surface still resizes in one step and clips content that shrinks with it. [Design](../.planning/todos/pending/2026-12-09-layout-animation.md).
- [ ] Layout animation stage 4, rest: moved nodes already replay their scene recordings, but every moved node is still a dirty display entry (full `collect_display_entries` past the sparse threshold) and a full-surface repaint (`surface_pixels_invalid`). Express painted rects relative to the parent so a moved subtree is one dirty root, then restore partial damage; first confirm the frame-time win of the recording change on a quiet machine (2026-12-14 performance log).
- [ ] Make every surface follow its theme: tooltips and key hints take `box-shadow`/`backdrop-filter` (tapedeck's square outlined chrome, liquid-glass's glass); tapedeck styles control parts; glass modules reused by tapedeck still hard-code rounded glass looks.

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

- [ ] **SH-08:** Extract `shell/component/**` into a `mesh-core-frontend-runtime`
      crate. [Design](../.planning/todos/pending/2026-10-27-frontend-runtime-extraction.md).
- [ ] **UI-09:** Per-element behaviour table in `mesh-core-interaction` (after
      SH-08), starting with input caret keys/selection and slider Home/End/Page.
- [ ] **RT-06:** Per-context budget counters and heap attribution on the shared
      frontend VM.

## Dynamic island follow-ups (found 2026-12-16)

- [ ] **Island panels from compositor binds:** `@mesh/dynamic-island` panels open only from the island
      itself; Hyprland binds cannot name a panel because surface IPC toggles visibility, not a module
      action. Add a generic module-action IPC entry point, then bind launcher/search/clock keys to it.
- [ ] **Outside-click dismissal for layer surfaces:** an expanded island closes on Escape or its own
      controls, not on a click elsewhere; a layer-shell root has no outside-pointer signal. Needs a
      core focus-grab or outside-press event for top-level surfaces (popups already have one).
- [ ] **Island feature gaps against the DynamicShell reference:** window-preview overview, clipboard
      history, screenshot/OCR and recording flows in Capture, the file shelf, notes, the shortcuts panel,
      a shader reveal on open, and one island per output. AI chat and translate were skipped by design.
- [ ] **Clipping boxes scroll on the wheel:** `overflow: hidden` content that overflows by a pixel
      becomes a wheel scroll container (`scroll/overflow_cache.rs`), unlike CSS, and eats the wheel
      from an ancestor `onscroll`. The island keeps its faces inside the box (tested) to avoid it.
- [ ] **Combined keybind strings:** a `contributes.keybinds` trigger written `"key": "ctrl+Tab"`
      loads but never matches; only `"modifiers": ["ctrl"]` works. Reject or parse the combined form.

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
- [ ] **Translated widget cards paint ~9% too far on a live surface:** in headless sway a Glass widget's
      `translate(-100px)` draws at −109 px (−110 → −120, GPU and CPU alike) though pointer input and the
      retained geometry are exact (`an_editing_drag_moves_a_default_placed_card_exactly`); compare pixels.
- [ ] **Layout-animation ghosts on layer surfaces:** re-check after the 2026-12-16 overflow-copy placement fix; absolutely placed component roots whose position
      fields arrived after mount left stable stale copies of the cards on the live `glass-widgets`
      surface (headless sway, not with reduced motion). Reproduce with a field-positioned child.
- [ ] **Headless sessions write real component storage:** `tools/headless-shell` isolates config and
      settings, but `self.storage` still lands in `~/.local/state/mesh/runtime-storage`, so a test board
      changes the live desktop's saved state. Point the session's state directory at its sandbox.
- [ ] **Click headless controls by accessible name:** testers hunt pixel coordinates. A
      `headless-shell click-text` needs a raw `tree.find` ([11 §3.1](spec/11-automation-ipc.md))
      returning output-space geometry; the shell knows surface-local bounds but not where the
      compositor placed layer surfaces (anchors, margins, exclusive zones) or popups.
- [ ] **Module health record:** implement the three-state health record, `module.health` events and the `mesh.diagnostics.healthy()/degraded()` runtime reports of [02 §5](spec/02-installation.md#5-health); `mesh.diagnostics` publishes only issue records so far.
- [ ] **Compact failure card:** the component failure card is up to 132 px tall, so inside a fixed-height host such as a bar slot it overflows; add a one-line variant chosen from the host's available height.
- [ ] **Hot reload after a manifest gains an interface:** merging the widget board (new
      `mesh.system` read and capability) into a running shell raised a "frontend runtime
      @mesh/glass-widgets#default" diagnostic on the live desktop; a fresh start loads it cleanly.
      Capture the diagnostic and reload the component's grants with its source.
- [ ] **`transition: none` and layout animation:** an empty transition list falls back to the
      theme's layout timing, so `transition: none` still animates box moves; modules use
      `transition: width 0ms`. Make an explicit `none` land at once and update 04 §layout.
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
- [ ] **Glass vibrancy:** wallpaper-sampling lenses use a fixed saturation lift and highlight compression.
      Add `saturate()` and `brightness()` to `backdrop-filter`, covering the live-filter and raster lens paths too.

## Script failure containment

One failing template expression (Switchyard's clock digits, 2026-12-16) unmounted the whole `line` surface, removing its Settings and shell-switch buttons; contain the failure to the expression's own node and add a doctor/headless check that every shipped profile mounts with no template expression failures.

## Performance gate repair

`tools/check-performance` had stopped running (frontend-runtime tests need `test-support` since `task.every`; fixed 2026-12-16) and so missed a regression already on main: `finalized_memo_and_selector_dependency_profile` measures the selector dependency index slower than a scan (0.68–0.70×, index ≈462 ms vs scan ≈320 ms for 100k unmatched class changes) and fails its assertion. Find the change that regressed the index, then run the whole gate past it and record every metric.

## Adaptive component ecosystem

One widget in any shell and any design language: context keys, layered layout preferences (dock side), patterns, skins and content templates, language/palette axes, fit report and composition lint, anchored overlays, morph forms.
[Design](../.planning/todos/pending/2026-12-16-adaptive-component-ecosystem.md) (§7 execution plan and module inventory, §12 code findings). Approved in full 2026-12-16; in progress by lanes 1–13.

- [ ] **Dock side for the remaining side-dock shells:** Phosphor, Paper, Ledger and Zenith carry no `dock` role, so `shell.layout.dock_side` leaves them alone. Their other surfaces reserve the dock's side in their own layout (phosphor-scope padding, ledger tabs, the Zenith frame canvas, Paper's "left margin" copy); they need the dock's edge on those surfaces or per-shell rules. Bubblegum's widget board loses its 16px inset when the rail moves right.
- [ ] **Lane 1 leftovers:** run `tools/check-performance` for the context changes and record the numbers (a tree with no context writes should add one integer compare per node); LSP hover on an `@context` prelude; `@context` token layers inside a theme's `@module` block; a shell test that a `shell.theme.context` change is one theme revision and a restyle with no remount; a migration diagnostic for a leftover `right_aligned` setting.
- [ ] **Side props that need the script read (lane 2b):** `side=` on launchers, profile switchers and popovers (`glass-bar`, `phosphor-rail`, others) and Zenith's `edge` frame-part prop still restate the edge; mirrored popovers rely on the compositor's flip and overlap the rail by its margin. No diagnostic names `side_inset` for a leftover `right_aligned`/`right_inset` in user settings.

## Module system rethink

Bundles as the distribution unit, domain UI modules with named exports, headless
models shared across shells, host presets.
[Design](../.planning/todos/pending/2026-12-16-module-system-rethink.md) (§7
migration plan, §8 open questions for the owner).

- [ ] Domain models (step 4, ecosystem lane 3): audio, brightness, power, clock, Bluetooth, network and media are in. Still to write and port: workspaces, system, weather, notifications; `settings` `prefs-page.mesh` still reads power, brightness, network and Bluetooth directly; `media-pill` (TypeScript) reads `mesh.media` directly because the models are Luau.
- [ ] Step 2 is partial (75 of 327 bindings removed): sole-provider inference covers only required `uses.interfaces`, and most shell UI declares domain interfaces optional, so 226 bindings are the only thing that starts their providers. Either let activation start a sole provider for optional interfaces (spec 01 §5) or move them to step 3's host preset.
- [ ] Owner decisions in §8 (bundle name and file, host preset, theme binding,
      shells kept in core) before steps 3, 5–7 and 9–14.
- [ ] A default component import is recognized only for the `@mesh/` scope (`classify_import_target` in the component parser), so `require("@alice/widget")` is not a component while the named form `require("@alice/widget/view")` is. Recognize any declared module dependency.
- [ ] A named component export instance is rebuilt with its parent when a bound prop changes; local components take the child-only prop refresh (`refresh_local_component_props`). Extend the refresh to exports, with a measurement.

## Authoring model

Goal: components written as plain Luau, with the framework owning dependency
tracking, validation and scheduling.
[Review and evidence](../.planning/todos/pending/2026-10-10-authoring-model.md).

- [ ] Authoring ergonomics plan ([design](../.planning/todos/pending/2026-12-16-authoring-ergonomics.md)): lint sweep of redundant `pcall(require)`/`import("mesh.i18n")`, P7 (4) silent-failure diagnostics (unsettable props as compile errors, missing `mesh.*` members), typed change payloads with `bind:value`, porting the remaining placeholder-plus-effect modules (`tapedeck-deck`, `settings/prefs-page` and the rest of F1) to `computed()`, provider handler arguments. Owner questions in its last section.
- [ ] Narrow compound public inputs and captured template-helper dependencies;
      tables and function calls still use conservative invalidation.
- [ ] Pending values for non-confirmable proxy methods (media seek): `stateBinding` covers confirmable ones; a `mesh.pending` helper would replace `media-card`'s ~60-line seek reconciliation.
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
- [ ] Meters fed by `mesh.system` glide for 240–420 ms after every 2 s poll (Material, Prism, Observatory, Cyanotype): 1–3% of a core at rest, mostly because moving boxes repaint the whole surface (the layout-animation stage 4 item above). Decide whether poll-driven values should animate at all below a few pixels.
- [ ] Decorative stepped loops cost 1.5–4% of a core at rest (Phosphor sweep and ping, Nocturne twinkle: 4 frames a second each). Pause `animation: … infinite` on a surface the session has left idle, or give authors a per-animation frame budget.
- [ ] Diagnose the intermittent launcher scroll pixel change outside the viewport. Capture header resources and animation state when the comparison fails.
- [ ] A window resize still costs ~17 ms of shell-thread time per frame on Settings (`live_scroll_resize_load`): after the relayout every pass walks the whole tree (frame snapshot capture, retained fingerprints, display-list rebuild, annotation). Scope them to the layout's changed set.
- [ ] Settings scroll frames cost ~2 ms on the shell thread but present at most every vblank only while the GPU keeps up; display latency is 11–14 ms on the glass Settings surface. Measure GPU raster time per scene and what the glass backdrop costs while content scrolls.
- [ ] Opening a promoted popover still restyles the parent's whole shared tree on its creation frame: Desk's launcher costs ~40 ms there, mostly `finalize_tree` (style restyle by path, accessibility, lifecycle classes) and the display-list update. Scope it to the entering subtree. See the 2026-12-16 input-latency entry in the performance log.
- [ ] While a tooltip is visible, `TooltipPopup::paint_generation` formats its style with `Debug` on every `wants_render` check (~3% of shell-thread samples during dock opens). Hash the style instead.
- [ ] The parallax wallpaper picker misses a 120 Hz vblank on about a quarter of its scroll frames (`live_parallax_scroll_load`) while the shell thread needs 3.6–3.9 ms; measure GPU raster of the skewed panoramas.
- [ ] Profile round trips keep about 65 MB RssAnon after the first Glass visit (Desk 98 → 163 MiB, 2026-12-14 performance log). Live heap grows only ~21 MB once and does not leak per trip; the rest is glibc retention from Glass allocations interleaved with long-lived ones. Try building the replacement profile's components after the old ones are dropped, or a separate allocator region for the shared Luau realm.
- [ ] `d9_glass_clock_tick_p90_ms` runs its 64 ticks back to back, so `os.time()` rarely changes and most samples time ticks that change no text. Sleep to each real deadline (as the 2026-12-14 clock probe did: ~1.1–1.5 ms per changing tick into a scene canvas) or fake the clock so every sample writes new digits.
- [ ] Diagnose intermittent missing Appearance navigation in Settings on battery during the GPU replay. The translated tab was present with zero layout bounds after presentation.
- [ ] A keyed `{#for}` whose items are added or removed rebuilds every item (`launcher_typing_profile` with `MESH_TYPING_QUERY=z`: 14 ms per 300 ↔ 0 toggle, row rebuild and restyle ~50% of samples); reuse the subtrees of keys that survive.
- [ ] The backdrop keeps one output-sized prepared wallpaper copy per small blur radius on the CPU (20.7 MiB each at 2880×1800; radii below 4 px round to half pixels). Derive blurred copies at reduced size and keep GPU-uploaded copies GPU-only.
- [ ] A launcher keystroke that narrows 300 results to 111 costs ~8 ms (`launcher_typing_profile`, `MESH_TYPING_QUERY="n 2"`, `MESH_TYPING_STAGES=1`): the 20 windowed cells take 2.3 ms to build (~110 µs each), and the narrow rebuild also rebuilds the rest of the dock (1.4 ms); find the per-cell build cost and keep unchanged siblings of a rebuilt child component (2026-12-11 performance log).
- [ ] Decide whether `mesh-shell` should use mimalloc: glibc malloc/free is ~27% of a Settings page switch, and mimalloc cut `settings_page_switch_profile` from 214–226 to 172–196 ms over 17 pages in the runtime test binary (2026-12-11 performance log). Adopt only after `live_profile_switch_memory` and `live_idle_load` show no memory regression against the two-arena glibc setup.
- [ ] A theme switch rebuilds every surface's tree: `theme_changed` drops all retained caches and invalidates script state, so `theme_switch_frame_cost_profile` spends 12.8 ms of a 25.9 ms first paint in `tree_build`. Restyling the retained tree instead was tried and paints stale colors: the flat restyle pass resolves `prop()` only from the surface root's props, so it first needs per-instance restyle of embedded components and their module theme layers (2026-12-11 performance log).
- [ ] Reuse built rows of keyed `{#for}` lists across structural changes. Filtering rebuilds every surviving row (the launcher's 20 windowed cells cost 2.3 ms, ~110 µs each); a row memo keyed by list identity and item key, invalidated by the item's value and the members its expressions read, would build only new rows. Rows with handlers (the launcher's `onclick={onLaunch(app.id)}`) register them with the runtime through `bind_handler_expression` while building, so reuse must re-bind them first.
- [ ] Demand-driven providers idle only when nothing reads them, but hidden Glass surfaces read `mesh.system` (glass-dashboard), `mesh.wallpapers` (glass-wallpapers) and `mesh.time` plus visited pages' services (Settings `prefs-page`) inside effects, which count as demand, and recorded reads never expire. Decide how display-only effects of hidden surfaces stop holding demand without breaking OSD-style surfaces, and let recorded reads expire. [Design](../.planning/todos/pending/2026-12-10-demand-driven-providers.md).
- [ ] A wheel notch scrolls `dy * 28` px, and Wayland's continuous axis value for one notch is usually 15, so one notch may move ~420 px. Check against a real mouse and use `value120`/discrete steps if so.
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

- [ ] A node whose `transform` animates is repainted and culled by its own transformed box, not its painted
      descendants: a zero-width container with absolutely positioned children drew none of them, and a stage-sized
      one left stale pixels where its overflowing children had been (found in `@mesh/wallpaper-parallax`).
- [ ] `opacity` on a node does not reach a transformed descendant's area outside that node's box: a slot faded to 0
      still drew its skewed card's corners after the fade. Opacity layers should cover descendant paint extents.
- [ ] A unitless duration token inside the `animation:` shorthand (`--animation-duration-extra-long: 500`) is read as the
      iteration count, giving a zero-length animation; `@mesh/glass-notifications` uses a literal `560ms` meanwhile.
- [ ] A node that declares `animation` no longer transitions `transform` or `opacity`; toasts split into a slot that
      slides and a card that animates. Decide the CSS-compatible composition of the two and fix it.
- [ ] A fading node's `backdrop-filter` glass does not follow its opacity: toasts entering or leaving show full-strength,
      sometimes square-cornered glass for 2–3 frames.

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
- [ ] Hit testing visits the whole tree without bounds culling (needs retained
      subtree extents, since children may overflow); hover keys are re-parsed to `NodeId`s.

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
      (100–150 ms) and its commit still takes 170–210 ms, mostly the theme
      publish and service seeding; neither runs on a worker yet.
- [ ] Narrow frontend catalog index rebuilds to graph deltas. Compiled sources
      now survive live graph changes by manifest/source fingerprint, but slot
      and validation indexes still rebuild across the catalog.

### Architecture

- [ ] Experimental persistent-scene/database renderer that extends retained
      identity into raster resources and tiles, measured against the Skia-GL
      path. [Plan](../.planning/todos/pending/2026-09-20-persistent-scene-renderer.md).
