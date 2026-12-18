# Multi-monitor shell placement

Backlog: "Multi-monitor placement" in `docs/BACKLOG.md`. Owner-decided design
(2026-12-18).

## Problem

Every layer surface is created with no output
(`presentation/.../backend/surfaces.rs`, `create_layer_surface(.., None)`), so
the compositor puts each one on the focused monitor. Other monitors get no
wallpaper and no shell.

## Decisions (owner)

1. **Wallpaper on every output, always.** A root on the `background` layer is
   instantiated once per output in every mode.
2. **Per-profile mode** `shell.outputs.mode` (core-owned, resolved like
   `shell.layout.dock_side`: profile settings, then the shared document, then
   the default):
   - `split` (default): an edge root goes to the output that owns that edge of
     the combined desktop (top bar → topmost output, right panel → rightmost,
     bottom dock → bottommost). Ties (several outputs share the extreme edge):
     the primary wins if it is among them, else the tied output whose centre
     is nearest the primary's, then compositor order. Floating surfaces go to
     the primary.
   - `primary`: roots only on the primary; other outputs get the wallpaper.
   - `every`: each root is instantiated on every output.
3. **Per-surface override** `surface.output` in a root's placement (profile
   `roots.<id>.surface` or `settings.<id>.surface`): `follow` (the mode;
   default), `every`, `primary`, or a connector name. A connector that is not
   connected falls back to `follow` with the diagnostic
   `surface_output_missing`.
4. **Primary output** `shell.outputs.primary` (connector name). Unset or
   disconnected → the output containing the desktop origin (0,0), else the
   first in compositor order. Settings → Display (another lane) writes it.
5. Hotplug and rearrangement re-resolve placement.

## Output model

`mesh_core_surface_policy::outputs::OutputGeometry { name, x, y, width,
height }` in logical pixels, from `wl_output` v4 / xdg-output (sctk
`OutputInfo::name`, `logical_position`, `logical_size`), in compositor
(registry) order. Outputs without a name or logical geometry are skipped.
`PresentationEngine::outputs()` returns them with a revision that
`new_output`/`update_output`/`output_destroyed` bump; the testing backend
takes `testing_set_outputs`.

## Resolver (pure, `mesh-core-surface-policy::outputs`)

```text
primary_output(outputs, configured) -> Option<index>
edge_output(outputs, edge, primary) -> index        // extreme edge + ties
resolve_output_placement(outputs, primary, mode, request) -> OutputPlacement {
    outputs: Vec<String>,   // first = home instance (keeps the root id)
    missing: Option<String> // named connector absent → follow + diagnostic
}
```

`request` = `{ class, override }` where `class` is:

- `Background` — background layer: every output, home on the primary.
- `Edge(edge)` — persistent chrome: a layer surface that is visible on start.
- `Floating` — an on-demand layer surface (hidden on start: launchers,
  overlays, Settings) → primary in `split`.
- `Unplaced` — window and lock roles: the compositor (or the lock authority)
  places them; no output and no extra instances.

The class is decided from static placement (role, layer, visible_on_start)
rather than measured geometry so a surface never changes output because its
CSS width changed, and instance expansion can run before first paint. An
empty output list resolves to "no output" (compositor's choice, the previous
behaviour; also dev-window and tests without outputs).

Unit tests cover every mode, overrides, missing connectors, the primary
fallback chain, ties with the primary inside and outside the tie, and the
owner's layout: DP-1 3840x2160@(6580,-373), DP-2 3840x2160@(10420,-373),
eDP-2 2880x1800@(7108,1865).

## Instances

- The home placement keeps the root instance id, so its VM, storage and IPC
  address are unchanged.
- Each further output gets a separate component instance with surface id
  `<root id>@<connector>` and its own VM/state. It reads the root's settings
  namespace (props, surface placement) and its diagnostics register under the
  root's module. `ComponentRuntime::output_root` marks it; module-id and alias
  resolution, exclusive groups and the profile root list skip it.
- Showing, hiding or toggling a root through a surface command mirrors to its
  output instances.
- Popups and tooltips are `xdg_popup` children of their parent, so they follow
  its output.

## Presentation

`SurfaceConfig::output: Option<String>`. `create_surface_role` binds the named
`wl_output`; the policy snapshot carries the output, and a change is a
`LayerRecreate` (layer surfaces cannot move): the existing role-recreate path
destroys and recreates the compositor object under the same surface id while
component, VM and retained tree stay. Clamping and the initial container size
use the assigned output's size before `wl_surface.enter` arrives, which also
answers "initial queries on differing outputs" for placed surfaces.

The lock root takes the primary output instead of the first one; other outputs
keep the core fallback (lock UI on every output stays open work).

## Reconcile (shell)

`Shell::reconcile_output_placement` runs once per loop turn before rendering.
Its key is (outputs revision, `shell.outputs` settings, component-set
generation, each root's surface-policy revision); an unchanged key returns
after comparing integers. On change it resolves every root, assigns home
outputs (a changed output on a mapped surface requests a paint, which
recreates the role) and mounts/retires output instances. Surfaces leaving in a
profile handoff are ignored. A profile switch keeps the output instances of
roots it retains, retires those of roots it re-mounts, and hands off those of
roots it drops; the next reconcile mounts instances for the new roots.

## Interaction with `shell.layout`

Placement runs after `dock_side` mirroring: the mirrored anchor is the edge the
resolver reads, so a dock moved to the right goes to the rightmost output.

## Settings UI

Settings → Display (other lane) writes `shell.outputs.primary`. Shell Layout
may expose `shell.outputs.mode` per profile; per-root overrides are profile
JSON for now.

## Not in scope

Lock UI on every output; per-output safe-area insets; focused-output overlays
(an on-demand overlay opening where the pointer is).
