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

## Tests and benchmarks needed

Tooltip configure arithmetic (S14-LOGIC-33). A grown-then-freed SHM pool
still allocating (S14-LOGIC-34). Locked → Finished request choice
(S14-LOGIC-31). A stalled clipboard helper with a deadline (S14-PERF-31).
Resume-then-late-fault strikes (S14-LOGIC-36). A forced-backend failure
returning an error (S14-LOGIC-32). None ran.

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

Unread at this revision: `platform/wayland/Cargo.toml` and the first 120
lines of its `lib.rs`; `presentation/src/lib.rs` (3,693 lines) apart from the
range above; `dev_window.rs`; and `wayland_surface/{mod,state,handlers,popup}.rs`
apart from the ranges above. The interim report's "28/28 files read"
described the 2026-11-07 revision and does not carry over.
