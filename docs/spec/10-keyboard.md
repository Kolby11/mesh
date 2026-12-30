# 10 — Keyboard

> Part of the [MESH Specification](README.md).

Keyboard behavior has four layers, each with one owner: **traversal and
activation** (shell-owned, uniform everywhere), **keybind actions**
(module-declared contributions, user-remappable), and **focus policy per
surface** (`keyboard_mode` + runtime focus transfers, shell-owned).

## 1. Focus traversal & activation

**Status: shipped.**

- `Tab` / `Shift+Tab` move through the final rendered visual order: rows top
  to bottom, each left to right. Two controls share a row only when each one's
  vertical centre lies within the other, so a full-height edge control is a
  row of its own rather than pulling its neighbours into one band. Independent
  container regions (`<tabs>`, `<scroll>`, and containers with explicit
  landmark roles `navigation`, `main`, `region`, or `complementary`) are
  grouped hierarchically: each container is ordered as an atomic unit against
  its siblings by its container bounding box in visual reading order, and its
  internal tabbable descendants are traversed completely in reading order
  before moving on to the next sibling. Controls scrolled outside a scroll
  container's viewport stay in the order, and focusing one scrolls each
  scrollable ancestor just enough to show it with its `scroll-margin` and
  focus ring ([04 §12](04-styling.md)), checked again once the frame that
  styles the ring has painted (smoothly, unless reduced motion is on). Content
  clipped by `overflow: hidden` is not reachable. `tabindex` overrides apply
  globally: `0` = normal order, positive sorts earlier by value, `-1` =
  pointer/script-focusable but skipped by Tab.
- A `tabs` group collapses to one Tab stop before sibling visual ordering and
  anchors that stop to the `tabs` container's own bounding box, so selecting a
  different tab never shifts where the group sits in Tab order: the focused
  tab while focus is inside the group, otherwise its `selected` tab, otherwise
  its first. Arrow keys on either axis move to the previous/next enabled tab
  with wrapping (left and right swap for RTL), `Home`/`End` move to the
  first/last, and the tab that receives focus is activated, so its panel
  follows the keyboard. Tab then moves on into the shown content; Shift+Tab
  returns to the selected tab.
- Inside a scroll container, an arrow key that the focused control does not use
  moves focus to the nearest control in that direction and scrolls it into
  view: up and down prefer the same column, left and right stay in the row.
  With no control within one viewport it scrolls the container instead, then
  tries the enclosing one. With the focus in no scroll container, arrows scroll
  the one under the pointer. Text fields, sliders, tabs, menus and elements
  with their own `onkeydown` keep their arrow keys.
- Menus and menu items support roving `ArrowUp`/`ArrowDown` between
  siblings, Tab transfer, `Escape`, and return focus to the trigger — the
  same traversal works across promoted popover surfaces
  ([03 §1.1](03-components.md)). Tab and Shift+Tab follow the open popup's
  own visual order even when its host clips the popup's layout rectangle.
  Focused controls in a promoted popup receive keyboard events within the
  popup’s own clipping boundaries, independent of the host’s clip.
  A clipped, zero-size owner still allows focus and scripted activation
  inside an open popup. Hidden, disabled or inert ancestors still block them.
  Managed popups with `grab="click"` wrap keyboard traversal at either end
  until dismissed. Other managed popups resume normal surface traversal.
- In a managed popup, Down from a search field followed by a menu focuses
  the first command. Up from the first row returns to the field. In a wrapping
  row of uniform commands, Left and Right move between items and Up and Down
  move by the number of columns in the laid-out grid. Focused commands scroll
  into view.
- Menus own their command rows across grouping wrappers. `Home`/`End` select
  the first/last enabled row. Committed text searches accessible labels or
  rendered text with a 700 ms prefix timeout; repeating one character cycles
  matching rows. Disabled rows and nested menu contents are excluded.
- Nest a `<menu open={variable}>` inside its parent command row. `ArrowRight`
  opens it and focuses its first enabled row; `ArrowLeft` or `Escape` closes
  that level and returns to the parent row. Left/right reverse for RTL menus;
  the command's activation keys (Enter and Space by default) also open a submenu.
  Open proposals use the same binding
  write-back and `openchange` event as popovers.
