# Section 11 — Luau runtime and sandbox

## Scope and coverage

Completion pass of 2026-12-24 against commit `5d79522da`, replacing the November interim text (kept in git at `9077d2320`). Read-only: no builds, tests or source changes. The section now holds 114 files (93 in the November inventory plus 21 added since: `computed.rs`, `javascript.rs`, `clock.rs`, `child_spawn.rs`, their tests, and thirteen new providers).

This pass did three things. It re-checked every November finding against the current source and the November and December logs. It read the runtime files added since November. One reviewer read all 31 shipped providers in full; each of its findings listed below was re-read in the source by the lead before being kept. A second and third reviewer (script contexts, backend supervisor) were cut off by a usage limit and returned nothing, so `backend/src/lib.rs`, `backend/runtime.rs` and the context internals other than the new files were sampled, not reread. The section is complete for providers and for the new runtime files; the backend supervisor still lacks a full three-layer read. See File coverage.

Second pass, 2026-12-24, against `6d8a638ce` (lane audit-d, one reviewer, source only). It read the backend supervisor in full for production code: `backend/src/lib.rs` 1–1815 and `scripting/src/backend/runtime.rs` 1–2891, with `backend/task_io.rs`, the coroutine driver in `context/runtime/tasks.rs` and the storage write path where the traces led. Findings: S11-LOGIC-37 to -39 and S11-PERF-28. S11-LOGIC-30, -31, -32, -34 and -36 and S11-PERF-26 and -27 were fixed on `main` after the first pass (2026-12-24 log, "Provider fixes from audit section 11"); only the SSID escape was seen here (`networkmanager-network/src/main.luau:48–60`). The supervisor's tests (`backend/src/lib.rs` 1816–4299) were not read.

## Process tree

Graph-authorised manifests and capability grants select a runtime policy and resource budget. A frontend script gets a private `_ENV` on the thread's shared Luau realm (or a bounded QuickJS runtime bridged through that `_ENV`); a backend provider gets its own VM. `start(self)`, registered commands, polls, tasks and streams call capability-gated host APIs. Provider state converts to JSON (`backend/runtime.rs:1445`), passes budget and contract validation, and is published through the bridge. Three consecutive failures in one callback stage end the provider (`backend/src/lib.rs:16`, `:1697`), which enters the shell's bounded recovery. Teardown clears the context's `_ENV`, effects, computeds and tasks (`context/runtime/context.rs:647`) and flushes storage on drop.

