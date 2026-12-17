# Layout animation: smooth resizing by default

Backlog: "Animate layout changes by default" under *Shell design capabilities*.

## Problem

Size changes either jump or reflow every frame. The theme `node {}` rule transitions `width`, `height`, `padding`
and `margin`, which re-runs layout per frame. The app launcher's grid/list switch re-wrapped its grid and resized its
popup surface every frame, and bounced (2026-12 log), so it now changes in one step. Desktop widget drags stopped
animating card size for the same reason.

## Model

Layout runs once, at the final state. Every node whose laid-out rect changed for a state, style, content or service
reason gets a painted rect that animates from its previous on-screen rect to the new one (FLIP / SwiftUI-style
geometry interpolation):

- Boxes paint background, border, radius, shadow, backdrop and clip at the interpolated real size, never a scale.
  Text, icons and images keep their final size, anchored at the painted origin, so nothing re-wraps mid-flight.
- Each node interpolates its own absolute rect with one shared timing per change, so children stay coherent.
- Hit testing, focus, semantics and input regions use the final layout.
- A retarget mid-flight starts from the current painted rect.
- Not animated: first appearance, hidden→shown, active pointer capture, drags, slider or scrollbar drags, text
  selection drags, scroll offsets and virtual-window changes, compositor-driven surface size or scale changes,
  rebuilds and theme resets, surface entering and exiting. Reduced motion snaps.
- Box-geometry properties in `transition` (`width`, `height`, `min-*`, `max-*`, `padding`, `margin`, `gap`,
  `inset`) stop interpolating style. Their timing becomes the layout animation's: the topmost changed node's entry,
  falling back to `--animation-duration-medium` and `--animation-curves-bezier-standard`. `font-size`,
  `border-width` and keyframes keep their current behaviour.
- Content-measured surfaces (promoted popups, then layer surfaces) are sized once to the union of the start and
  end extents when an animation starts, and once to the final extent when it ends. A gravity- or anchor-derived
  origin, taken from the actual canvas size, keeps the content pinned on screen while the envelope configure is in
  flight.

## Seams (from the 2026-12-09 pipeline survey)

- Capture: `write()` in `crates/core/ui/elements/src/layout/sparse.rs`, where both the previous projection and the
  new `node.layout` are known. Record `(NodeId, before, after)` when a previous projection exists and neither side is
  hidden, including on topology changes.
- Painted geometry: `paint_geometry: Option<LayoutRect>` on `WidgetNode`. Add `paint_*` variants of the transform
  and bounds helpers in `ui/elements/src/interaction_contract.rs`; switch the render crate, `render_object.rs`
  geometry and transform slots, and `runtime_tree/fingerprint.rs` to them. The interaction crate keeps layout
  geometry.
- Animator: `ui/animation/src/layout.rs`, started in `FrontendSurfaceComponent::finalize`
  (`component/rendering/mod.rs`) after the incremental passes. Samples are written through
  `last_frame_snapshot` paths as PAINT|HIT dirt with VISUAL_REPAINT scheduling, so animation-only frames stay on
  the retained path with no Taffy pass. Disable painted-extent hit pruning (`component.rs`) while it runs.
- Popup envelope: `ChildSurfaceCache::popover_request` `content_size`, the shell's
  `reconcile_child_surface_requests` and `reposition_popup`, and the paint offset in `paint_child_surface`.
- Layer envelope: separate the layout extent from the surface extent in `paint_pass` and `layer_surface_request_size`.
  The exclusive zone and margins stay final.

## Status

Stages 0–2 landed on 2026-12-09 (see the December log). Decisions made while building them:

- Rects are absolute (`WidgetNode::layout` is in surface coordinates), so `paint_geometry` is too; a child whose
  absolute rect moved is captured on its own and interpolates with the shared timing.
- Only resets (no previous frame snapshot) snap. Ordinary tree rebuilds animate; the launcher switch is one.
- The popup envelope is carried as extra transparent padding, not a larger `content_size`: the compositor keeps
  placing, constraining and accepting input over the final box, so no gravity-derived paint origin or new
  input-region field was needed. The shadow reserve is frozen per envelope so the popup is configured once per
  envelope.
- During a drag, geometry snaps, except a slider or switch thumb resizing for its pressed state, which resizes about
  its final centre and follows the drag by translating its track.

## Stages

0. Paint seam with no behaviour change. Tests: an override paints at its rect, damage covers old ∪ new, and hit
   testing stays on the final rect.
1. Capture and animator, plus the CSS geometry-transition reconciliation and every suppression above, with tests
   for each.
2. Popup envelope. Remove `.launcher { transition: none }` in `@mesh/app-launcher`. Rewrite
   `launcher_layout_switch_resizes_the_popup_in_one_step`: final layout on every frame, a monotonic painted width,
   and at most two `content_size` values. Verify live.
3. Layer-surface envelope (glass-widgets edit mode: two surface height changes, constant exclusive zone).
4. Record recordings in local space so moving nodes are not re-recorded each frame; add `layout_animation_profile`.
   Partly landed 2026-12-14: the scene cache replays translated recordings and painted rects are PAINT-only. Open:
   parent-relative painted rects so the display list patches one moved subtree root, and partial damage.

## Risks

Retained display-list correctness for box patches with children (run with `MESH_VERIFY_RETAINED`), compositor
popup slide/flip invalidating the gravity origin (compare the configured position and snap on mismatch), a
one-frame clip while the envelope configure lags, mid-transition width assertions in existing tests, and
per-frame re-recording cost on large lists until stage 4.

## Docs to update with the behaviour

`docs/spec/04-styling.md` (transitions, §10 sampling order), `docs/spec/01-module-system.md` (surface sizing),
`docs/spec/03-components.md` (popover placement), `docs/spec/09-accessibility.md` (reduced motion),
`docs/frontend/renderer-contract.md` and `docs/architecture/overview.md`.