- Open `dialog`/`sheet` elements establish a focus scope, move focus inside,
  and restore the previous eligible target when closed or removed. They are
  modal by default: Tab wraps inside the innermost painted modal scope,
  pointer focus and keybind dispatch stay inside, and an empty scope owns
  focus itself. `modal="false"` allows ordinary Tab traversal outside.
  Other containers may opt in with `focus-scope="true"` and `modal="true"`.
- For dialogs/sheets with an explicit `open` attribute, Escape or an outside
  primary press proposes `open=false` through a simple binding and emits
  `openchange` with reason `escape` or `outside`. Modal outside presses and
  their releases are consumed. Omitted `open` keeps structural containers
  visible; explicit false removes dialog/sheet/menu layout, paint and semantics.
- `onkeydown` / `onkeyup` fire only on the focused element (never
  surface-global); handlers receive `event.key` + `event.modifiers`.
- The shared `mesh-core-interaction` behavior table resolves keyboard actions
  for focused controls. The component applies them to eligible nodes and
  tracks held keys across focus changes. Under `shell.keyboard`,
  `button_activation_keys` applies to buttons, their source aliases and
  actionable shapes. A press activates once. A release activates only if
  the corresponding press did not already do so and focus stayed put.
  `toggle_activation_keys` applies on release to switches, checkboxes,
  radios, options, tabs, list items and command rows. Both lists default to
  Enter and Space. Matches ignore ASCII case and accept a literal space.
  Sliders use `slider_decrement_keys` and `slider_increment_keys`.
- `Ctrl+C` copies the current selection on `selectable` text while the
  surface owns keyboard input.
- In a text field the caret moves, selects and deletes by extended grapheme
  cluster, so an emoji sequence, a flag or a letter with its combining marks
  is one step; `Ctrl` with an arrow, `Backspace` or `Delete` works by word,
  and a mark never ends the word it belongs to. `Ctrl+C` copies the field's
  selection and `Ctrl+X` cuts it (copies only, when the field is read-only).
  A masked field does neither. A press places the caret at the nearest
  cluster boundary and a drag selects from there.
- Shell-owned traversal, activation, cancel, and selection-copy behavior
  cannot be stolen: user overrides that would shadow them are ignored with a
  diagnostic.

### 1.1 Editable combobox

**Status: shipped**, except where marked.

