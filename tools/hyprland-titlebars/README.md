# mesh-titlebars

A Hyprland plugin that gives every window a title bar: application icon, title,
minimize, maximize and close buttons, and a window menu. It draws what
`@mesh/hyprland-config` hands it from the active theme and holds no look of its
own. See [Title bars](../../docs/guides/compositor-integration.md#title-bars).

```sh
./tools/hyprland-titlebars/install   # build for the running Hyprland and install
```

Hyprland loads only plugins built against its exact version, so run it again
after each Hyprland update. On NixOS, `default.nix` packages the plugin:
`callPackage ./tools/hyprland-titlebars { }` with the `hyprland` your session
runs. Supported: Hyprland 0.57.

| File | Owns |
| --- | --- |
| `src/paint.*` | Skin images, text, buttons, frame and menu, with cairo and pango |
| `src/icons.*` | Window class to application icon |
| `src/titlebar.*` | The window decoration and its textures |
| `src/input.cpp` | Pointer, keyboard, window actions and the menu |
| `src/main.cpp` | Plugin entry points and `hl.plugin.mesh_titlebars` |
| `skins/aero.py` | Draws the skin of `@mesh/frutiger-aero` into the theme |

`make preview` builds a tool that paints a skin or a drawn bar to a PNG without
a compositor. A window with the tag `mesh-no-titlebar` gets no bar; that is how
the provider's window rules turn it off.
A skin is a directory of PNGs at their native size: `title-active`,
`title-inactive` (each with `-left` and `-right` caps), `frame-active-*` and
`frame-inactive-*` (`left`, `right`, `bottom`, `bottom-left`, `bottom-right`),
and `close`, `minimize`, `maximize` and `restore` with optional `-hover`,
`-pressed`, `-inactive` and `-inactive-hover` variants.

The decoration and pointer hit test follow
[hyprbars](https://github.com/hyprwm/hyprland-plugins) (BSD-3-Clause,
© 2023 Hypr Development).
