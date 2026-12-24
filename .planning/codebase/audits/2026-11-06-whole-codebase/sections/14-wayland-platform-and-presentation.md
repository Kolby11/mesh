# Section 14 — Wayland platform and presentation

## Scope and coverage

Reviewed 2026-12-24 against commit `5d79522da`. This report replaces the
2026-11-07 interim text (kept in git history) and carries its findings'
status forward.

Read-only: no builds, tests, compositor runs or benchmarks. The section holds
31 tracked files (about 20,300 lines of Rust); `session_lock.rs`,
`backend/gpu_health.rs` and `egl_vendor.rs` are new since the inventory.
One reviewer read the Wayland surface backend slice in full across all three
layers (`backend/**`, `egl_vendor.rs`, the live matrix). The lead read the
session lock and GPU fault policy closely, traced the lock from the shell
authority to the protocol, re-verified each interim finding and checked the
platform crate's public surface for consumers. Findings marked
**lead-verified** were re-read by the lead at the cited lines;
**reviewer-traced** ones were traced end to end by the reviewer only. The
second slice (engine facade `lib.rs`, `state.rs`, `handlers.rs`, `popup.rs`,
`dev_window.rs`) lost its reviewer to a usage limit, so **input, seat, IME
and popup-grab handling are still open** and the section is not complete.

Second pass, 2026-12-24, against `6d8a638ce` (lane audit-d, one reviewer,
source only). It read the open slice: `wayland_surface/{mod,state,handlers,
popup}.rs` and `dev_window.rs` in full for production code, the production
paths of `presentation/src/lib.rs`, the rest of `platform/wayland/src/lib.rs`,
and again the popup, focus-grab and hide paths of the backend for the input
traces. Its findings are S14-LOGIC-37 to -40, S14-PERF-32 and S14-DEAD-34.
S14-LOGIC-31 and -34 were fixed on `main` after the first pass (2026-12-24
log, "Core crash and data-loss fixes"); they were not re-read. All three
layers are now complete for production code. The testing backend and the test
modules were not read; see File coverage.

Compositor behaviour is stated as what the code sends and what the protocol
text requires. Nothing here was observed on sway or Hyprland.

## Process tree

Shell `SurfaceConfig` → output clamp → policy diff → recreate the role, or
`apply_config` (re-send layer state, commit, optionally wait for a fresh
configure) → SHM or GPU frame → damage and input region → attach and commit →
frame callbacks and buffer releases. GPU frames are submitted to a scene
worker and imported when it publishes; a pending frame is dropped when the
role object, scale or resolved extent changed underneath it. `GpuHealth`
turns a fault into one repainted frame, a suspension with backoff, or a
session-long fallback.

Session lock: the shell authority (`shell/src/shell/session_lock/`) moves
Unlocked → Locking → Locked ⇄ Authenticating. `lock_session` creates the
`ext_session_lock_v1` object and a raw-pixel fallback surface per output; lock
UI surfaces take outputs over from the fallbacks once the compositor confirms.
Only an authenticator success leads to `unlock_session`; dropping the lock
handle otherwise sends `destroy`, which leaves the session locked.

## Performance findings

- **S14-PERF-31 — A clipboard write spawns `wl-copy` and waits for it on the
  shell thread with no timeout. Confirmed blocking path; stall unmeasured.**
  `WaylandClipboard::write_text` (`platform/wayland/src/lib.rs:164-203`) does
  `Command::spawn`, `write_all` of the whole payload and `child.wait()`. Its
  only production caller is the request drain
  (`shell/src/shell/runtime/request.rs:1849`). The event loop does not turn
  until the helper exits; a helper that neither reads stdin nor exits holds
  input, paint and the session lock's authentication polling with it. The
  earlier cleanup defect (child left unreaped on a write error) is fixed.
  Recommendation: hand the write to a worker thread with a deadline that kills
  the child, or speak `wl_data_device` on the existing connection. Test: a
  stub command that sleeps; the shell turn must return within the deadline and
  the child must be reaped. Measurement: wall time of the request with the
  real `wl-copy` for 1 KiB and 1 MiB payloads. Noted in the interim report;
  not in the backlog.

- The core lock fallback allocates a new output-sized SHM buffer and refills
  every pixel of every fallback surface on each indicator change, which is
  each typed character (`session_lock.rs:108-143`, called from
  `set_lock_indicator`). Only the centred field changes. Unmeasured, and only
  reached when a lock UI is missing or unhealthy; not worth a backlog line
  unless typing on a 4K fallback proves slow.