A text field becomes an editable combobox by naming a list box:
`<input listbox="results">` with `<list ref="results" role="listbox">` holding
`<list-item value="…">` options (any element with `role="option"` also counts).
Every text field tag accepts it. Authoring is in the
[elements guide](../frontend/elements.md#editable-combobox).

**Why this is behavior on existing elements, not a `combobox` element.** By the
admission test in [00 §4](00-philosophy.md#4-elements-enforce-shared-standards),
core must own what a module cannot get right alone: focus that stays in the
field while another node is presented as current, key routing that defers to an
input method, an active option that survives the list being replaced, and the
semantic relations between field, list box and option. None of that is editing,
list layout or popup placement, which `input`, `list` and `popover` already
own and which a new element would have to duplicate or wrap. So core adds one
relation (`listbox`), two policies (`must-match`, `autoselect`), one disclosure
mode (`open-on="combobox"`) and the controller behind them; the option rows,
their content, the popup and their look stay ordinary markup that any theme
restyles. Menus follow the same split (core traversal, authored content).

**Focus and the active option.** Keyboard focus never leaves the field. Core
keeps at most one *active option* for the focused field, identified by the
option's `value`, and shows focus on it: the option matches `:focus-visible`
without matching `:focus`, so the focus styling rows already have applies. A
press inside the list box, or inside the field's popup, does not move focus.
The active option is scrolled into view, and a windowed `{#for}` list keeps it
built as it does a focused row.

**Keys**, while no input method is composing:

| Key | Effect |
| --- | --- |
| `ArrowDown` / `ArrowUp` | Open a closed popup. Move to the next/previous enabled option, wrapping at the ends; with none active, Down starts at the first and Up at the last. A windowed list that has more options past the built ones scrolls instead of wrapping. |
| `PageDown` / `PageUp` | Move by one viewport of options less one, stopping at the ends. |
| `Home` / `End` | First/last enabled option, once the user has moved into the list with an arrow, a Page key or the pointer. Before that they move the caret, as do `ArrowLeft`/`ArrowRight` always. |
| `Alt+ArrowDown` / `Alt+ArrowUp` | Open / close the popup without changing the active option. |
| `Enter` | Commit the active option. With none: a free-text field commits its text, a `must-match` field does nothing. |
| `Escape` | Close an open popup. Otherwise clear a free-text field, or return a `must-match` field to its last committed text. With nothing to do it is an ordinary Escape. |
| `Tab` | Commit the active option if the user moved to it, then move focus on. The popup closes. |
| typing | Opens the popup (reason `input`) before `oninput` runs, so the handler may close it again. |

Disabled and hidden options are skipped and cannot be committed. Keys the
combobox handles are not delivered to the field's `onkeydown`.

**Input methods.** While the field holds preedit text, arrows, Page keys,
Home, End, Enter and Escape are left to the input method and do nothing here.
`oninput` reports committed text only, so filtering never sees a half-composed
syllable.

**Results that change.** Options may be filtered, reordered or replaced at any
time. The active option follows its `value`; when that option is gone or
disabled there is no active option, rather than whichever row took its place.
`autoselect` then makes the first enabled option active, but never while the
list box is `busy`. Enter and Tab commit an option only after a frame has
shown it as active, so a key that arrives with, or just after, the edit that
changes the results cannot commit a row the user was not shown. While the list
box is `busy`, an option `autoselect` picked is not committed either; one the
user moved to still is. An empty list box commits nothing: a free-text field
commits its text. Loading and empty content are ordinary children of the list
box (`busy`, an `empty-state`).

**Commit.** Committing an option runs that option's own `onactivate`/`onclick`,
then the field's `onselect` with `{ value, label, text, reason }` (`reason` is
`enter`, `tab` or `click`; `text` is what the field held), then writes the
option's `label` (else its accessible name) into the field through `oninput`
and `onchange`, exactly as typed text arrives, so a bound `value` stays the
visible text. A free-text commit calls `onselect` with `value = nil`. Leaving
a `must-match` field, or dismissing its popup by an outside press, returns it
to its last committed text; the text it held when first focused counts as
committed.

**Popup.** A list box inside `<popover open-on="combobox">` anchored to the
field is a promoted popover with the usual placement. It opens on typing and
arrows, and closes on Escape, a commit (reason `commit`), an outside press,
focus leaving the field and compositor dismissal. It never takes focus, and
the field's Enter and Space keep their text meaning. Any other list box is
always shown and the field is always expanded.

**Target:** inline completion of the field's text from the active option, and
multiple selection.

## 2. Keybind actions (`mesh.contributes.keybinds`)

**Status: shipped.**

Focused-surface keybinds are **semantic actions**, not global hotkeys.
Modules declare actions; controls subscribe; users remap.

```json
"contributes": {
  "keybinds": {
    "mute": {
      "label":       { "t": "keybind.mute.label", "fallback": "Mute audio" },
      "description": { "t": "keybind.mute.description", "fallback": "Toggle audio mute" },
      "category":    { "t": "keybind.category.audio", "fallback": "Audio" },
      "trigger":     { "kind": "shortcut", "key": "m" },
      "localizedTriggers": { "sk": { "kind": "access_key", "key": "u" } }
    }
  }
}
```

- A trigger's `key` is a key (`"Tab"`, `"m"`, `"+"`) or a chord:
  `"key": "ctrl+Tab"` and `"key": "Tab", "modifiers": ["ctrl"]` are the same
  trigger.
- Identity = declaring module + action id. Labels/descriptions/categories
  are field-local localized text ([07 §6](07-i18n.md)).
- `trigger` is the default; `localizedTriggers` supply locale-specific
  defaults (applied to `access_key` declarations; `shortcut` declarations
  keep their generic key unless the user overrides).
- A control subscribes by setting `keybind="mute"` (or
  `{this.keybinds.mute.id}`) with an `onkeybind` handler. A call such as
  `onkeybind={select(item.id)}` receives its authored arguments followed by the
  keyboard event, including `event.keybind.id`, `trigger_kind` and `source`.
- A surface resolves the keybinds its own module declares, then those of the
  contribution modules it hosts, so a navigation item ships its own shortcut.
  The host's declaration wins an id both declare; labels resolve through the
  declaring module's catalog.

Effective binding resolution, first match wins:

```
user override (settings store, shell.keyboard.surface_shortcuts)
→ exact-locale access key → parent-locale access key → generic trigger
```

User overrides remap existing action ids only — they cannot create actions;
unknown ids are ignored with a diagnostic.

Diagnostics cover: invalid declarations, duplicate effective bindings,
unresolved/unsafe overrides, template subscriptions without a matching
declaration (`undeclared_keybind_subscription`), declarations without a
runtime handler (`keybind_subscription_missing_handler`), and trigger
conflicts across the installed graph. Resolved bindings surface as
accessibility shortcut metadata ([09 §1](09-accessibility.md)) and in
`mesh.debug.keybinds`.

### 2.1 Scopes

**Status: shipped.**

An action's `scope` says where it is active. A narrower scope answers first when
two actions share a key.

| Scope | Declared by | Active when |
| ----- | ----------- | ----------- |
| `focus` | module manifest (`"scope": "focus"`) | focus is inside the element that subscribes to the action |
| `surface` | module manifest (default) | the declaring surface holds the keyboard |
| shell | core (table below) | any MESH surface holds the keyboard; resolved before the surface |

`"key": "ctrl+Tab"` and `"key": "Tab", "modifiers": ["ctrl"]` are the same
trigger. An unknown modifier in either form rejects the manifest.

A `focus` action subscribes on a container
(`<column keybind="volume.step" onkeybind={…}>`) and is silent while focus is
elsewhere. Reserved keys (Tab, Enter, Space, Escape, arrows, Home/End,
PageUp/PageDown, Backspace, Delete) are never given to an auto action.

### 2.2 Automatic keys

**Status: shipped.**

`"trigger": { "kind": "auto" }` declares an action with no fixed key. The shell
gives it the first free key in the user's `shell.keyboard.key_priority` (for
example `"qwertasd"`), skipping keys that explicit bindings, overrides and other
auto actions hold. Actions are taken in action-id order. Assignments are saved
to `shell.keyboard.assigned[surface][action]` and reused while still valid, so
adding an action never moves existing keys. An action that finds no free key is
left unbound with a diagnostic and is listed as such in the help window.
Single printable keys without Ctrl or Alt never fire while an editable text
control has focus. Printable key names use the logical character from the
keyboard layout, including accented letters and punctuation. Ctrl, Alt and
Shift must match exactly. A literal plus with Ctrl is written `Ctrl++`.

