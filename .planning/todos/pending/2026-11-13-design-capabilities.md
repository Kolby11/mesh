# Typography, interaction and motion capabilities

Requested scope: support these techniques throughout editable shell compositions.
“Origin-aware animation” is interpreted as motion originating at the trigger or
interaction point; “stagger” as sequenced entry/exit. This is source inspection,
not live compositor or visual verification. Missing search matches are candidates
for implementation investigation, not proof that no equivalent API exists.

## Ownership and delivery

Core owns text measurement/shaping, hit testing, semantic relationships, layout,
and animation lifecycle. Modules/themes own optical nudges, readable measures,
affordances, disclosure policy and sequencing choices. Extend ordinary props,
styles and host APIs; do not invent a native element for each design technique.
Each implementation updates the relevant spec/guide and includes behavioral or
render regressions. Keep all open tasks in docs/BACKLOG.md.

## Capability assessment and acceptance criteria

| Technique | Current evidence | Gap or required validation |
| --- | --- | --- |
| Kerning | Shipped 2026-12-22: on by default, `kern` switches it, measured and painted alike with real fonts. | None. Syntax in spec 06 §3.1. |
| Tabular numbers | Shipped 2026-12-22: `font-feature-settings: "tnum"` gives every digit one advance in fonts that have it. | None. A font without `tnum` keeps its own digit widths. |
| Tracking | Shipped 2026-12-22: `letter-spacing` in px, `em`, `ch` and `ex`, inherited as a length; measure, paint, selection and copy agree. | Ligatures under tracking and RTL tracking are not covered by tests. |
| Leading | Shipped 2026-12-22: `line-height` multiples place measured and painted lines alike, at least one font size apart. | Fallback fonts with taller glyphs than the line box are not covered by tests. |
| X-height | Shipped 2026-12-22: `font-size-adjust` and the `ex` unit read the drawn face, with a measured or half-em fallback. | None. |
| Optical centre | Alignment/transforms already allow authored offsets. | Provide theme/component examples and metric-based baseline/ink-bound alignment where justified; retain authored correction for asymmetric icons, rather than automatic universal optical centering. |
| Line length | Shipped 2026-12-22: `ch`, `ex` and `em` in `width`, `height` and their `min-`/`max-` forms. | None. Guidance in spec 06 §3.1. |
| Widow avoidance | Ordinary wrapping exists; no balanced/pretty wrapping contract was identified. | Design bounded last-line word avoidance/balancing for UI text, with locale/grapheme handling and deterministic measurement/paint parity; pagination widows/orphans are outside this shell requirement. |
| Layout shift | Retained geometry and async resource loading exist; text changes may remeasure. | Define intrinsic-size reservation/aspect ratio and fallback-font metric policy; verify delayed resources, counters, disclosure and optimistic rollback do not unexpectedly move unrelated controls. Intentional layout changes remain allowed. |
| Touch target | Padding/min sizes can enlarge controls; scrollbar has private hit slop. | Specify reusable minimum target tokens and optional hit expansion with overlap, clipping, transformed coordinates and semantic bounds; verify touch routing separately from pointer hit testing. |
| Safe area | Popup constraints and output geometry exist; no general component-facing safe-area contract was identified. | Expose authoritative surface-local usable insets, distinguishing compositor work area from occlusions; specify unsupported-data fallback, multi-output/rotation/scale and live invalidation without guessing global coordinates. |
| Affordance | Native controls and theme state styling exist. | Module/theme examples and checks for hover/focus/pressed/disabled/busy, keyboard discoverability, contrast and non-color cues; no new affordance element. |
| Optimistic updates | Existing backlog records Settings pending overrides masking snapshots indefinitely. | Extend that item with correlated requests, authoritative reconciliation, rollback/error, rapid edits, out-of-order responses and profile/unmount cancellation; keep domain optimism in modules. |
| Combobox | Done 2026-12-22: `role="combobox"`, `listbox` and `option`, `docs/frontend/elements.md` Combobox. | No shipped surface uses it yet; not tried with a real input method or screen reader. |
| Progressive disclosure | Done 2026-12-22: collapsed `details` leave layout, focus and semantics; pattern in `docs/frontend/elements.md`. | A component in an `{#if}` keeps running after it is hidden; whether it should stop is an open decision. |
| Origin-aware animation | `transform-origin` and anchor-based popover placement exist; the compositor's final popup position is recorded in the presentation crate only. | Derive optional origin from resolved trigger/interaction geometry after edge constraints, including promoted popups, RTL, scaling and output changes; explicit authored origins remain supported. |
| Stagger | Done 2026-12-22: delays computed per row of a keyed list, spec 04 §9 and `docs/frontend/mesh-syntax.md` Staggered lists. | Removed items have no exit animation. |
| Interruptible animations | Done 2026-12-22: show/hide, keyframes and delays, spec 04 §10. | None. |
| OKLCH | Done 2026-12-22: `color-interpolation-method` and gradient methods, spec 04 §12.5. | Output is still 8-bit sRGB; wide gamut is not started. |
| Shared element transitions | Keyed component identity and per-node transitions exist; no shared-element coordinator was identified. | Design explicit scoped source/destination IDs, capture/overlay ownership, geometry/clip mapping, destination readiness, focus semantics, interruption and reduced motion; start within one surface and scope cross-surface support to demonstrated presentation capabilities. |

Evidence roots: `crates/core/ui/elements/src/{prop.rs,layout/lowering.rs,style/types.rs,style/resolve/declaration.rs,element/contracts.rs}`;
`crates/core/frontend/render/src/{display_list/paint_node.rs,surface/text.rs}`;
`crates/core/ui/animation/src/{transition.rs,keyframes.rs}`;
`crates/core/ui/interaction/src/scroll.rs`; `docs/frontend/elements.md`;
`crates/core/ui/elements/src/style/tests/resolution.rs`.

## Suggested dependency order

Verify existing typography and interaction contracts first; add text metrics,
wrapping and target/safe-area primitives next. Build combobox behavior and repair
optimistic reconciliation independently. Establish animation cancellation and
resolved origins before shared-element coordination. Ship module/theme examples
with each capability, with keyboard, reduced-motion, localization and scale checks.
