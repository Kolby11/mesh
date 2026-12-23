# Section 15 — Shell core and orchestration

Reviewed 2026-12-24 at `5d79522da`. This replaces the November interim notes for this section; their findings are re-checked in [Existing backlog or audit overlap](#existing-backlog-or-audit-overlap).

## Scope and coverage

Package `mesh-core-shell` (`crates/core/shell/`), plus the shipped root graph, settings and profile documents under `config/`. The inventory now holds 151 files: 89 Rust sources, the harness prelude, `Cargo.toml`, 49 profile documents and 11 other `config/` files. It was 76 on November 6; `session_lock/`, `harness/`, `backend/ingress.rs`, `output_placement.rs`, `diagnostics_service.rs`, `timeline.rs`, `surface_geometry.rs`, `resource_explanation.rs` and `runtime/render/appearance_fade.rs` are new since then.

Read-only: nothing was built, run or measured. Four reviewers read the production sources by area (backend and services, profiles and discovery, event loop and requests, render and theme) and were stopped before they reached the test files. Every finding listed as confirmed below was then re-read by the coordinator at the cited lines; where a consequence was traced only by reading, the finding says so. Reviewer findings that were not re-read are under [Unconfirmed](#unconfirmed-reviewer-findings).

Not reviewed: `tests/*.rs` (26 files), `harness/*` except `mod.rs`, `component_integration/*` except `mod.rs`, `runtime/render/tests.rs`, `performance_tests.rs`, `backdrop/scan_tests.rs`, `session_lock/tests.rs`, and the tail test module of `runtime/profiling.rs`. Because no test file was read, "no test covers this" is stated only where a grep was run.

## Process tree

```text
Shell::new
  settings store, PackageTransaction::recover, profile or legacy graph, theme, locale
run
  eventfd + signals -> spawn backends (staged as pending, purpose Startup) -> IPC server
  -> mount components -> cached service replay -> CoreEvent::Started
loop turn (runtime/mod.rs:689-815)
  inputs      Wayland events (32 per turn), shell inbox (256 per turn, coalesced)
  messages    backend lifecycle/state/results (identity, generation, epoch checked),
              worker completions (theme preparation, durable commit, graph candidate,
              profile write), IPC requests, watcher notifications
  per turn    session lock sync, component ticks, surface transitions,
              profile switch commit/prepare/queue, graph reconcile retry, handoff,
              output placement
  effects     enqueue_effects -> EffectScheduler (per source 64 effects / 64 KiB,
              per frame 512 / 512 KiB, per transaction 256) -> apply_request
  then        flush_throttled_commands -> render -> finish_frame -> flush
requests
  service call  reject_service_command (capability, method, payload, contract)
                -> core-owned follow-up, or throttle -> provider queue
  durable write worker thread; later writes park per key; completion settles calls
  optimistic    apply_bound_service_state -> confirmed by an equal provider snapshot,
                rolled back by a failed terminal status
providers
  candidate -> pending (private until `running` and, if stateful, a valid snapshot)
  -> replace_backend_runtime (only writer of service_handlers)
  failure -> supervision (1 s, 2 s, 4 s; three cycles; quarantine; failover)
profile switch
  prepare (graph, settings, locale, resource job, candidate providers) -> mount
  candidates -> commit when providers are ready or 250 ms after start: pointer,
  resource snapshot, package journal, then infallible swaps -> hand-off (800 ms paint
  wait, fade, retire)
  abort: retire candidates, restore module config, abort journal, restore pointer
shutdown
  close ingress -> drop command senders -> join tasks (2 s each) -> abort restart
  timers -> IPC shutdown -> remove socket
```

Errors: component failures are contained and quarantined per component; effect errors become a diagnostic and a failed call result; every other `Err` leaves `run` and tears the shell down.

## Performance findings

### S15-PERF-23 — Cancelling a pending profile preparation joins its worker on the shell thread

`discovery.rs:606-617`:

```rust
impl Drop for ResourcePreparationJob {
    fn drop(&mut self) {
        if self.worker.is_some() {
            self.cancel();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
```

A second profile switch drops the first one's `PendingResourcePreparation` on the shell thread (reviewer cites `profile.rs:2288-2298` and `3357-3361`; those two call sites were not re-read). The worker tests its cancel token between units only, so the shell blocks for the rest of the unit in progress; the reviewer names host resource discovery (`discovery.rs:827-829`) as the longest one.

**Confidence: confirmed blocking join; duration unmeasured. New.** Hand the cancelled job to the existing bounded reclaim worker. Measure two switches 10 ms apart with `mesh_timeline`: shell-thread stall on the second request, before and after.

### S15-PERF-24 — Inactive theme packs are still read and parsed on every graph activation

`surface_layout.rs:198-200` says an inactive descriptor's "source is opened and parsed only when selected", but `215-225` calls `graph.theme_catalog().load_pack(&descriptor.id, &mode.name)` for every descriptor that is not active. The November interim note recorded this; it is unchanged. With about fifty shipped themes this runs on the shell thread inside profile-switch preparation and graph commit.

**Confidence: confirmed code and stale comment; cost unmeasured. Overlaps the backlog line "A profile switch loads the candidate graph on the shell thread (100–150 ms) and its commit still takes 170–210 ms, mostly the theme publish and service seeding".** Measure `prepare_theme_state_for_graph` alone on the shipped graph before changing it; if it is a real share of the commit, build catalog entries from descriptors and parse on selection, as the comment already claims.

Reported by reviewers and not re-read: a watcher-triggered reconcile in profile mode reads the graph on the worker and again synchronously (`profile.rs:909-915`, `1375`); `record_backend_method_result` clones each command result into the debug ring with the overlay off (`runtime/mod.rs:1126-1133`, re-read: the clone is there; whether the ring is consulted when debugging is off was not traced); the theme service payload re-reads the profile document on the shell thread (`runtime/theme.rs:1378-1409`). All are unmeasured hypotheses.

## Dead code and redundancy

### S15-DEAD-21 — Five `shell.sounds` settings have no consumer

`crates/core/foundation/config/src/lib.rs:352-365` declares `startup`, `shutdown`, `device_connected`, `device_disconnected`, `error` and `notification`. `sounds.rs:8-10` has one variant, `SoundKind::Startup`, and a grep of `crates/` and `modules/` for the other five field names finds only the config struct and the LSP settings schema, which documents each as "Played when…". Together with S15-LOGIC-37 no shell sound works.

**Confidence: confirmed by grep. New.** Either wire each event or remove the fields and their schema rows.

### S15-DEAD-22 — Seven legacy `package.json` manifests under `config/modules/`

`config/modules/@mesh/{networkmanager,panel,pipewire-audio,pulseaudio-audio,quick-settings,shell-theme,upower}/package.json` are not referenced by any Rust source, script or current doc; the root graph's `modulesDir` is `../modules`. `module.json` is the only accepted manifest. The 2026-09-01 section 02 report and the 2026-08 log ("Not done") already name them; no backlog line does.

**Confidence: confirmed unreferenced. Already in an older audit.** Delete the directory.

### S15-DEAD-23 — Core names shipped modules in the debug benchmark and inspector paths

`runtime/debug.rs:1344-1347` and `1404-1418` map benchmark scenarios to `@mesh/navigation-bar`, `@mesh/audio-popover`, `@mesh/settings` and `@mesh/debug-inspector`; `runtime/render/mod.rs:31` and `runtime/request.rs:31` hold `DEBUG_INSPECTOR_SURFACE_ID`. These modules are replaceable ([00 §2](../../../../../docs/spec/00-philosophy.md#2-core-owns-platform-invariants-modules-own-experiences)); under a profile without them the scenarios wait forever. `runtime/request.rs` also files about thirty `mesh.packages` diagnostics under the literal owner `"@mesh/settings"` whoever the caller is.

**Confidence: confirmed. New.** Let the inspector declare its benchmark targets, and attribute package diagnostics to the calling module.

No removable shell API was demonstrated. `module_config::atomic_write` duplicates the core helper with weaker durability; see S15-LOGIC-41.

## Logic and core mechanics

Ranked by severity.

### S15-LOGIC-25 — An optimistic bound field stays pinned when the provider settles on a different value

`runtime/service_state.rs:143-152`, applied to every incoming provider snapshot:

```rust
if payload.get(&key.1).is_some_and(|actual| service_values_equivalent(actual, &expected.optimistic)) {
    if let Some(confirmed) = self.pending_bound_service_state.remove(&key) { ... }
} else {
    payload[key.1.as_str()] = expected.optimistic.clone();
}
```

`386-391`: on `"completed"` the settle path records `terminal_status` and returns. The only other removals of a pending entry are the failure rollback (`:444`) and shutdown (`runtime/mod.rs:938`). `service_values_equivalent` (`:1252-1258`) accepts exact equality or a float difference below `f64::EPSILON`.

Scenario: a component writes a state-bound field, the provider completes the call and publishes what the device accepted, which differs: a volume or brightness quantized to device steps, or a value the provider clamps. The shell overwrites that field in every later snapshot with the written value. Every observer shows the value the device does not have, and later external changes to the field (hardware keys, another client) are masked too, until something writes the field again or the provider stops. The `bound_service_state_transactions` entry for the chain is not freed either.

**Confidence: confirmed control flow; no provider was run to show a differing echo. New.** After a `completed` terminal status the next provider snapshot is authoritative: drop the overlay then, equal or not. Test: bound command, `Completed` result, then a snapshot carrying a different value; assert the provider's value is published and both maps are empty.

### S15-LOGIC-26 — A pending provider has no readiness deadline and blocks profile switches and graph reconciliation

`backend/lifecycle.rs:1233-1247`: a stateful provider that reports `running` without a snapshot sets `pending.started = true` and logs "waiting for a valid initial service snapshot". No timer removes a `pending_backend_runtimes` entry; a grep of `backend/*.rs` for a deadline finds only the shutdown join and the restart timer. While the map is non-empty:

- `profile.rs:1205` and `:1316` reject activation with "a provider switch is already being prepared";
- `profile.rs:2312-2317` `profile_switch_must_wait` parks every switch;
- `profile.rs:901` and `:951` block graph activation and reconciliation;
- `backend/supervision.rs:229-233` re-defers restarts every second.

Scenario: a provider's `start(self)` suspends on a host call that never returns, or a stateful provider starts and never publishes a valid snapshot (at startup, after an explicit provider selection, or as a supervised restart). Every later profile switch is rejected or parked and hot reload stops reconciling the graph until the shell is restarted. The 250 ms adoption rule covers profile-switch candidates (`profile_candidates`), not this map.

**Confidence: high for the missing deadline and the blockers; whether a script execution budget ends a suspended `start` was not traced. New.** Give each pending runtime a deadline and retire it as `InitFailed` through `retire_failed_backend_candidate`. Test: stage a candidate that reports `running` and no snapshot, advance time, assert it is retired and a queued profile switch proceeds.

### S15-LOGIC-27 — Package install and uninstall start an activation while another transition is in flight

`package.rs:118-191` (`apply_install_module`) begins a `PackageTransaction`, commits the installed graph, calls `discover_modules` and `resolve_modules`, then `configure_install_activation`, with no check of `profile_transition_pending()`, `pending_profile_write` or `pending_control_plane_commit`. The request arm (`runtime/request.rs:2140-2155`) adds none. Compare `apply_set_module_enabled`, which refuses during a profile switch (`request.rs:1075`). The activation entry point checks only `pending_backend_runtimes` (`profile.rs:1316`) and then assigns `self.pending_resource_preparation = Some(...)` (`profile.rs:1486`) unconditionally.

Scenario: a profile switch is preparing, or prepared and waiting up to 250 ms for providers, when a `mesh.packages.install` or `uninstall` call arrives. The install mutates the live graph and overwrites the pending preparation. By reading only: the earlier switch's IPC acknowledgement is dropped without a `rejected` or `superseded` reply, its `ModuleConfigRollback` is not restored, and `launch_profile_candidates` (`profile.rs:1654`) replaces `profile_candidates` without retiring the earlier provider slots.

**Confidence: missing guard confirmed; the consequences were traced by reading and not reproduced. New; related to the backlog's "one revisioned activation coordinator" line, which does not name this hole.** Reject or queue package operations while a transition, profile write or control-plane commit is pending, and make activation refuse to overwrite a pending stage. Test: hold a profile candidate (`hold_profile_candidate_for_test`), call `apply_install_module`, assert a typed rejection and an intact candidate.

### S15-LOGIC-28 — The closing-popover repaint loop uses child indices that an earlier iteration can invalidate

`runtime/render/child.rs:492-518` collects `closing_indices: Vec<usize>` and then, per index, reads `self.components[index].children[child_index]` and calls `paint_and_present_child_surface`. That function calls `destroy_child_surface_at` when the paint reports nothing painted (`:684-687`) or presentation fails (`:743-748`), and `destroy_child_surface_at` does `self.components[index].children.remove(child_index)` (`runtime/render/mod.rs:1488`). `paint_child_surface` returns `Ok(false)` when the popover's node is no longer in the tree (`frontend/runtime/src/component/shell_component/mod.rs:2213-2218`).

Scenario: two popovers of one component are in their exit transition in the same frame (a menu and its submenu), and the first is destroyed in the loop because its node was removed or its present failed. The second saved index now points one past its child: an out-of-bounds index panic, which ends the shell process, or a different child painted with the wrong size.

**Confidence: high for the stale-index defect; whether the paint-cache early return (`:618-640`) is taken first for a vanished node was not traced, so reachability through that branch is medium. New.** Iterate by node key and resolve the position on each pass, as the request loop above it does. Test in `tests/child_surface.rs`: two closing popovers, the first node removed mid-exit.

### S15-LOGIC-29 — One surface that measures past the buffer cap terminates the shell

`runtime/render/mod.rs:928-941` inside `render_components_inner`:

```rust
if requested_bytes > MAX_BUFFER_BYTES {
    return Err(ShellRunError::BufferAlloc { surface_id: surface_id.clone(), ... });
}
```

The same error is returned for a popup at `runtime/render/child.rs:556-569`, and for a failed canvas allocation at `render/mod.rs:981` and `child.rs:585`. The loop calls `self.render_components_inner()?` (`runtime/mod.rs:755`), so the error leaves `run`. Build, render and callback errors on the same path are contained with `contain_component_failure` (`render/mod.rs:248`, `421`, `1009`).

Scenario: a module's content-measured surface or popover measures above 512 MiB of pixels (`PixelBuffer::MAX_BYTES`), or the process-wide pixel budget is exhausted. The whole desktop shell exits because of one component, against the failure-isolation contract in the architecture overview ("Script errors require local diagnostics and bounded failure handling").

**Confidence: confirmed control flow; no oversized fixture was run, and layer surfaces are bounded by the compositor first, so popups and windows are the likely triggers. New.** Contain `BufferAlloc` like other component failures (diagnostic, failure card or quarantine). Test: a harness component with an oversized popover; assert the shell keeps running and records the diagnostic.

### S15-LOGIC-30 — A parked throttled command is dropped without a result when the next call arrives after the interval but before the flush

`runtime/request.rs:2540-2556`: when `now - last_send >= COMMAND_THROTTLE_INTERVAL`, the dispatcher inserts a fresh `CommandThrottleState { last_send: now, pending: None }` over the existing entry. The branch that parks a command (`:2566-2586`) completes a superseded parked call with `"superseded"`; this branch does not look at the entry's `pending` at all. `flush_throttled_commands` runs after `process_effects` in the turn (`runtime/mod.rs:750-754`).

Scenario: during a slider drag, A is sent at 0 ms and B parks at 90 ms. A turn at 104 ms processes the next pointer event before the flush: C is sent and the entry is replaced. B is never sent and never completed, so its caller gets no result, its `pending_service_call_routes` entry stays until the provider generation stops or the component unmounts, and its bound-state transaction stays open. The provider does receive the newest value.

**Confidence: high (both branches and the turn order re-read; the 2 ms window was not reproduced). New.** In the send branch, take the previous `pending` and complete it as superseded. Test: dispatch A, B inside the window, advance past the interval, dispatch C without flushing; assert B's caller received `superseded` and its route is gone. The existing throttle tests flush explicitly.

### S15-LOGIC-31 — Rejected `mesh.packages.set_provider` and `set_module_enabled` calls are answered as applied

`runtime/request.rs:2130-2139`:

```rust
CoreRequest::SetProvider { interface, provider_id } => {
    self.apply_set_provider(&interface, &provider_id);
    Ok(VecDeque::new())
}
CoreRequest::SetModuleEnabled { module_id, enabled } => {
    Ok(self.apply_set_module_enabled(&module_id, enabled))
}
```

`apply_set_module_enabled` (`:1058-1234`) records a diagnostic and returns an empty queue for every refusal: recovery mode, a profile switch in progress, a provider being prepared, an unknown module, disabling `@mesh/settings`, a failed write. `process_effects` (`:703-711`) then calls `settle_core_service_call(call_id, Ok(()))` because no durable write started.

Scenario: a settings or package UI calls either method in any refused state. The call result reports success, so the UI cannot show the refusal or revert its control.

**Confidence: confirmed by reading; the settle payload was not inspected beyond `Ok(())`. New.** Return `Result` with the refusal text, as the neighbouring theme and settings arms do. Test: `mesh.packages.set_module_enabled {module_id: "@mesh/settings", enabled: false}` through a component call; assert `ok: false`.

### S15-LOGIC-32 — Re-mounting a surface during activation detaches its diagnostics from the collector

`profile.rs:2605-2607` registers the candidate with `self.diagnostics.register_instance(root.module.clone(), instance_id.clone())`, and `register_instance` (`crates/core/foundation/diagnostics/src/lib.rs:838-850`) inserts under `(module_id, instance_id)`, replacing the live component's handle. At commit the old component with that surface id is retired (`profile.rs:3012-3014`) and `retire_component` ends with `self.diagnostics.unregister(&module_id, &surface_id)` (`discovery.rs:2737`), which removes the candidate's entry. `register_component` (`profile.rs:3044`) does not register again; the only `register_instance` callers are the mount sites (`profile.rs:2607`, `discovery.rs:2564` and `2866`, `output_placement.rs:439`).

Scenario: a root keeps its instance id across an activation but is mounted anew (its manifest or grants changed, or a profile switch re-prepares it). The new component records issues into a handle the collector no longer holds, so they are absent from `snapshot`, the active-issue list and `mesh.diagnostics`. If the candidate is aborted instead, `abort_profile_candidate` (`profile.rs:3380-3395`) does not unregister it (reviewer-reported; the abort path was not re-read), leaving the live component's handle replaced by one that points at a dropped component.

**Confidence: confirmed for the commit path. New.** Register the candidate's diagnostics after the old component is retired, and restore the previous handle on abort. Test: change a mounted root's manifest, let the activation commit, raise a handler error, assert it appears in `shell.diagnostics.snapshot()`.

### S15-LOGIC-33 — An effect heavier than the per-source byte budget can never run, and scheduler quarantine is never lifted

`runtime/request.rs:298-333`: an effect is deferred when `source_bytes.saturating_add(weight) > MAX_EFFECT_BYTES_PER_SOURCE_PER_FRAME` (64 KiB), even when `source_bytes` is zero. Only effects above the frame budget (512 KiB, `:285`) are dropped. `weight` is the length of the request's `Debug` form plus 64 (`:532-550`).

- A component that issues one request between 64 KiB and 512 KiB (a large service payload) has it deferred every frame; after three frames (`MAX_SOURCE_BUDGET_VIOLATIONS`) the source is quarantined, and `report_effect_scheduler` (`:878-893`) drives the whole component into quarantine.
- A core-sourced effect of that size is deferred forever (`if source.is_core() { ...; continue; }`), so `has_pending()` stays true.
- `quarantined_sources` is only inserted into; no non-test code removes from it. `EffectSource` includes a `generation`, so a source recovers only when that changes.

**Confidence: confirmed scheduler logic; which shipped call produces a payload this large, and when a source's generation changes, were not traced. New.** Fail an over-budget effect once with an error to its call, and clear a source's quarantine when its component recovers. Test: one 100 KiB effect from a component source across four frames; assert one failed call and no quarantine.

### S15-LOGIC-34 — The 256-effect transaction cap is shared by every source in a loop turn, and deferred effects run after newer ones

`runtime/mod.rs:730-749` gathers every source's requests for the turn into one `pending` queue and one `enqueue_effects` call; `enqueue_batch` (`runtime/request.rs:161-176`) gives the whole batch one transaction id. `:335-346` drops, not defers, each effect once `transaction_counts[id]` reaches `MAX_EFFECTS_PER_TRANSACTION`. Sources that each stay within their own 64-per-frame budget lose requests when the turn's total passes 256 (startup mount plus `Started`, a profile switch, a service update fanned out to many instances), with one `effect_scheduler_transaction_budget_exceeded` diagnostic.

Separately, `begin_frame` (`:254-261`) re-queues deferred effects behind whatever the same source queued since, so a deferred `Show` can run after a newer `Hide`.

**Confidence: confirmed mechanism; no shipped profile was shown to reach 256 in a turn. New.** Count per (transaction, source), or give each origin its own transaction; put deferred effects at the front of their source queue. Test: five sources enqueue 60 effects each in one batch; assert all 300 run, in per-source order.

### S15-LOGIC-35 — Shell-global shortcuts fire on every key-repeat event

`crates/core/presentation/src/wayland_surface/state.rs:201-217` synthesizes repeats as plain `DevWindowKeyEvent::Pressed`. `runtime/wayland.rs:358-378` passes every `KeyPressed` to `shell_global_shortcut_request_with` and enqueues the result. `mod.rs:658-668` maps the shortcuts to `ToggleSurface` (help), `SwitchProfile` (next profile), `ToggleDebugOverlay` and `ToggleDebugElementPicker`.

Scenario: holding the debug-overlay chord past the repeat delay toggles the overlay at the repeat rate; holding the profile chord requests the next profile on every repeat.

**Confidence: high (no repeat flag exists on the event and the shortcut path has no held-key check); not run. New.** Ignore a shortcut press while the same key is already held. Test: two `Pressed` events for the debug chord without a release; assert one `ToggleDebugOverlay`.

### S15-LOGIC-36 — The IPC socket path is taken from, and deleted under, another owner

Three related defects in `ipc.rs` and its callers:

1. `ipc.rs:65-77` removes any existing socket at the path without probing whether a live shell is listening, and no single-instance guard exists (grep for a lock or pid file in the shell and CLI found none). A second `mesh-shell start` in the same session takes the first shell's socket; when the second exits, `shutdown_runtime` removes the path (`runtime/mod.rs:945`), and the first shell is unreachable for `mesh-shell surface`, `keys`, `lock` and every compositor bind that execs the CLI.
2. `runtime/mod.rs:945` runs `let _ = std::fs::remove_file(ipc_socket_path);` even when `spawn_ipc_server` refused the path. A regular file the server would not replace (`ipc.rs:67-75`) is deleted on the way out.
3. `mod.rs:1177` builds the fallback directory from `std::env::var("UID")`. `UID` is a shell variable that is not exported, so without `XDG_RUNTIME_DIR` every user resolves `/tmp/mesh-unknown`; the second user fails the owner check in `prepare_ipc_parent` (`ipc.rs:145`) and `ShellRunError::IpcInit` ends the run. `ipc.rs:164-170` already wraps `getuid()`.

**Confidence: confirmed by reading for all three. New.** Probe-connect before unlinking, remove the path only if this process bound it, and use `getuid()` for the fallback. Tests: a refused regular file survives shutdown; a second server on a live socket is refused.

### S15-LOGIC-37 — The startup sound is dispatched before any provider can receive it

`runtime/mod.rs:671-679` calls `dispatch_service_command("mesh.audio", "play_sound", ...)` before the first loop turn and discards the result. Providers are staged with `PendingBackendPurpose::Startup` (`backend/lifecycle.rs:872`); `service_handlers` is written only in `replace_backend_runtime` (`:807`), which runs when a `running` lifecycle message is handled inside the loop. The dispatch therefore takes the "no handler registered" branch (`runtime/request.rs:2602-2604`) and returns service-unavailable. [01 §4](../../../../../docs/spec/01-module-system.md) describes startup playback as shipped.

**Confidence: high; not run. New.** Dispatch when `mesh.audio` first becomes ready. Test: real startup path with an audio provider stand-in; assert the command arrives.

### S15-LOGIC-38 — A provider that fails while starting is not retried and does not fail over

`backend/lifecycle.rs:1381-1398`, `retire_failed_backend_candidate`, enters supervision only for `PendingBackendPurpose::SupervisedRestart`. A `Startup` candidate that reports `init_failed` or `failed`, or whose first snapshot is invalid, is retired and the interface stays down for the session; the same error one second after readiness would get three restarts and failover.

**Confidence: confirmed code. [01 §5](../../../../../docs/spec/01-module-system.md) and the architecture overview say "an active backend that terminates enters bounded recovery", so this is a gap in the contract rather than a breach of it; decide it there.** Test: a startup candidate emits `init_failed`; assert the chosen behaviour.

### S15-LOGIC-39 — The session can lock with an empty user name

`session_lock/mod.rs:104-110`: `LockUser::current()` returns the default (empty `name`) when `getpwuid` returns null. `availability()` (`session_lock/pam.rs:128-132`) checks the library and the PAM service file only, and `submit` passes `self.user.name` to PAM (`mod.rs:309`). A session whose passwd lookup failed at shell start can be locked and cannot authenticate, against the module's own invariant ("the shell never locks a session it could not unlock", `mod.rs:8-9`).

**Confidence: medium: the code path is confirmed; a failing `getpwuid` was not produced and Linux-PAM's handling of an empty user was not checked. New.** Refuse to lock when the user name is empty, or resolve it at lock time.

### S15-LOGIC-40 — Package operations reset every module's lifecycle record

`discovery.rs:2087`: `self.modules = graph_module_instances(&graph, &HashMap::new());`. The empty `current` map discards each module's state, error count, last error, runtime health and quarantine flag. `discover_modules` is called by `apply_install_module` (`package.rs:173`), `apply_uninstall_module` and `PackageRuntimeRollback::restore` (reviewer cites `package.rs:229` and `profile.rs:695`; not re-read).

**Confidence: confirmed code; the effect on `mesh.packages` health output was not traced. New, low.** Pass `&self.modules`, as the profile commit path does.

### S15-LOGIC-41 — `module_config::atomic_write` omits the directory sync, and its rollback ignores revisions

`module_config.rs:321-329` writes a temporary file, `sync_all`s it and renames it; the parent directory is not synced, unlike the core helper (`crates/core/extension/module/src/package/profile.rs:1439-1443`, reviewer-cited). Provider-selection and module-enable writes to the root graph, and every `ModuleConfigRollback::restore`, use it. The reviewer also reports that the restore overwrites unconditionally, without the revision check the forward write uses.

**Confidence: confirmed for the missing directory sync; the restore path was not re-read. New, low.** Use the core atomic write and make the restore revision-aware.

### Unconfirmed reviewer findings

Not re-read by the coordinator; kept so the next pass can confirm or refute them.

- A durable settings commit started while a profile switch is preparing can complete after the switch commits and install the old profile's store and theme: only theme preparation carries a guard (`runtime/theme.rs:1039`), other writes use `preparation_guard: None` (`:502`), and `ControlPlaneSettingsCommitFinished` applies without a staleness check (`runtime/mod.rs:1415-1438`, re-read: no check there). Whether a write can start during preparation was not settled. Covered in substance by the open **X-LOGIC-02 / X-LOGIC-03** backlog line.
- A user-scope theme change under a profile that pins its theme writes the shared settings and then the profile (`runtime/theme.rs:211-226`, re-read: two sequential `save_if_revision` calls). A failed profile write leaves the shared file changed. Covered by the open **S15-LOGIC-001** backlog line.
- A replacement provider for a contract without required initial state republishes the old provider's last state under the new provider id (`backend/lifecycle.rs:600-646`).

## Existing backlog or audit overlap

Status of the November interim findings in this section, re-checked against the current source:

| ID | Status | Current code |
| --- | --- | --- |
| S15-LOGIC-21 IPC client records accumulate, no client bound | Fixed | `ipc.rs:108-113` reaps with `join_next`; accept is gated on `clients.len() < max_clients` (64). Idle clients still have no timeout, as the architecture overview states. |
| S15-LOGIC-22 Restart success erases supervision history | Fixed | `backend/lifecycle.rs:1053-1055` keeps the entry for `SupervisedRestart`. |
| S15-LOGIC-23 Failed supervised replacement ends recovery | Fixed | `backend/lifecycle.rs:1395-1397`. |
| S15-PERF-21 Bounded queue drains into an unbounded inbox | Fixed for backend traffic | `backend/ingress.rs:58-74` holds a permit per queued entry. IPC and watcher messages still use the unbounded sender (`ipc.rs:58`); each IPC command is answered `ok` on enqueue. |
| S15-PERF-22 Retired runtime and timer records accumulate | Fixed | `backend/lifecycle.rs:10-13`, called each turn. |
| S15-LOGIC-24 Bound-state publication discards hidden-component requests | Fixed | `runtime/service_state.rs:357-358` enqueues them. |
| Inactive theme CSS parsed during catalog rebuild | Still present | S15-PERF-24. |
| `prepare_control_plane_settings` re-registers graph schemas per request | Still present per reviewer (`runtime/theme.rs:444-447`); unmeasured, not re-read. |

Open backlog lines this section does not restate: `S15-LOGIC-001`, `X-LOGIC-02 / X-LOGIC-03`, `S15-PERF-001 / S15-PERF-002`, the revisioned activation coordinator, blocking graph reads and package/Git preparation on the shell thread (`S02-PERF-001/002/004`, Threading), the profile-switch commit cost, provider settings outside the active graph (`apply_provider_setting`), hot reload after a manifest gains an interface, the quarantined component that returns without surface styles, and the `MAX_LAYER_PIXELS` cap.

## Refuted suspicions

- A theme candidate that finishes after a newer request or a profile switch is discarded: `runtime/mod.rs:1344-1355` compares graph revision, activation generation, control-plane revision and profile id and re-checks the fingerprint.
- A full ingress cannot deadlock shutdown or lose a terminal result: `backend_ingress.close()` precedes the joins (`runtime/mod.rs:877`), and a stopped generation settles its in-flight calls as `stale_generation`.
- A stale restart timer cannot revive a replaced provider: `backend/supervision.rs:212-216` checks the restart generation, provider, identity and activation generation.
- A late PAM success after the 30 s timeout does not unlock: `poll` drops the receiver and `resolve` requires the `Authenticating` phase (`session_lock/mod.rs:331-353`). The secret is wiped on drop and never formatted.
- Profile ids cannot escape `config/profiles/`: `validate_profile_id` allows ASCII alphanumerics, `-` and `_`. Pointer and profile writes are atomic with a directory sync under the control-plane lock.
- A stale graph read is not activated after a concurrent commit: `finish_graph_candidate_load` checks the ticket, rerun flag and `graph_epoch`.
- Inotify overflow is not lost: an unmatched event yields `paths: None`, a broad reconcile (`file_watch.rs:246-250`).
- `<root>@<connector>` instances are retired when their output disappears (`output_placement.rs:337-345`).
- Disabled profiling does not allocate per frame: every `record_*` entry returns early (`runtime/profiling.rs:646-722`).
- `replay_hooks` and `component_integration` are `#[cfg(test)]` (`mod.rs:89-103`).
- Call routes do not leak on unmount or provider stop (`discovery.rs:2753-2755`, `backend/lifecycle.rs:761-785`); the one leak found is S15-LOGIC-30.
- `command_throttle` is bounded at 256 keys and pruned after 800 ms idle.

## Tests and benchmarks needed

Each finding names its regression. The ones that need a real path rather than an injected slot, because the existing tests bypass it with `replace_backend_runtime`: S15-LOGIC-26 (pending deadline), S15-LOGIC-37 (startup dispatch) and S15-LOGIC-38 (startup failure). S15-LOGIC-28 and S15-LOGIC-29 need shell-level fixtures that assert the process survives. Measurements: S15-PERF-23 (stall on a second switch) and S15-PERF-24 (`prepare_theme_state_for_graph` on the shipped graph), both release builds, ranges over repeated runs.

## File coverage

Production sources read in full by a reviewer (45 files): `lib.rs`, `Cargo.toml`, `backend/{mod,candidates,lifecycle,spawn,supervision,ingress}.rs`, `runtime/{mod,request,wayland,hover_bridge,service_state,theme,debug,reload}.rs`, `runtime/render/{mod,child,popup,backdrop,appearance_fade}.rs`, `core_provider.rs`, `diagnostics_service.rs`, `discovery.rs`, `file_watch.rs`, `ipc.rs`, `mod.rs`, `module_config.rs`, `output_placement.rs`, `package.rs`, `profile.rs`, `replay_hooks.rs`, `resource_explanation.rs`, `service.rs`, `session_lock/{mod,pam,integration}.rs`, `signals.rs`, `sounds.rs`, `surface_geometry.rs`, `surface_layout.rs`, `timeline.rs`, `types.rs`, `harness/mod.rs`, `component_integration/mod.rs`. The coordinator read `ipc.rs` and `session_lock/{mod,pam,integration}.rs` in full and the cited ranges of the others.

Partial: `runtime/profiling.rs` (lines 1-765 of 902; production code complete).

Unread (44 Rust files and the harness prelude): `tests/*`, `harness/{component,luau,measure,pixels,profiles,query,stand_ins}.rs`, `harness/prelude.luau`, `component_integration/{appearance,glass,live_replay,service,surface_size}.rs`, `component_integration/live_replay/{load,popup_validation}.rs`, `runtime/render/{tests,performance_tests}.rs`, `runtime/render/backdrop/scan_tests.rs`, `session_lock/tests.rs`.

Configuration: all 49 `config/profiles/*.json` parse and name installed modules (checked by script, not read individually); `config/module.json`, `config/active-profile` and the seven `config/modules/**/package.json` were read; `config/settings.json` and `config/performance-baseline.tsv` were not reviewed here (the baseline is covered in section 16).