A repeated control can declare `"trigger": {"kind":"ordinal"}`. Omit `key`
and optionally supply `modifiers`. For example, each row in this list has a
separate digit and receives its own argument.

```mesh
{#for item in items key={item.id}}
    <button keybind="select" onkeybind={select(item.id)}>{item.name}</button>
{/for}
```

For each action, eligible rows receive digits 1 through 9 in tree order.
Hidden, inert and disabled rows consume no digit. Shell and fixed chords
take precedence. Remaining digits are reserved before automatic assignment.
Rows after the last free digit get no shortcut. The number changes with
row order and appears both on the key cap and in accessibility metadata.
Remapping the action to `Alt+3` starts the series at Alt+3 and ends at Alt+9.
The service entry supplies the free digits as `key` and the individual chords
as a space-separated `accessibility_shortcut`.

### 2.3 Shell actions

**Status: shipped.**

Core declares these and resolves them before any surface; each is remappable
under `shell.keyboard.shell_shortcuts` (`{ "help": { "key": "ctrl+/" } }`).
Holding a shell shortcut acts once; key repeats of the chord are ignored.

| Action | Default | Effect |
| ------ | ------- | ------ |
| `help` | `F1` | Toggle the keybind help window (`@mesh/keybind-help`) |
| `hints` | `Ctrl+H` | Show each bound control's key on the control |
| `switch_profile` | `Ctrl+Shift+P` | Switch to the next installed shell profile, in id order |
| `debug_overlay` | `Ctrl+Shift+D` | Toggle the developer overlay |
| `debug_picker` | `Ctrl+Shift+C` | Pick an element to inspect |