- `SurfaceConfig::policy_snapshot` clones the namespace, title, app id and
  output name (`backend/config.rs:445-519`); one diff builds two snapshots,
  the shell diffs once per rendered surface per frame and `configure` up to
  four times. Reviewer-traced, unmeasured; measure allocations per frame with
  1/8/32 visible surfaces during an animation before changing it.

- Interim note on surface lookups by scan in input handlers: not re-read;
  remains under backlog **S14-PERF-002/003**.

- **S14-PERF-32 — Every `xdg_toplevel` configure forces a full redraw.
  Source-confirmed; unmeasured.** `WindowHandler::configure` sets
  `entry.needs_full_redraw = true` unconditionally (`handlers.rs:294-295`),
  also for a configure that only flips `activated`. Focusing or unfocusing a
  MESH window (Settings) repaints and presents the whole surface even when no
  `:activated` rule matches. Set it only when the size or a state changed.
  Measure: frames and damage area over ten focus changes of a 1200×800 window.

## Dead code and redundancy

- **S14-DEAD-31 — Unused platform contracts, and a production type named as a
  stub. Confirmed.** In `platform/wayland/src/lib.rs`: `CompositorCapabilities`
  and `StubCompositor` (`:207-234`) and `StubClipboard` (`:254-267`) have no
  reference anywhere in `crates/` or `tools/` outside their own definitions.
  `StubSurface` (`:236-252`), by contrast, is the shell's live surface intent
  record: `Shell.surfaces: HashMap<SurfaceId, StubSurface>`
  (`shell/src/shell/mod.rs:770`), read by output placement, safe areas and
  backdrop eligibility. Delete the three unused items; rename `StubSurface`
  (for example `SurfaceIntent`) and decide whether the `ShellSurface` trait
  still earns its place with one implementor plus test doubles. Risk is a
  rename across the shell and three runtime test fixtures; no behaviour
  changes.

- **S14-DEAD-32 — Backend items with no consumer. Reviewer-traced by
  repository-wide search.** `SurfaceConfig::transition_plan`
  (`backend/config.rs:522-530`, see section 13); the `take_dismissed_popups`
  chain (`backend/surfaces.rs:846`, `state.rs:1027-1037`, `lib.rs:1635`; the
  shell uses lifecycle events); `UnmeasuredSize::unmeasured` (`config.rs:35`);
  `SurfaceEntry::blur_committed` (written, never read, `entry.rs:393`); the
  `SurfaceConfigChange` alias and `surface_config_change` wrapper with a doc
  comment that is two merged comments (`config.rs:533-551`); the empty
  `backend/tests/benchmarks.rs`; unused rustix features `fs`, `mm`, `shm`
  (`Cargo.toml:19`). The doc on `layer_protocol_size` (`protocol.rs:142-144`)
  still says a zero height "falls back to the exclusive zone", which
  `map_anchor` no longer does.

- **S14-DEAD-33 — Tests that exercise no production code. Reviewer-traced.**
  All five tests in `backend/tests/scale.rs` assert float arithmetic on local
  closures; production uses `FractionalScale::protocol_buffer_scale`
  (`entry.rs:1077-1078`). Seven tests in `backend/tests/damage.rs:208-310`
  test the `cfg(test)` wrapper `scale_damage_rect_to_physical`
  (`damage.rs:189-195`), not the present path (`DeviceDamage::from_logical`,
  `present.rs:109`). Delete them or point them at the render crate's types.

- **S14-DEAD-34 — Second-slice leftovers.** `CompositorHandler::frame`
  (`handlers.rs:66-84`) and `SurfaceEntry::complete_legacy_frame_callback`
  (`backend/entry.rs:546`) serve callbacks created with SCTK's surface user
  data, but the crate's only `wl_surface.frame` request carries
  `FrameCallbackData` (`entry.rs:1108`). Possibly unused: confirm that no SCTK
  helper requests frames before deleting. `dev_window.rs:402-403` is an empty
  `mod tests {}`.

## Logic and core mechanics

