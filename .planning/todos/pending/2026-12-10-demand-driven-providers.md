# Demand-driven backend providers

Backlog item: providers run, poll and spawn helpers while no visible consumer
reads them. This note is the design; nothing here is implemented.

## Today

- `spawn_backend_modules` (`shell/runtime/mod.rs` → `backend/spawn.rs`) starts
  one provider per interface with an active provider at startup.
  `backend_launch_candidates_from_graph_with_capabilities`
  (`backend/candidates.rs`) never consults consumers.
- The provider loop is `run_backend_service` (`runtime/backend/src/lib.rs`): a
  `select!` over settings changes, tasks, streams, the poll tick and commands.
- The frontend proxy records every state-field read in
  `tracked_service_fields` and counts event subscriptions
  (`scripting/src/context/proxy.rs`). Components fold these into
  `ServiceObservationSummary`; the shell indexes them in
  `ServiceDeliveryIndex` (`runtime/service_state.rs`).
- Hidden surfaces still receive every update and run deferred effects
  (`settle_effects_offscreen`), so they can show themselves.

## What is missing

- Tracked reads never decay (cleared only on reload) and the idle prewarm of
  hidden surfaces populates them, so "has a tracked field" is true for almost
  every declared service.
- Read origin is not recorded: a visible template read cannot be told from a
  hidden effect read, which is a legitimate background consumer (OSD,
  notification popup).
- Nothing aggregates demand per interface or recomputes it on show and hide.
- Rust consumers (`surface_geometry.rs`, `sounds.rs`), IPC and the debug
  inspector use services without appearing as consumers.
- `mesh.service` has no channel that tells a provider about its consumers.

## Stage 0: per-interface demand in core

1. Record template-evaluation reads in a separate foreground set; effects,
   tasks and top-level reads stay background. Add `foreground_services` and
   `background_services` to `ServiceObservationSummary` and fold them into its
   token.
2. Add `ServiceDemand` next to `ServiceDeliveryIndex`. An interface has demand
   when a visible surface (including visible child popups) has a foreground
   read; or any non-quarantined component has a background read or event
   subscription; or a component has no summary (conservative fallback); or a
   core pin applies; or a short pulse from an IPC, automation or debug read is
   active.
3. Recompute in `rebuild_service_delivery_index_if_needed`,
   `set_surface_visibility_now` and profile commit. Rising edges apply at once;
   falling edges wait a grace period (about 10 s) as an event-loop deadline.
4. Expose the holders per interface in the debug snapshot, so authors can find
   a hidden effect that reads everything and defeats gating.

## Stage 1: deliver demand to a warm provider (recommended)

- Add a `demand` watch channel to `BackendRuntimeSlot` beside `settings_tx` and
  thread it into `run_backend_service`.
- In the loop: gate the poll tick on demand for providers that opted in; on a
  rising edge request a refresh and call the optional `on_demand(self, true)`;
  on a falling edge call `on_demand(self, false)` so the provider can close
  streams and stop helpers.
- Add `mesh.service.has_consumers()`.
- Opt in through `mesh.provides[].demand: "consumers"` in `module.json`; update
  the LSP manifest schema and spec 01 §3.1/§8.
- Hook failures go through `CallbackFailed`, not the three-strike poll path.
- Commands, optimistic `stateBinding`, supervision, quarantine and capability
  checks are untouched. State is stale until the first refresh after reopening
  (one poll on a warm VM); the frontend shows the last snapshot meanwhile.

Providers to migrate first, by idle behaviour in the Glass profile:
`nmcli-network-details`, `wpctl-audio-devices`, `hyprland-display`,
`hyprland-input`, `bluetoothctl-bluetooth`, `power-profiles-daemon`,
`timedatectl-time`, `sysfs-hardware`, `device-info` (Settings-only),
`wallpaper-directory`, `hyprland-keybinds`, `proc-system`, `cava-visualizer`.
Keep always-on: notification and tray servers, `hypridle-idle`, the Hyprland
window/app/geometry providers, audio, network and power status, weather,
`systemd-session`, `pipewire-sounds`.

## Stage 2: lazy start and stop (only if the VM memory is worth it)

Core parks on-demand candidates and starts them on first demand, stopping
after the grace period. It saves about 1.1 MiB per parked VM (13–14 in Glass)
and needs: a `BackendRuntimeStatus::Idle` that keeps the last snapshot and
health; stops that wait for in-flight calls and pending bound state; method
calls that start a parked provider and queue against `SERVICE_CALL_TIMEOUT`;
supervision that parks instead of respawning; profile-switch retention for
parked providers. Cold start lands on the path of a surface opening.

## Tests

- Scripting: a template read lands in the foreground set, an effect read in the
  background set; the token changes with either.
- Shell (`tests/service_delivery.rs`): a hidden surface with only template
  reads gives no demand; showing raises it at once; hiding drops it after the
  grace period; a hidden effect reader or event subscriber holds it; a
  quarantined component does not; core pins hold.
- Backend: no poll while demand is false; a rising edge polls at once and calls
  `on_demand(true)` once; commands run while idle; a hook error consumes no
  poll-failure strike; a provider that has not opted in is unaffected.
- Bundled: `nmcli-network-details`, `cava-visualizer` and
  `wpctl-audio-devices` start no helper and hold no subscription without
  consumers, and resume on demand.