`switch_profile` works in every profile, whatever its composition, so a shell
with no switcher of its own can still be left. Like every shell action it needs
a MESH surface to hold the keyboard; for a compositor-global key, bind
`mesh-shell profile next`, which sends the `shell:switch_profile_next` IPC
command. A composition whose active modules hold no `service.packages.control`
grant has no switcher of its own and gets a `composition_without_profile_switcher`
graph diagnostic.

### 2.4 Key hints

**Status: shipped.**

The `hints` chord draws a small key cap in a corner of every control that has a
binding on the focused surface, styled like a tooltip so any theme restyles it.
`shell.keyboard.hint_mode` is `hold` (visible while the chord is down), `toggle`
(each press flips them) or `both` (default: hold to peek, tap within 250 ms to
keep them on). `Escape` clears sticky hints. `shell.keyboard.hint_corner` is
`top-left`, `top-right` (default), `bottom-left` or `bottom-right`. A
`focus`-scoped action is hinted only while focus is inside its component. Hints
repaint the surface and its promoted popups. Each popup paints its own caps
in popup coordinates. Closing the surface or transferring keyboard ownership
clears the hints. Repeated press events never flip a held toggle.

### 2.5 Help window

**Status: shipped.**

`F1` opens `@mesh/keybind-help`, an ordinary module reading the core
`mesh.keybinds` service. It lists the surface that held the keyboard when it opened first
("Here"), then the shell actions, then every other surface, with label,
description and binding, and filters by name or key. Focus-scoped actions whose
component is not focused are dimmed. Empty keys are marked unassigned.
A user can select a row, press a shortcut, cancel with Escape, reset a
custom shortcut or confirm reassignment of all automatic keys. The editor
identifies conflicting actions and reports rejected or failed writes.

A focused button with `command="record-shortcut"`, `pressed={true}` and
`onkeydown` records a chord before ordinary shortcut dispatch when the
handler's module has `service.keybinds.control`. Plain Tab and Shift+Tab
still move focus. The editor ends recording on blur. The control receives
Escape while recording so the user can cancel without closing the surface.

The `mesh.keybinds` 1.1 state provides `entries` and `revision`. Reading it
requires `service.keybinds.read`. The control grant permits these methods.

| Method | Effect |
| ------ | ------ |
| `remap(surface, action, key)` | Pin a declared action, using `shell` for shell actions. An override replaces the entire chord, including modifiers. |
| `clear(surface, action)` | Remove that override and restore the next applicable binding. Added in 1.1. |
| `reassign()` | Clear the automatic assignment cache. Explicit user bindings remain pinned. |
| `set_option(name, value)` | Set `key_priority`, `hint_mode`, `hint_corner` or `sticky_keys`. |

A remap rejects unknown actions, unusable chords, reserved control keys and
collisions with shell or same-scope explicit bindings. Automatic assignments
can move aside for a new override. A focus-scoped action can shadow a
surface-wide action. Rejections include `shortcut_unknown_action`,
`shortcut_invalid`, `shortcut_reserved`, `shortcut_conflict` or
`shortcut_ordinal` in the failed call's error.

`mesh.keybinds` is published to any component that reads it while its surface
is visible, and refreshed at most every 100 ms. A hidden surface receives the
current state when it is shown.

## 3. Surface keyboard policy (`keyboard_mode`)