- **S14-LOGIC-31 — After `finished` on a lock that was confirmed, the client
  sends `destroy` where the protocol asks for `unlock_and_destroy`. Confirmed
  against the protocol text; the consequence depends on the compositor.**
  `SessionLockHandler::finished` (`session_lock.rs:303-310`) sets
  `self.session_lock.lock = None`. Dropping the last `SessionLock` handle runs
  SCTK 0.19.2's `impl Drop for SessionLockInner`, which calls
  `self.session_lock.destroy()` unconditionally; `unlock_and_destroy` is sent
  only by `SessionLock::unlock()`. `ext-session-lock-v1` says of `finished`:
  "Upon receiving this event, the client should make either the destroy
  request or the unlock_and_destroy request, depending on whether or not the
  locked event was received on this object", and of `destroy`: "It is a
  protocol error to make this request if the locked event was sent". The
  protocol also allows `finished` after `locked` ("the finished event may
  still be sent at some later time in this object's lifetime, this is
  compositor policy"). A compositor that enforces the rule answers with
  `invalid_destroy`, a fatal error for the shell's whole Wayland connection,
  at the moment the compositor has just ended the lock by other means. A
  compositor that treats the object as inert after `finished` shows no
  symptom. Recommendation: in `finished`, call `lock.unlock()` before dropping
  when `lock.is_locked()`. That cannot unlock a session the compositor still
  holds locked, because the compositor has already declared the object
  defunct. Test: testing-backend case for Locked → Finished asserting the
  unlock request was chosen; verify on live Hyprland with the existing
  session-lock backlog item. New.

- **S14-LOGIC-33 — A tooltip popup's extent and window geometry are derived
  three ways, and only one honours `constraint_margin`. Arithmetic
  lead-verified; not reproduced.** Creation sizes the positioner from
  `PopupConfig::window_geometry`, which keeps `margin.min(side)` of each
  reserve inside the geometry (`popup.rs:151-176`). The configure handler
  adds the *full* padding back to the configured size
  (`handlers.rs:1160-1169`), and each commit stages geometry from the full
  padding (`backend/present.rs:288-292`,
  `entry.padding.content_rect(extent.0, extent.1)`). Tooltips are the
  production caller with a non-zero margin
  (`shell/.../render/child.rs:415-419`, `TOOLTIP_CONSTRAINT_MARGIN`). With
  the values from the unit test at `popup.rs:280` (size 150×70, padding
  22/22/22/3, margin 8) the positioner asks for 122×56 at (14,14); a
  configure echoing 122×56 sets the entry extent to 166×81 while the shell
  paints 150×70, so the viewport destination stretches the buffer, and the
  first commit moves the geometry origin to (22,22). With margin 0 the three
  agree, which is all the live popup test checks. The 2026-12-18 log entry
  records unit tests only for this change. Fix: derive the reserve outside
  window geometry once and use it in the handler and in
  `prepare_surface_state`. Test: a 122×56 configure with that config yields
  extent 150×70 and geometry (14,14,122,56). New.

- **S14-LOGIC-34 — Once the shared SHM pool has grown past 256 MiB every new
  buffer is refused, and the refusal ends the shell run loop. Gate
  lead-verified; trigger sizes computed, not reproduced.**
  `shm_pool_growth_allowed` (`backend/shm.rs:82-86`) returns
  `max(pool_len * 2, pool_len + allocation) <= MAX_SHM_POOL_BYTES` (512 MiB)
  and is evaluated on the pool's current length before every buffer creation
  (`backend/entry.rs:864-865`), whether or not the allocation needs growth.
  SCTK's `SlotPool` reuses free slots first and doubles on a miss, so a pool
  that has doubled past 256 MiB fails the gate for every later allocation
  however much of it is free; `backend/tests/shm.rs:62-63` asserts exactly
  that. The pool shrinks only when no surface holds SHM
  (`state.rs:1009-1021`), which never happens on the CPU path. The resulting
  `BufferAlloc` error from a parent surface propagates out of the render
  pass and `Shell::run` (`shell/.../render/mod.rs:1789-1799`,
  `runtime/mod.rs:755`). This is the fallback path (GPU unavailable,
  suspended or disabled): several 4K surfaces at two or three buffers each
  reach the threshold. Fix: gate on bytes actually allocated plus the
  request; decide in section 15 whether a buffer-budget error should be
  fatal. Test: a pool grown past 256 MiB and mostly freed still allocates a
  small buffer. New.

- **S14-LOGIC-35 — Live-compositor tests run in the plain unit suite and map
  real surfaces on the developer's session. Gating lead-verified.**
  `tests/live_compositor_matrix.rs:24-30` and
  `backend/tests/entry.rs:168-323` run whenever `WAYLAND_DISPLAY` is set;
  only the profiling cases are `#[ignore]`. The matrix's default config is a
  top-layer surface spanning both axes with a whole-surface input region
  (`protocol.rs:114`, `:156-160`); the entry test maps an 800-wide bar and a
  772×835 popup twice and asserts compositor-specific coordinates. Running
  `cargo test -p mesh-core-presentation` on the desktop briefly covers the
  screen and takes pointer input, and adds compositor-dependent failures to
  the baseline. Fix: an explicit opt-in variable or `#[ignore]`, and a small
  pointer-transparent surface. New.

- **S14-LOGIC-36 — GPU strikes are forgiven by time since resume, not since a
  presented frame. Lead-verified; may be intended.** `record_resume` sets
  `healthy_since` (`gpu_health.rs:89-91`) and `record_fault` clears strikes
  when 60 s have passed since then (`:60-66`). A restarted worker that fails
  its first frame more than a minute after resuming, as on an idle desktop,
  is forgiven every time, so `MAX_HARD_FAULTS` is never reached and each
  attempt costs a worker restart. Start the healthy window at the first
  committed frame after resume. Test: resume, 61 s with no frame, a device
  fault; strikes must be kept.

- **S14-LOGIC-32 — An explicit `MESH_BACKEND=layer-shell` still falls back to
  the dev window. Confirmed behaviour; a decision rather than a defect.**
  `PresentationEngine::select` (`presentation/src/lib.rs:679-707`) tries
  Wayland when it is forced or `WAYLAND_DISPLAY` is set, and on any
  initialisation error logs a warning and returns `Backend::DevWindow`. The
  production shell calls `select()` (`shell/src/shell/discovery.rs:1822`). On
  a compositor without layer-shell the user gets a minifb window with no
  layer placement, popups, session lock or GPU path, instead of a
  diagnostic. The live matrix no longer shares this path (it uses
  `connect_wayland`). Recommendation: fail with the protocol error when the
  backend was forced, and decide whether the unforced fallback should exist
  outside development builds.

- **S14-LOGIC-37 — A held-key repeat is cancelled by keysym name, so releasing
  Shift before the key leaves it repeating. Confirmed in MESH and SCTK source;
  not executed.** `press_key` arms the repeat under the keysym name at press
  time (`handlers.rs:977-1008`; `KeyboardRepeatState.key`, `state.rs:17-24`).
  `release_key` clears it only when the released key has the same name
  (`handlers.rs:1040-1041`, `state.rs:481-492`). SCTK computes a release's
  keysym from the current xkb state
  (`smithay-client-toolkit-0.19.2/src/seat/keyboard/mod.rs:629-630`); its own
  repeat compares `raw_code` instead (`:663-670`). Sequence: Shift down, `a`
  down (name `A`, repeat armed for `A`), Shift up (name `Shift_L`, no match,
  then `wl_keyboard.modifiers` drops the level), `a` up (name `a`, no match).
  The repeat stays armed. After the compositor's repeat delay the backend
  emits `Key Pressed("A")` and `TextInput "A"` at the repeat rate
  (`push_due_keyboard_repeats`, `state.rs:517-531`; `backend/events.rs:29-33`)
  until another key is pressed on a MESH surface or keyboard focus leaves
  (`handlers.rs:953-956`). No long hold is needed: the release order alone
  arms it. Typing a capital letter, `?` or `!` as the last character and
  pausing for the delay (600 ms by default on Hyprland) fills the focused
  input with that character, in the launcher and in the lock screen's password
  field. Any key whose keysym differs between press and release behaves the
  same: AltGr levels, keypad keys across NumLock, a layout switch while held.
  The shell loop also wakes at the repeat rate while the state is stuck
  (`shell/src/shell/runtime/mod.rs:387-392`). The shell's press/release
  pairing has the same mismatch (`held_key_surfaces`,
  `shell/src/shell/runtime/wayland.rs:175-181`, `:207-215`): such a release is
  routed by focus instead of to the surface that saw the press. Fix: identify
  a held key by `KeyEvent::raw_code` in the repeat state and in the key events
  the shell pairs. Test: press with keysym `A`, clear the modifiers, release
  the same raw code with keysym `a`; `keyboard_repeat` and
  `next_keyboard_repeat_at()` must be `None`. New.

- **S14-LOGIC-38 — A password field enables the input method with no content
  type, and no input reports its caret rectangle. Source-confirmed (the
  requests are never sent); the effect depends on the input method and was
  not reproduced.** `apply_text_input_state` sends `enable`,
  `set_surrounding_text` and `commit` only (`state.rs:331-364`);
  `set_content_type` and `set_cursor_rectangle` appear nowhere in the
  workspace. For a masked input the frontend publishes an empty surrounding
  text rather than no state
  (`frontend/runtime/src/component/input/mod.rs:79-88`), so text-input stays
  enabled on it. An active input method (fcitx5, an on-screen keyboard) then
  composes, predicts and may learn what is typed into a password field,
  including the lock screen's, while the painter hides the preedit of masked
  text ([section 12](12-rendering-and-paint.md), S12-LOGIC-24), so the user
  types blind until a commit. For ordinary inputs the candidate window has no
  anchor. A text-input `leave` drops the pending transaction
  (`handlers.rs:1227-1242`) but queues no edit, and the event model has no
  keyboard-leave, so a preedit on screen when focus leaves stays drawn. Fix:
  publish no text-input state for masked inputs (or send `content_type` with
  `sensitive_data|hidden_text` and purpose `password`), send the caret
  rectangle with each state, queue an empty-preedit edit on leave. Test: on
  the testing backend a focused `type="password"` input leaves text-input
  disabled, and a leave after a preedit clears it. New; no spec chapter
  covers input methods.

- **S14-LOGIC-39 — Losing the keyboard or the seat while a focus grab is
  pending leaves the layer surface keyboard-exclusive. Source-traced; not
  reproduced; rare.** A pointer press on an `on_demand` surface starts a
  `hyprland_focus_grab_v1` and re-commits the surface as `Exclusive`
  (`state.rs:658-677`, `:550-574`). `remove_capability(Keyboard)` and
  `remove_seat` release the grab through
  `release_focus_grab_for_seat_teardown`, which passes
  `reapply_config = false` (`state.rs:765-778`; `handlers.rs:448-450`,
  `:462-463`), so the applied mode stays `Exclusive` until the shell next
  configures that surface, which happens on its next render. Until then the
  compositor sends that surface all keyboard input. Window: 750 ms after the
  press. Pass `true` there; the surface is still alive. Test: grab, remove
  the keyboard capability, assert the applied mode is `OnDemand`.

- **S14-LOGIC-40 — The dev-window fallback names keys differently, never
  reports a pointer leave and sleeps in `pump`. Confirmed in source; it
  matters because S14-LOGIC-32 selects this backend silently.** Keys are
  named by `format!("{key:?}")` of minifb's enum (`dev_window.rs:382-384`):
  `Left`, `LeftShift`, `Key1`, where the Wayland path emits `ArrowLeft`,
  `Shift_L`, `1` (`handlers.rs:1114-1131`), so arrow navigation and keybind
  matching do not work there. `poll_events` emits `PointerMove` while the
  pointer is inside and never `PointerLeave` (`:249-260`), so hover and
  tooltips stick. `pump` calls `Window::update` per window (`:239-244`), and
  minifb sleeps up to the 60 fps frame time inside it
  (`minifb-0.27.0/src/rate.rs:27-39`) on the shell thread. `(width * height)
  as usize` multiplies in `u32` (`:229`, `:347`). Bring the names and the
  leave event in line, or keep the backend out of non-development builds.

- Unconfirmed, no touch device or trace: `TouchHandler::down` discards its
  serial (`handlers.rs:1653-1682`), and only pointer presses call
  `request_surface_focus` or carry a `PointerButtonIdentity`. A tap would
  then neither ask for keyboard focus on an `on_demand` surface nor give a
  click popover the serial `xdg_popup.grab` needs on a compositor without
  the Hyprland focus grab.

Interim findings re-verified:

| Interim ID | Status | Evidence |
| --- | --- | --- |
| S14-LOGIC-22 physical mode pixels used as logical size | Fixed | `backend/surfaces.rs:984-1011`: the mode fallback goes through `logical_size_from_mode`, which swaps axes for rotated transforms and divides by the integer scale (log entry 2026-11-14) |
| S14-LOGIC-23 seat cancellation misses `TextInputEdit` and `KeyboardEnter` | Fixed | `state.rs:1436-1446`: `is_keyboard_event` lists all six variants |
| S14-LOGIC-24 live matrix can run on the dev window; resize case does not resize | Fixed | `tests/live_compositor_matrix.rs:29` uses `connect_wayland().expect(..)`; the resize case reconfigures to `(width + 32, height + 16)` and asserts the old frame is not presented (`:436-458`) |
| S13-LOGIC-21 `center` absent from the reconfigure diff | Fixed | See [section 13](13-surface-policy-and-configuration.md) |
| Flush `WouldBlock` treated as backpressure (uncommitted then) | In the tree | `backend/events.rs:106`, `:231`, `:283`, `:301` |

## Existing backlog or audit overlap

The backlog's session-lock follow-up (verify `mesh-shell lock` on live
Hyprland) is where S14-LOGIC-31 should be checked. S14-PERF-002/003 covers
region and input-queue work. Blocking file I/O on the shell thread is a
backlog item; the clipboard helper is a process wait, not listed there.

