# Core Crate Boundaries

This workspace keeps browser-like concerns split by crate:

- `mesh-core-files` owns contained, bounded file reads; theme, locale and
  resources share its descriptor-relative reader.
- `mesh-core-icon` owns icon-pack validation; module manifests, shell binding
  preparation and LSP discovery use the same validator.
- `mesh-core-config` owns shared configuration paths, settings persistence,
  and the advisory control-plane lock.
- `mesh-core-module` owns package install/uninstall plans, composition/profile
  persistence, and profile-aware settings projection; it depends on config,
  while config does not depend on module.
- `mesh-core-theme` owns renderer-neutral restricted CSS lowering, reference
  classification and generic keyframe stops shared with components, plus theme
  composition and bounded theme detail transport.
- `mesh-core-component` parses `.mesh` single-file components into source ASTs.
- `mesh-core-frontend` compiles `.mesh` source and builds `WidgetNode` trees.
- `mesh-core-frontend-runtime` owns the component host: script/component lifecycle,
  composition, input and focus, retained layout/frame preparation, child-surface
  requests and component rendering. It also owns runtime node/service identities,
  the frontend catalog, service dispatch and shared locale projections. It consumes
  lower-level surface configuration and host contracts without depending on shell.
- `mesh-core-animation` owns easing, interpolation, transitions, and keyframes.
- `mesh-core-interaction` queries `WidgetNode` trees for hit testing, focus, tooltip, and scroll behavior.
- `mesh-core-render` paints `WidgetNode` trees into `PixelBuffer`s and converts
  frame snapshots into AccessKit tree updates. It talks to no bus.
- `mesh-core-presentation` presents `PixelBuffer`s, normalizes surface input events
  and owns Wayland protocol objects such as per-surface idle inhibitors.
  The shell combines active provider requests. The provider chooses when to
  inhibit idle and how to handle unsupported compositors.
  It owns the AT-SPI adapter, Wayland data-device transfers and the optional
  Hyprland shortcut connection. It reports input and action identifiers to the shell.
- `mesh-core-surface-policy` owns role-field metadata plus the policy compiler
  that produces declared contracts, effective snapshots, and typed transition
  plans for surface policy consumers.
- `mesh-core-surface-config` resolves manifest/settings surface layout policy and
  validates stored `surface` blocks and component prop overrides against their
  owning declarations.
- `mesh-core-frontend-abi` owns renderer-neutral frontend effects, caller
  identity, and capability-scoped host contracts.
- `mesh-core-frontend-shell-adapter` owns the host lifecycle contracts, built-in
  service contract declarations and adapters that lower the neutral ABI into
  renderer and surface operations. Shell owns their authoritative service implementations.
- `mesh-core-shell` glues these crates to modules, services, theme, locale, diagnostics, and the event loop.
  It coordinates package workers and activation, enforces input and frame audiences,
  and uses `zbus` for polkit and the ScreenCast portal. Only the portal's PipeWire
  remote carries selected window pixels. Modules own drag content and icon choices,
  preview components, shortcut handlers and domain services.

Normal dependency direction should remain:

```text
surface-policy -> no runtime boundary crates
render -> elements + icon
frontend -> component + elements + module + theme
frontend-runtime -> animation + capability + component + config + debug + diagnostics + elements + expression + frontend + frontend-abi + frontend-shell-adapter + icon + interaction + locale + module + render + resources + scripting + service + surface-config + surface-policy + theme + wayland
frontend-abi -> capability
frontend-shell-adapter -> frontend-abi + capability + config + debug + diagnostics + elements + locale + render + scripting + service + theme + wayland
animation -> elements
interaction -> elements + module
surface-config -> component + module + wayland + config + surface-policy
module -> surface-policy + icon + resources
icon -> resources
theme + locale + resources -> files
presentation -> render + surface-policy
shell -> all boundary crates as orchestration glue
```

Avoid adding dependencies from lower-level crates back into `mesh-core-shell`.
If a lower-level crate needs a shell concept, define a small contract type in
the appropriate boundary crate instead.

The runtime path is intentionally split from the paint path:

```text
.mesh source
  -> mesh-core-component
  -> mesh-core-frontend
  -> mesh-core-frontend-runtime component host
  -> mesh-core-render
  -> mesh-core-presentation
```

Runtime crates such as `mesh-core-scripting`, `mesh-core-backend`, and
`mesh-core-runtime` should host scripts, backend providers, and sandbox policy.
They should not depend on glyph caches, software painting, or presentation
backends.