**Status: shipped.**

`mesh.surface.keyboard_mode` declares the module-default interactivity
policy; the user may override per module; runtime focus transfers (an open
popover owning focus) override temporarily. The manifest/settings contract
is *policy*; the shell owns actual focus state.

| Mode | Meaning |
| ---- | ------- |
| `none` | Surface never takes keyboard focus (passive chrome). |
| `on_demand` | Focus only when the user engages the surface — preferred for keyboardable shell chrome. |
| `exclusive` | Dedicated keyboard sink while focused (launcher-style). |

**Key routing follows the compositor.** Whenever the compositor gives a MESH
surface keyboard focus (`wl_keyboard.enter`), keys route to that surface until
the shell transfers focus itself (Tab into a popover) or the compositor moves
it again. A key release goes to the surface that received its press, so the
Enter or Space that opens a surface cannot also activate its focused control.
Within a surface a release activates only the element its press was made on, so
the key that opens a popover does not press the control that takes the focus.

**A surface the user opens takes the keyboard.** A surface shown by a press or
key press handled in another surface, within one second, or by an IPC
`show`/`toggle` command, receives key routing at once, and an `on_demand`
surface asks the compositor for focus as a press on it would ([how](#31-asking-the-compositor-for-focus)). Hiding it hands the keyboard back to the surface
that opened it while that surface is visible. A surface shown without a user
gesture, such as a notification raised by a service, leaves the keyboard where
it is. `none` surfaces never take it.

**Keyboard-only entry.** `mesh-shell focus <surface-id>` (IPC
`shell:focus_surface:<id>`) gives a visible surface key routing and asks the
compositor for focus, so a compositor keybind can reach `on_demand` chrome such
as a bar or dock without a pointer press. Focus lands on the surface's focused
element, else its first Tab stop, and shows a ring. Hidden and `none` surfaces
are ignored. Both `mesh-shell focus` and `mesh-shell surface focus` report
an unknown surface or alias and exit unsuccessfully.

```
# Hyprland
bind = SUPER, F10, exec, mesh-shell focus @mesh/glass-bar
# sway
bindsym Mod4+F10 exec mesh-shell focus @mesh/glass-bar
```

No `on_demand` surface asks for focus by itself when the shell starts, so this
bind is the way in without a pointer.

Because the compositor delivers every pointer event to an exclusive layer, a
primary press outside an exclusive surface's bounds dismisses it instead of
reaching its content. When an element in it has `light-dismiss` true, the press
fires that element's `dismiss` event and the surface stays.

**Light dismiss** (**Shipped**). While a visible surface has an element with
`light-dismiss` true, a primary press outside that element fires its `dismiss`
event, wherever the press lands: the same surface, another MESH surface, or
another client. On compositors with `hyprland_focus_grab_v1` the shell keeps
one focus grab for this, whitelisting its popups and every surface whose
keyboard mode is not `none`; the waiting surface takes the keyboard, and the
grab ends with the first press elsewhere. A popup or keyboard-focus grab
replaces it while that lasts. Other compositors report the keyboard leaving the
surface for another client instead
([elements guide](../frontend/elements.md#light-dismiss)).

**Initial focus.** When a surface is shown, a dialog or sheet opens, or a
popover opens by press or key, focus starts at the first element in Tab order
marked `autofocus`, else the first editable text field, else the first Tab
stop. `autofocus="false"` on the dialog, sheet or popover keeps focus where it
was. A hover-opened popover does not take focus. Focus that a press opened
shows no ring until the next key press; focus that a key opened shows it.
The first Tab on a surface whose initial focus has no ring yet shows that
control's ring instead of moving past it, so the leading control is a stop of
its own; Shift+Tab moves to the last stop. An editable text field is left by
Tab as usual, since its caret already shows focus.
A pointer press focuses its control without a ring, except for text inputs.
Pressing a slider clears any existing `:focus-visible` ring during the drag
and after release. Tab navigation or a keyboard adjustment shows it again.
`Escape` and lone modifier keys do not light a ring.

Popover focus ownership: activation may transfer focus into the promoted
popover (`options.focus`), the shell records return focus as
`(trigger_surface, trigger_key)`, closes on focus leave, and restores focus
on dismiss. Modules never maintain durable focus state themselves.

A `<popover open-on="hover|click">` trigger opens its popup with `ArrowDown`,
and with the button activation keys when the trigger has no `onclick` of its
own; focus then moves into the popup. `Escape` on the trigger or inside the
popup closes it and returns focus to the trigger, with a ring only if the
popup's focus showed one; of nested popovers it closes the innermost one. `Tab` out of both closes
it ([elements guide](../frontend/elements.md#popover-disclosure)).

When a keyboard user's focused element goes away, as when one step of a power
card replaces another or a list row is dismissed, focus moves to the first Tab
stop of the closest container that is left, and never out of an open popover. A
script that wants another place calls `refs.<name>:focus()` in the same
handler. An element that only became disabled keeps its place.

### 3.1 Asking the compositor for focus

Layer-shell has no request for keyboard focus, so how an `on_demand` surface
gets it for a press, for being opened or for `mesh-shell focus` depends on the
compositor:

- **Hyprland:** a short `hyprland_focus_grab_v1` on the surface.
- **sway** (up to 1.12): the surface is committed as `exclusive` while it holds
  the keyboard. Sway focuses an `on_demand` layer when it is pressed or mapped,
  but takes that focus away again at the next commit that arranges the output's
  layers, so its keys would go to the window behind. When the user focuses a
  window, the surface goes back to `on_demand` and sway completes the move.
  Keys typed during that round trip can still reach the surface. Sway is
  recognized by the process behind the Wayland socket.
- **Others:** an xdg-activation token, which a compositor may ignore for
  layers. The surface then gets keys once it is pressed.

The effective mode is a transport detail: `keyboard_mode` in the manifest and
in `surface` state stays `on_demand`.

## 4. Settings shapes

All keyboard user configuration lives in the settings store
([08 §1](08-settings.md)) under `shell.keyboard`:

```json
"shell": {
  "keyboard": {
    "button_activation_keys": ["Enter", "Space"],
    "slider_increment_keys": ["ArrowRight", "ArrowUp"],
    "surface_shortcuts": {
      "@mesh/navigation-bar": { "mute": { "key": "u" } }
    },
    "key_priority": "qwertasd",
    "hint_mode": "both",
    "hint_corner": "top-right",
    "sticky_keys": false,
    "shell_shortcuts": { "help": { "key": "F1" } },
    "assigned": { "@mesh/glass-dock": { "radial": "a" } }
  }
}
```

`key_priority` defaults to `"asdfqwertzxcvbnm"`. `assigned` is written by the
shell. The generated settings UI lists every module's declared actions (label,
category, current effective binding, conflicts) and writes
`surface_shortcuts` entries.

**Shipped.** Settings → Accessibility can enable `sticky_keys` for shortcuts
on MESH surfaces. Tap and release Ctrl, Alt or Shift to add that modifier to
the next key, including repeats and its release. Tap the modifier again to
remove it. A physical chord does not arm a future shortcut. Escape, a pointer
press and keyboard focus changes clear the latch. Password fields, session
lock and authentication prompts bypass it. This leaves compositor shortcuts,
other applications and the keyboard layout's text composition unchanged.

### 4.1 Desktop keyboard layouts

**Shipped.** Settings → Keyboard manages the main keyboard through
`mesh.input` 1.2. The consumer reads the ordered `keyboard_sources` pairs
(`layout`, `variant`), zero-based `keyboard_index`, `keyboard_toggle` and
`keyboard_managed`. The available layout names and variants come from
`keyboard_layout_catalog()` on demand. A caller with `service.input.control`
can select a zero-based index through `select_keyboard_layout`. Saving
`set_keyboard_layouts`, `set_keyboard_toggle` or `reset_keyboard_layouts`
requires `service.input.configure`.

`@mesh/hyprland-input` accepts one to four distinct pairs from the installed
XKB catalog. It keeps empty variant slots, preserves the active pair when
possible and leaves unrelated XKB options alone. A custom keymap or a
per-device override keeps the global editor unavailable. Changes go to
Hyprland at runtime. The provider verifies the new values against both the
compositor options and the main device before saving them in its storage.
Failure triggers an attempt to restore the previous values and a warning
if that restoration cannot be confirmed. Saved preferences apply again on
startup and compositor configuration reload. Reset restores the previously
managed fields and clears their saved overrides.

## 5. Global hotkeys

**Status: grabbing global keys is a non-goal; compositor binds are shipped.**
MESH surfaces are layer-shell clients; compositor-global hotkeys belong to the
compositor. Keybinds here are focused-surface scoped by design. If a
global-hotkey story arrives, it will be a separate capability-gated contract,
not an extension of `mesh.contributes.keybinds` semantics. Module actions
([11 §4.4](11-automation-ipc.md#44-module-actions)) are that separate
declaration: they have no key, and a keybind action is not reachable from
outside the shell.

A compositor bind reaches the shell through the CLI, which sends a line on the
shell's IPC socket:

| Command | Effect |
| ------- | ------ |
| `mesh-shell surface toggle\|show\|hide\|focus <name>` | Drive a surface by instance id, module id or alias ([01 §3.3](01-module-system.md#33-surface-placement-meshsurface)) |
| `mesh-shell action <surface> <action>` | Run an action the module declares in `mesh.contributes.actions`, such as one panel of the dynamic island ([11 §4.4](11-automation-ipc.md#44-module-actions)) |
| `mesh-shell keys help` | Toggle the keybind help window |
| `mesh-shell keys hints [show\|hide\|toggle [surface]]` | Show, hide or toggle hints on the focused or named surface. The default is show. |
| `mesh-shell keys hints-toggle [surface]` | Toggle persistent hints until the next toggle, dismissal or change of focus. |
| `mesh-shell profile next` | Switch to the next profile |
| `mesh-shell focus <surface>` | Give a visible surface the keyboard |

An explicit hint target must already be visible and keyboard-capable. Showing
or toggling gives that surface focus. Hiding never moves focus. Unknown,
hidden and protected targets are ignored, as are hint commands during lock.

Binding an alias (`mesh-shell surface toggle launcher`) rather than a module
id keeps a bind working across profiles. For example, `mesh-shell surface
toggle settings` opens Settings within Island and toggles the Settings
window in profiles with a standalone Settings root. Repeating the command
on Island collapses the panel while the compact bar stays visible.

**Shipped — managed Hyprland binds.** The opt-in `@mesh/hyprland-config`
backend writes these binds, and theme-derived appearance, into a MESH-owned
Hyprland Lua include. Each action is a provider setting (`bind_launcher`,
`bind_control_center`, …, empty to unbind) and `extra_binds` maps further
chords to `mesh-shell` arguments. See the
[compositor integration guide](../guides/compositor-integration.md).

**Shipped — native Hyprland actions.** With
`hyprland_global_shortcuts_v1` and a reconnectable display, MESH registers
`mesh:<surface-id>.<action>` for each public action on an active root.
An action declared by only one such root also gets `mesh:<action>`.
Layout previews participate immediately. A root that is fading out after
replacement no longer owns shortcuts, even while it remains visible.
The shell refreshes localized descriptions and destinations on graph,
profile, frontend or locale changes, withdraws registrations while locked
and discards stale presses. Each press goes through the same module action
checks as the CLI. Releases do nothing. Protected surfaces and output copies
publish no shortcuts.

The protocol runs on a separate connection to isolate registration errors.
Shortcut IDs do not guarantee exclusive ownership across processes. For
example, Hyprland 0.57.2 delivered one press to both clients registering
the same ID in a nested session. A transient socket failure triggers
reconnection with the latest registrations after 250 ms, doubling up to
30 seconds. Withdrawing all actions cancels the retry. Protocol errors
wait for a registration refresh. CLI binds still work, including on other
compositors and with an inherited `WAYLAND_SOCKET`.