S14-LOGIC-37 is next to backlog S15-LOGIC-35 (shell shortcuts fire on every
repeat event) but is a different defect: here the repeat never ends.

## Refuted suspicions

- Dropping a held lock does not unlock the session. SCTK's drop sends
  `destroy`, not `unlock_and_destroy` (`smithay-client-toolkit-0.19.2`
  `src/session_lock/mod.rs:90-97`, "choosing not to unlock here results in us
  failing secure"), as the module header claims.
- The shell never releases a lock the compositor has not confirmed. Secrets
  are accepted only in `Locked` (`session_lock/mod.rs:299`), a result is
  honoured only in `Authenticating` (`:353`), and `unlock_session` is called
  only for `Resolution::Unlock` (`integration.rs:150-156`), so there is no
  `destroy` racing an in-flight `locked`.
- No module can unlock. `route_locked_input` consumes keyboard input for every
  non-lock surface while the lock is held (`integration.rs:296-298`), and no
  request path reaches `unlock_session` other than the authenticator result.
- A stored role cannot make an ordinary root a lock surface (section 13).
- An output plugged in while locked is covered at once by a fallback
  (`session_lock.rs:352-356`), and one that loses its lock UI gets its
  fallback back (`restore_fallback_after_lock_surface`, `:284-291`).
- `GpuHealth` cannot stick disabled on stalls: they never count as hard
  faults, and the fifth hard fault inside one unhealthy period disables
  (`gpu_health.rs:55-88`). The forgiveness window is the subject of
  S14-LOGIC-36.
- Unmapping never commits a null buffer; hiding destroys the role
  (`backend/present.rs:36-55`), and role recreation creates the replacement
  before destroying the old one (`backend/surfaces.rs:214-237`).
- Teardown releases the dmabuf ring, viewport, fractional-scale, blur and
  focus-grab objects (`state.rs:833`, `backend/entry.rs:552-569`); frame
  callbacks from a destroyed role are rejected by generation
  (`entry.rs:104-112`). Reviewer-traced.
- Damage is always sent as `damage_buffer`, clipped to the physical buffer
  (`entry.rs:1056-1075`); SHM copies use checked arithmetic
  (`backend/damage.rs:23-59`, `:209-273`); a floating surface never sends
  0×0 (`protocol.rs:156-169`). Reviewer-traced.
- A GPU frame recorded for a destroyed role, an old scale or an old extent is
  not committed: `poll_scene_completions` checks the object generation, scale
  and resolved extent before import (`gpu.rs:915-929`), with the documented
  exception for a window mid-resize. A stall found mid-pass fails every
  remaining frame at the end of the pass (`:1017-1020`).

Second pass:

- Keyboard focus loss does not leave a repeat running. `leave` clears focus
  and repeat unconditionally, also for a surface the backend no longer knows
  (`handlers.rs:953-956`). `enter` on another surface, `RepeatInfo::Disable`,
  capability and seat removal and surface teardown clear it too
  (`handlers.rs:901-905`, `:1091-1095`; `state.rs:1185-1187`, `:1235-1246`).
- Hiding does not strand input ownership. An invisible present goes through
  `destroy_surface`, `teardown_surface_tree` and `cancel_surface_input`
  (`backend/present.rs:36-55`, `state.rs:912-960`), which drops queued events
  for the id, emits one `PointerLeave`, `TouchCancel` or gesture end, and
  clears keyboard, repeat and text-input ownership.
- A release dispatched in the same poll as due repeats wins: `poll_events`
  dispatches before `push_due_keyboard_repeats` (`backend/events.rs:29-33`).
  Catch-up after a stall is capped at 64 repeats per poll (`state.rs:7`,
  `:200-217`).
- No handler can panic on a protocol event. The `unreachable!` dispatchers
  are for interfaces without events, bound at fixed versions
  (`handlers.rs:707-785`, `:1289-1452`); the two `expect`s in
  `cancel_surface_input_state_for_seat` follow an `is_some_and` check
  (`state.rs:1165-1196`).
- A focus grab cannot outlive its deadline: one with no request time counts
  as expired (`state.rs:697-699`) and the shell sleeps no longer than
  `next_focus_grab_deadline` (`state.rs:502-515`).
- Text-input offsets cannot cause a protocol error: state is checked against
  4000 bytes and character boundaries before it is stored (`lib.rs:100-129`),
  and the frontend windows longer text around the caret on boundaries
  (`frontend/runtime/src/component/input/mod.rs:104-117`).
- Output removal: `output_destroyed` drops lock fallbacks and output
  membership (`session_lock.rs:399-418`). `input_output` can keep naming the
  removed connector; the placement resolver documents an unknown active
  output as ignored (`surface-policy/src/outputs.rs:297`; body not re-read).
- The engine facade holds no logic of its own: the Wayland arms of
  `lib.rs` 1300-2258 delegate one to one.

## Tests and benchmarks needed

Tooltip configure arithmetic (S14-LOGIC-33). A grown-then-freed SHM pool
still allocating (S14-LOGIC-34). Locked → Finished request choice
(S14-LOGIC-31). A stalled clipboard helper with a deadline (S14-PERF-31).
Resume-then-late-fault strikes (S14-LOGIC-36). A forced-backend failure
returning an error (S14-LOGIC-32). None ran.

Second pass: the Shift-release-order repeat case (S14-LOGIC-37); a masked
input leaving text-input disabled, and a leave clearing a preedit
(S14-LOGIC-38); a grab followed by keyboard capability removal
(S14-LOGIC-39); frames per focus change of a window (S14-PERF-32). None ran.

## File coverage

Read in full by the backend reviewer, all three layers:
`presentation/Cargo.toml`, `src/egl_vendor.rs`,
`src/wayland_surface/backend/{mod,config,entry,surfaces,protocol,present,
events,damage,shm,blur,gpu,gpu_health}.rs`,
`backend/tests/{mod,benchmarks,scale,shm,entry,config}.rs`,
`tests/live_compositor_matrix.rs`; `backend/tests/damage.rs` partially
(85-210 plus the test index).

Read by the lead: `src/wayland_surface/session_lock.rs` (1-510, all
production code), `platform/wayland/src/lib.rs` (120-300),
`presentation/src/lib.rs` (668-712), `popup.rs` (140-180), `handlers.rs`
(1146-1170); `state.rs` searched for the interim finding. The shell side of
the lock was traced in `shell/src/shell/session_lock/integration.rs` (1-329)
and `mod.rs` (28-60, 245-392).

Second pass (audit-d), production code read in full: `wayland_surface/mod.rs`,
`state.rs` (1-1505; test modules 1507-2175 skimmed), `handlers.rs` (1-1839),
`popup.rs` (1-280; tests 281-396 not read), `dev_window.rs`,
`platform/wayland/src/lib.rs` (1-125) and its `Cargo.toml`.
`presentation/src/lib.rs`: 1-520, 671-712, 1244-1280, 1482-1760, 1830-1900
and 2259-2723 read; 1300-1482 and 1900-2258 checked arm by arm as
delegations. Re-read for the traces: `backend/surfaces.rs` 135-270, 440-670
and 785-850, `backend/events.rs` 1-135, `backend/present.rs` 1-80,
`backend/gpu.rs` 150-470, `session_lock.rs` 370-420. Outside the section:
SCTK `seat/keyboard/mod.rs` 622-771, `shell/src/shell/runtime/wayland.rs`
1-330, `shell/src/shell/runtime/mod.rs` 370-420,
`frontend/runtime/src/component/input/mod.rs` 55-135, minifb `rate.rs`.

Unread at `6d8a638ce`: the testing backend in `presentation/src/lib.rs`
(520-670, 712-1243 and the `Testing` arms) and its tests (2724-3690), the
test modules named above, and `backend/tests/damage.rs` outside 85-210. The
interim report's "28/28 files read" described the 2026-11-07 revision and
does not carry over.