Provider Luau owns domain interpretation; core owns authorisation, budgets, transport and cleanup. A shared VM is permitted by [00 §7](../../../../../docs/spec/00-philosophy.md#7-runtime-and-language-direction) and is not treated as a finding.

## Performance findings

### S11-PERF-24 — Dropped registry keys pin retired script values in the shared realm

`mlua` 0.11.6 does not free a registry slot when a `RegistryKey` is dropped: `Drop` only pushes the id onto an unref list (`mlua-0.11.6/src/types/registry_key.rs:50–60`), and the value stays in the Lua registry until a later `create_registry_value` pops and overwrites that slot (`src/state.rs:1923–1928`) or `expire_registry_values()` runs. No production code calls `expire_registry_values` or `remove_registry_value` (repository-wide search: no hits under `crates/`).

Registry keys hold effect callbacks and cleanups (`context/runtime/effects.rs:73`, `:441`), computed callbacks and computed values (`computed.rs:280`, `:656`) and task callbacks and threads (`tasks.rs:317`, `:330`, `:468`, `:555`). `uninit` drops them all (`context.rs:647–665`) and empties the `_ENV` table, but the closures, their upvalues (a script's `local` tables) and the last value of each computed stay reachable from the registry. The unref list is a stack, so slots freed first are reused last: after a profile switch that retires more keys than the next profile creates, the oldest slots are not reused by steady-state churn.

**Confidence: confirmed mechanism; retained bytes unmeasured.** It is bounded (no growth per trip beyond the high-water mark), which matches the shape, though not provably the cause, of the backlog's "live heap grows only ~21 MB once" profile-round-trip item. Call `expire_registry_values()` after a context or surface VM is torn down, before the reclaim pass. Measure with `live_profile_switch_memory`: Luau heap after `gc_collect` for Desk → Glass → Desk, with and without the call. New.

### S11-PERF-25 — `hyprland-apps` republishes the whole installed catalogue on every window event and never re-indexes

`on_stream_line` calls `refresh()` for each `openwindow`, `closewindow`, `activewindowv2` and `movewindowv2` line (`modules/backend/hyprland-apps/src/main.luau:340–351`), with no batching. Each refresh makes two socket requests and rebuilds `state.installed` with running and focus flags folded into every row (`:215–234`), so the full array is re-serialised and delivered on every focus change. `index_installed()` runs only in `start` (`:337`) and a miss is cached as `entries[id] = false` (`:122`), so an application installed during the session never appears. `windowtitlev2 = false` in the event table (`:343`) is a dead entry.

**Confidence: confirmed repeated work; unmeasured.** Keep `installed` static and publish running state in `apps` only, or coalesce with `on_stream_batch` and a short delay as `hyprland-display` does; re-index on a directory watch or a `refresh` method. Workload: 150 desktop entries and 20 `activewindowv2` lines in one batch; count snapshots and bytes, then add a `.desktop` file and assert it appears. New.

### S11-PERF-26 — `wallpaper-directory` publishes the full list once per preview and re-shells every image after a restart

`publish(index, path)` clones `state.wallpapers` and replaces `state` for every thumbnail and again for every panorama (`modules/backend/wallpaper-directory/src/main.luau:119–153`): N images give up to 2N snapshots of N entries. The `previews` map is memory-only, so each provider restart runs 2N `sh` processes (each with `sha256sum`, `cut`, and `cat` for thumbnails) even when the disk cache already holds every preview.

The same provider resolves the repository root from `$MESH_MODULE_GRAPH_PATH` or `$PWD`, injects `modules/themes/prism/ribbon.jpg` and names it with the fixed English string `"Prism Ribbon"` (`:6–14`, `:71`). That is one theme's asset and a display label inside a generic domain provider, against [00 §5](../../../../../docs/spec/00-philosophy.md#5-explicit-contracts-and-permissions).

**Confidence: confirmed; unmeasured.** Publish per pass or per k items, resolve all cache keys in one process, and move the bundled wallpaper to a theme or composition contribution. Workload: 200 images with a warm disk cache; count exec calls and snapshots after a restart. New (the December log covers revision keys and retry only).

### S11-PERF-27 — `bluetoothctl-bluetooth` spawns one process per device on every refresh

`refresh()` runs `bluetoothctl show`, two `devices` listings and one `bluetoothctl info` per paired device and per nearby device up to 25 (`modules/backend/bluetoothctl-bluetooth/src/main.luau:66–104`). BlueZ signals mark the state dirty and the next 2 s poll refreshes (`:142–148`), so a 12 s scan with RSSI updates runs up to 28+ processes every 2 s. The file header acknowledges the cost. One `GetManagedObjects` call through `mesh.dbus_call` would return the same properties.

**Confidence: confirmed; unmeasured.** Workload: scan with 0/5/25 nearby devices; count spawns and refresh wall time. New.

### S11-PERF-28 — Every command batch is cloned before coalescing

`run_backend_service` clones the whole batch, payloads included, to find superseded calls afterwards (`backend/src/lib.rs:1093`), also for the usual batch of one, where `coalesce_command_batch` returns at once (`:260–262`). `coalescing_key` runs twice per command, and each run formats a string and takes the global call-control mutex (`:242–247`, `:264–277`).

**Confidence: confirmed; unmeasured and small.** Skip the clone for one command and keep `(call_id, command)` pairs instead of whole commands. Workload: 1,000 single `set_volume` calls with a 4 KiB payload; allocations per call. New.

### Smaller confirmed costs

- Every backend storage write or delete serialises the whole storage snapshot to compute its charge (`storage.rs:974–976`, `:993–996`); writing k keys costs k full serialisations. Overlaps the backlog's storage-clone item.
- A top-level `computed` recompute moves every table global out of `_ENV` and back (`computed.rs:680–711`), so each stale computed read outside an effect scans the environment twice. Unmeasured; no workload shows it matters yet.
- Each Hyprland provider spawns two `sh` processes at start only to read `$HYPRLAND_INSTANCE_SIGNATURE` and `$XDG_RUNTIME_DIR` (see S11-DEAD-21).

## Dead code and redundancy

- **S11-DEAD-21 — Six Hyprland providers carry their own session, socket and `eval` helpers.** `shell_value` plus the two `printf` probes appear in `hyprland-wm`, `hyprland-apps`, `hyprland-display`, `hyprland-input` and `hyprland-surface-geometry`; `hyprland-config` has `DETECT`. `eval_ok` is identical in `hyprland-display:84–94` and `hyprland-input:113–123`. The copies have drifted (reported by the provider reviewer, not each re-read: `hyprland-apps` and `hyprland-surface-geometry` lack the `/tmp/hypr` fallback; only `hyprland-surface-geometry` reconnects a closed event stream). No host API reads an environment variable. A capability-gated read of a short allowlist of session variables, or a host-resolved compositor socket directory, removes the probes; shared Luau helpers wait on the backlog's `require` item. Confirmed duplication.
- **S11-DEAD-22 — Stale module documentation.** The doc comment in `scripting/src/lib.rs:3–18` says reactive state is tracked through `mesh.state.set` and services through `mesh.service.bind` / `mesh.service.on`. Neither `mesh.state.set` nor `mesh.service.bind` is registered anywhere in the crate. It is also placed after `pub mod clock;`, so it documents the `context` module, not the crate. Confirmed.
- `pipewire-audio` and `pulseaudio-audio` duplicate `refresh_state`, sound-path resolution and the emit helpers; `sysfs-hardware`, `device-info` and `proc-system` each parse `/proc` files separately, two of them by spawning `cat` where `mesh.read_file` exists. Reported by the provider reviewer; not re-read line by line.

## Logic and core mechanics

### S11-LOGIC-30 — One non-UTF-8 SSID in range stops the network providers

`ssid_text` returns the raw `Ssid` bytes as a Lua string (`modules/backend/networkmanager-network/src/main.luau:49–54`); `nmcli-network-details` reads the same property (`:162`). State conversion uses `from_value::<JsonValue>` (`backend/runtime.rs:1445–1451`). `mlua` hands a non-UTF-8 string to `visit_bytes` (`mlua-0.11.6/src/serde/de.rs:184–187`), which `serde_json::Value` rejects, so the whole snapshot fails with `SnapshotFailed`. Three consecutive failures in a stage end the provider (`backend/src/lib.rs:16`, `:1697–1707`).

SSIDs are arbitrary 0–32 bytes; a Latin-1 or Shift-JIS name on a neighbour's access point is enough. `mesh.network` then fails on every refresh and enters recovery, taking Wi-Fi status with it. This is the mechanism of the fixed tray finding (S11-LOGIC-28) with a different source.

**Confidence: confirmed by source; not reproduced.** Validate with `utf8.len`, substitute invalid bytes for display and keep a hex identity for `id`. Regress with access points whose `Ssid` is `{0xFF,0xFE}` and `{0xC3}`: a snapshot publishes and the other networks survive. A core-side alternative is to convert invalid strings lossily and report one diagnostic, so no provider can lose its whole state to one field. New.

### S11-LOGIC-35 — Wi-Fi and hotspot passphrases are passed on the command line

`nmcli-network-details` runs `nmcli device wifi connect <ssid> password <password>` and `nmcli device wifi hotspot … password <password>` (`modules/backend/nmcli-network-details/src/main.luau:411`, `:460`). Arguments are readable by every local user in `/proc/<pid>/cmdline` while the process runs. `mesh.exec` gives the child a null stdin (`backend/exec.rs:527`), so a provider cannot use `nmcli --ask` or a stdin secret.

**Confidence: confirmed.** Add an optional stdin payload to `mesh.exec` (bounded, capability unchanged) and pass the secret that way, or create the connection over NetworkManager's D-Bus API with `mesh.dbus_call`. Test that the passphrase is absent from the spawned argv. New.

### S11-LOGIC-31 — `hyprland-display` rewrites colour management on every monitor change

`monitor_code` always emits `cm = "hdr"` or `cm = "auto"` (`modules/backend/hyprland-display/src/main.luau:327–332`), and `hdr` is derived as `preset == "hdr" or preset == "hdredid"` (`:136`). Every command that touches a monitor (scale, mode, position, transform, enable, apply, and the start-up restore) therefore turns `hdredid` into `hdr` and `wide`, `srgb`, `dcip3` and the rest into `auto`.

**Confidence: confirmed for `cm`.** Whether Hyprland also resets bit depth, VRR and mirroring for fields a rule omits was not checked; the file's own comment at `:325–326` says an omitted transform resets. Carry the reported preset (and the other reported fields) through the rule. Regress with a monitors fixture holding `colorManagementPreset: "hdredid"` and assert the rule emitted by `set_scale`. Belongs with the backlog's live-Hyprland display verification. New.

### S11-LOGIC-32 — Helpers started through `sh -c "exec …"` respawn forever when the binary is missing

`mesh.exec_stream` returns `false` only when the spawn itself fails (`backend/runtime.rs:1820–1829`). `hypridle-idle` and `cava-visualizer` start their helper as `sh -c "exec hypridle …"` (`hypridle-idle/src/main.luau:26`, `:102`; `cava-visualizer/src/main.luau:35`), so `sh` always starts and exits 127. For hypridle with "managed" on, `on_poll` sets `running = true`, the exit handler sets it `false` and a 5 s poll (`:130–134`) repeats the config write and launch indefinitely: two processes and two state publications every 5 s. `state.available` is the constant `true` (`:12`), so Settings cannot say hypridle is absent.

**Confidence: confirmed by source.** Probe once with `mesh.service.can_exec`, publish `available = false` and back off. Test with an empty `PATH`: count spawns and snapshots over 60 s. New.

### S11-LOGIC-33 — `modern-insights` runs its collector by a path relative to the shell's working directory

`mesh.exec_stream("python3", { "-I", "-u", "modules/backend/modern-insights/src/collect.py", … })` (`modules/backend/modern-insights/src/main.luau:7`). Neither `exec.rs` nor `exec_stream.rs` sets a working directory (only `launch_app.rs:264` does), so the path resolves against wherever `mesh-shell` was started. Started from `$HOME`, python fails to open the file and the provider relaunches every 30 s while enabled. The `exec` grant also names a relative file, so it authorises whatever sits at that path under the current directory.

**Confidence: confirmed by source; default off.** Resolve module-relative script paths in the host, or run a provider's children from its module root. New.

### S11-LOGIC-34 — `mesh.audio.percent` can exceed its declared 0–100 range

`volume_up` runs `wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%+` with no limit (`modules/backend/pipewire-audio/src/main.luau:347`), and the read side publishes `math.floor(level * 100 + 0.5)` unclamped (`:148–151`). The contract declares `minimum: 0, maximum: 100` (`modules/interfaces/audio/module.json:19–24`). Volume-up at 100 %, or any other client boosting the sink, publishes 105 and above. `pulseaudio-audio` has the same shape per the provider reviewer.

**Confidence: confirmed on the provider side.** Whether state validation rejects the out-of-range snapshot (leaving the volume stale) or passes it was not traced. Pass `-l 1.0`, and either clamp the read or widen the contract as `audio-devices` does. New.

### S11-LOGIC-36 — A failed Bluetooth scan start reports success and sticks at "scanning"

`on_command_scan` assigns `scan_stream = mesh.exec_stream(…)` without `or nil` (`modules/backend/bluetoothctl-bluetooth/src/main.luau:174`). A failed spawn returns `false`, so `scan_stream ~= nil` is true: the command returns `{ ok = true }`, `scanning` publishes `true`, no close event ever clears it, and later scans return early at `:171`. The same file writes `or nil` for its monitor stream (`:113`).

**Confidence: confirmed by source.** One-word fix; regress with a denied or missing `bluetoothctl`. New.

### S11-LOGIC-37 — A state snapshot that fails after a suspended callback is reported as a task error, not as that callback's failure

Every handler runs as a coroutine (`backend/runtime.rs:866–879`), and `mesh.exec`, `mesh.dbus_call`, `mesh.http_request`, `mesh.socket_request` and `mesh.read_file` (outside `/proc` and `/sys`) yield inside one (`backend/task_io.rs:234–253`). When a handler never yields, its caller takes the snapshot and a failed snapshot is that callback's failure: `run_poll` returns `Err` and the poll streak advances (`runtime.rs:1242–1243`, `backend/src/lib.rs:1038–1041`); a command reports `failed` (`runtime.rs:1385–1394`). When a handler yielded, it settles in `run_due_tasks`, which records the callback as succeeded and pushes the snapshot error to `run.errors` (`runtime.rs:967–969`, `:973–983`, `:995–1003`). The supervisor sends those as `CallbackFailed { stage: "task", count: 1 }`, resets the poll streak (`lib.rs:928–939`), and sends a suspended command `completed` with the handler's own `{ ok = true }` (`lib.rs:951–961`).

So whether three bad snapshots stop a provider depends on whether its handler happened to await, and most shipped polls and commands do. For them a state that cannot convert (a string that is not UTF-8) or that `BackendState::new` rejects never reaches `MAX_CONSECUTIVE_CALLBACK_FAILURES`. The provider keeps running with its last good state published, the shell logs a warning and records a lifecycle error on every poll, the module stays `degraded`, and commands answer success while their effect never reaches consumers. The consequence the first pass gave for S11-LOGIC-30 (recovery after three failures) holds only for a handler that does not yield.

**Confidence: confirmed by source; not executed.** Attribute the snapshot result to the settled callback: push it into `run.polls` or `run.streams`, and make a command's outcome `failed`. Test: two fixture providers that set `state` to `"\xff"`, one of them after `mesh.read_file` of a regular file; both must emit `callback_failed` with stage `poll` and counts 1, 2, 3, then `failed`. A command that awaits and then sets that state must not return `completed`. New.

### S11-LOGIC-38 — `@mesh/local-tasks` cuts titles at a byte count; one cut inside a character stops the task list for the session

`clean_title` returns `string.sub(title, 1, 300)` (`modules/backend/local-tasks/src/main.luau:11–16`). Neither the contract (`modules/interfaces/tasks/module.json:26–29`) nor the model library (`modules/frontend/tasks/lib/model.luau:62–65`) limits the length. A title over 300 bytes whose 300th byte lies inside a multi-byte character (an accented letter, an emoji) becomes a string that is not UTF-8. `publish` assigns it to `state` and to `self.storage.tasks` (`:26–30`). The storage write is dropped with a diagnostic and no Lua error (`scripting/src/storage.rs:1016–1020`), the handler returns `{ ok = true }`, and the snapshot fails, so the call reports `failed` (`backend/runtime.rs:1455–1461`, `:1385–1394`). The `state` global keeps the bad row. Every later command clones `state.tasks`, so its storage write is dropped and its snapshot fails as well: the list on screen never changes again, nothing is saved, and the bad row cannot be removed because it was never published. A provider restart recovers the last list saved before the bad title.

**Confidence: confirmed by source; not executed.** Cut on a character boundary, as `wl-clipboard-history` does (`modules/backend/wl-clipboard-history/src/main.luau:35–42`), and build the new list before assigning `state`. Core side: a storage write of a value that cannot convert should raise, and backend storage diagnostics should be reported. `drain_storage_diagnostics` (`backend/runtime.rs:1482–1484`) has no caller outside tests, so these reasons, corruption found at open and failed persistence are never surfaced. Test: add a title of 299 ASCII bytes followed by `é`; a later toggle must still publish. New (the provider was added on 2026-12-24).

### S11-LOGIC-39 — Provider storage reaches disk only when the provider stops

`ScopedStorage::try_set` and `remove` only mark the document dirty (`scripting/src/storage.rs:310–344`). For a backend context `flush_storage` is called from `call_stop_async` and `Drop` and nowhere else (`backend/runtime.rs:676`, `:2658`; the call at `:655` is `cfg(test)`). The supervisor never flushes after a command, poll or stream callback; `backend/src/lib.rs` makes no storage call. A provider therefore holds every `self.storage` write in memory from its start until it stops or restarts. A shell that is killed, aborts, is OOM-killed or loses power loses all of it: the to-do list of `@mesh/local-tasks`, which now also backs Paper's agenda, and whatever else providers keep there. The backlog has this defect for frontend `self.storage` (flushed only on unmount); the backend half is not listed.

**Confidence: confirmed by repository-wide search for `flush_storage`, `flush_if_dirty` and `persist`; not executed.** Flush a dirty document when the callback that dirtied it settles, or on a short debounce in the supervisor loop; `persist` is already an atomic replace. Test: write `self.storage.x` in a command, then read the storage file while the provider is still running. New.

### Supervisor leads, not confirmed

- The shell registers each call with a 100 ms window (`shell/src/shell/runtime/request.rs:25`, `:2818–2823`) that the supervisor checks only before the handler starts (`backend/src/lib.rs:187–201`, `:1193`). One callback may use 50 ms of CPU (`runtime/sandbox/src/lib.rs:169`) and a batch runs up to 64 commands in turn, so under load a queued user action can settle `timed_out` without running. No such result was observed; measure command queue latency under a busy provider before changing it.
- `BackendLifecycleGuard::send_terminal` on a full bounded queue hands the `Stopped` record to a spawned task, and drops it when no Tokio runtime is current (`backend/src/lib.rs:372–387`, `:754–769`). It is reached only if the future is dropped off the runtime with a full queue; that was not seen to happen.

### Smaller confirmed items

- `hypridle-idle` and `cava-visualizer` write their config to `${XDG_RUNTIME_DIR:-/tmp}/mesh-*.conf` with a plain redirect (`hypridle-idle/src/main.luau:25`). With the variable unset this is a predictable, symlink-following path in a shared directory.
- QuickJS components never run pending jobs: nothing calls `execute_pending_job` (`context/runtime/javascript.rs`, whole crate searched). An entry that *returns* a Promise fails as the spec says, but a `.then` callback scheduled inside a synchronous entry silently never runs. Report it once per component, or state it in [03](../../../../../docs/spec/03-components.md).
- A repeating `mesh.every` timer stops for good after one throwing tick: the bridge reschedules only after `invoke` returns (`javascript.rs:197–204`).
- Preloaded backend storage is not charged until the first write (`backend/runtime.rs:2575` starts at 0). The first write then charges the full size. Carried from November as an accounting gap, not a bypass.

### Leads from the provider reviewer, not independently re-read

Kept as unconfirmed: `nmcli-network-details` sets `available = true` even when every `nmcli` call failed and compares an SSID with a connection name for `saved`; `networkmanager-network` treats `Strength` as a state change (a full re-read per signal); `hyprland-config` commits `bound_keys` and `last_written` to storage when `hyprctl eval` failed, so a transient failure is not retried; `hyprland-display` `set_mode` can raise on `1.2.3` instead of returning `{ ok = false }`; `hyprland-keybinds` reads `$HOME/.config/hypr` while `hyprland-config` honours `XDG_CONFIG_HOME`; `hyprland-apps` resolves icons with a hard-coded theme order; `modern-insights`' `python3` grant reaches the network and reads `~/.claude/projects` outside the capability model (default off).

## Status of the November findings

| ID | Finding | Status at `5d79522da` |
| --- | --- | --- |
| S11-LOGIC-21 | Storage delete kept its aggregate charge | Fixed: deletion recharges and restores on failure (`storage.rs:971–985`; 2026-11-07 log) |
| S11-LOGIC-22 | Wallpaper previews ignored file changes, kept failures | Fixed: revision-keyed, failed runs retry, removed paths pruned (`wallpaper-directory/src/main.luau:97–108`, `:129`, `:144`) |
| S11-LOGIC-23 | Duplicate SSID lost the connected network | Fixed (`networkmanager-network/src/main.luau:75–78`) |
| S11-LOGIC-24 | UPower battery signals ignored | Fixed (`upower-power/src/main.luau:160–171`, `:190`) |
| S11-LOGIC-25 | Unix socket connect outside the timeout | Fixed: `connect_unix` with a deadline (`host_sources.rs:317`; 2026-11-14 log) |
| S11-LOGIC-26 | Nested `.state` skipped the feature gate | Fixed per 2026-11-07 log; not re-read |
| S11-LOGIC-27 | Equal payload did not advance the generation guard | Fixed per 2026-11-07 log; not re-read |
| S11-LOGIC-28 | Tray text truncated mid-character | Fixed (`status-notifier-tray/src/main.luau:87`) |
| S11-LOGIC-29 | Stream ran before admission and `Started` | Fixed per 2026-11-13 log; not re-read |
| S11-PERF-21 | `device-info` re-probed static facts | Fixed: full probe every 20 polls (`device-info/src/main.luau:179–199`); each poll still spawns `cat /proc/uptime` |
| S11-PERF-22 | Thread, runtime and connection per D-Bus call | Fixed: one worker and a cached connection per bus (`dbus_call.rs:274–301`, `:373–425`) |
| S11-PERF-23 | Service-call results kept for the context lifetime | Fixed per 2026-11-14 log; not re-read |

## Existing backlog or audit overlap

- Host-boundary JSON conversion and shared-realm measurements: backlog `S11-PERF-001/002/003`.
- Per-frame whole-array republish in `cava-visualizer`, and windowed keyed collections: backlog "Native providers and bulk data channels".
- `wf-recorder`'s `pgrep` poll: already in the backlog.
- Profile round-trip memory: backlog Performance; S11-PERF-24 is a candidate contributor, not a diagnosis.
- Live-Hyprland verification of `mesh.display` and `@mesh/hyprland-config`: backlog; S11-LOGIC-31 should be checked in the same session.

- Frontend `self.storage` flushing only on unmount: backlog. S11-LOGIC-39 is the backend counterpart and is not listed there.

## Refuted suspicions

- Shell injection through providers: `mesh.exec` takes an argv array, every `sh -c` script is a constant, and values arrive as positionals (`hypridle-idle:25`, `wallpaper-directory:81`, `hyprland-input:169`). Text embedded in `hyprctl eval` is formatted from clamped numbers and booleans in the files re-read (`hyprland-input:139–160`).
- Locale-dependent parsing: children run with `LC_ALL=C.UTF-8` (`backend/exec.rs:27`, per the provider reviewer).
- Luau injection through `mesh.use` specs: the bridge formats specs with Rust `{:?}`, control characters are rejected, and Luau accepts the escapes that formatter emits (`javascript.rs:303–306`, `:342–351`).
- JS components reaching unimported services by writing to the outbox directly: the bridge resolves `services[item.service]`, which holds only `require`d, capability-checked proxies (`javascript.rs:186–195`).
- `task.delay` units in the JS bridge: both sides use milliseconds (`tasks.rs:243–264`).
- A computed left half-tracked after an error: tracking state is restored on every path before the result is examined (`computed.rs:591–611`).
- Children outliving a killed shell: one long-lived spawner thread arms `PR_SET_PDEATHSIG` (`child_spawn.rs`); descendants of the child are not bound, as documented.
- Hypridle config write racing a settings command: the launch is skipped unless the written config is still current (`hypridle-idle:96–99`).
- Top-level side effects outside `start(self)`: none in the 31 providers.

- A suspended callback cannot hang a provider on a host operation: `mesh.exec`, `mesh.dbus_call` and `mesh.socket_request` carry the 5 s child-process timeout (`backend/runtime.rs:2084`, `:2115`, `:2269`; `backend/exec.rs:441`), and a host worker gives back its slot in the global 64-operation count on every path (`backend/task_io.rs:64–100`). `mesh.http_request` was not checked.
- The supervisor loop has no idle spin: a settings or demand change is consumed by `changed()`, the poll arm is off without a poll handler, consumers or an interval (`backend/src/lib.rs:1023–1024`), `wait_for_event` returns only with a queued record (`backend/exec_stream.rs:202–210`), and `task_ready` sleeps to the next task deadline.
- Call-control entries do not leak on the paths read: every terminal result calls `finish_call`, a failed send finishes at once (`shell/src/shell/runtime/request.rs:2840–2842`), and the shell settles the calls of a stopped generation (`shell/src/shell/backend/lifecycle.rs:765–790`).
- `BusTarget::named(..).expect(..)` follows a check that rejects every bus but `system` and `session` (`backend/runtime.rs:2043–2048`, `:2079–2082`).
- State and events queued by a callback that is then cancelled are released from the budget (`backend/runtime.rs:784–814`, `:834–846`).

## Tests and benchmarks needed

- S11-LOGIC-30: provider fixture with invalid-UTF-8 `Ssid` bytes; a snapshot still publishes.
- S11-LOGIC-35: assert the spawned argv never contains the passphrase.
- S11-LOGIC-31: monitors fixture with `hdredid`; assert the rule emitted by `set_scale`.
- S11-LOGIC-32, -36: runtime fixture with an empty `PATH`; count spawns, snapshots and the `scanning` flag over 60 s.
- S11-PERF-24: `live_profile_switch_memory`, Luau heap after a full collection with and without `expire_registry_values()`.
- S11-PERF-25, -26: snapshot and exec counts for 150 apps × 20 events, and 200 wallpapers with a warm cache.

- S11-LOGIC-37: paired fixture providers, with and without an await before a bad `state`.
- S11-LOGIC-38: a task title of 299 ASCII bytes plus `é`; a later toggle still publishes.
- S11-LOGIC-39: the storage file's content while the provider runs.
- S11-PERF-28: allocations per single-command batch.

## File coverage

Counts are of the 114 current files; "full" means every line was read in this pass or by the provider reviewer.

| Area | Files | This pass |
| --- | ---: | --- |
| `modules/backend/*/src/main.luau`, `modern-insights/src/collect.py` | 32 | Full (provider reviewer). Lead re-read in full: `hypridle-idle`, `hyprland-input`, `bluetoothctl-bluetooth`, `wallpaper-directory`; partial: `device-info`, `nmcli-network-details`, `networkmanager-network`, `hyprland-display`, `hyprland-apps`, `pipewire-audio`, `modern-insights`, `hyprland-config`, `upower-power`, `status-notifier-tray` |
| `context/runtime/javascript.rs`, `computed.rs`, `backend/child_spawn.rs` | 3 | Full (lead) |
| `backend/dbus_call.rs` | 1 | Lines 225–460 |
| `storage.rs`, `context/runtime/context.rs`, `context/runtime/tasks.rs`, `backend/host_sources.rs`, `lib.rs` | 5 | Targeted ranges only (the lines cited above); the second pass added `storage.rs` 310–344, 400–416 and 960–1030 and `tasks.rs` 295–342 |
| `backend/runtime.rs` | 1 | Full, second pass (1–2891) |
| `backend/src/lib.rs` | 1 | Production code full, second pass (1–1815); tests 1816–4299 not read |
| `clock.rs`, `context/tests/computed.rs`, `context/tests/javascript.rs`, `backend/hyprland_config_tests.rs` | 4 | Not read |
| Remaining 67 files of the November inventory | 67 | Not reread at this revision; November coverage (83 full / 10 partial) stands as historical evidence |

The second pass also read `backend/task_io.rs` 1–253 and `backend/exec_stream.rs` 200–250, which stay counted in the 67.

Coverage rows for `00-coverage.md`: section 11 is 114 assigned; 38 full and 19 partial at `6d8a638ce` (`backend/runtime.rs` and, for production code, `backend/src/lib.rs` moved from partial to full); 57 carried from the November reads. Three layers are complete for providers, the new context files and the backend supervisor. The supervisor's tests and the context internals other than the new files still rest on the November reads.
