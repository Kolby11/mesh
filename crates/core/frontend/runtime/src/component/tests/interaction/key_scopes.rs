use super::*;

fn declare(component: &mut FrontendSurfaceComponent, id: &str, kind: mesh_core_module::KeybindTriggerKind, key: Option<&str>, scope: mesh_core_module::KeybindScope) {
    component.compiled.manifest.keybinds.actions.insert(
        id.into(),
        mesh_core_module::KeybindAction {
            scope,
            trigger: mesh_core_module::KeybindTrigger {
                kind,
                key: key.map(str::to_string),
                modifiers: Vec::new(),
            },
            ..mesh_core_module::KeybindAction::default()
        },
    );
}

fn auto(component: &mut FrontendSurfaceComponent, id: &str) {
    declare(
        component,
        id,
        mesh_core_module::KeybindTriggerKind::Auto,
        None,
        mesh_core_module::KeybindScope::Surface,
    );
}

fn press(component: &mut FrontendSurfaceComponent, key: &str, ctrl: bool) {
    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::KeyPressed {
                key: key.into(),
                modifiers: KeyModifiers {
                    ctrl,
                    ..KeyModifiers::default()
                },
            },
        )
        .unwrap();
}

fn release(component: &mut FrontendSurfaceComponent, key: &str) {
    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::KeyReleased {
                key: key.into(),
                modifiers: KeyModifiers::default(),
            },
        )
        .unwrap();
}

const SCRIPT: &str = r#"
<template><box /></template>
<script lang="luau">
count = 0
function onAction() count = count + 1 end
</script>
"#;

fn two_auto_actions() -> FrontendSurfaceComponent {
    let mut component = test_frontend_component(SCRIPT);
    auto(&mut component, "find");
    auto(&mut component, "open");
    component.last_tree = Some(root_with(vec![
        event_node_with_attrs("button", "root/0", 0.0, 0.0, 40.0, 24.0, &[("keybind", "find")], &[("keybind", "onAction")]),
        event_node_with_attrs("button", "root/1", 50.0, 0.0, 40.0, 24.0, &[("keybind", "open")], &[("keybind", "onAction")]),
    ]));
    component
}

fn resolved_key(component: &FrontendSurfaceComponent, id: &str) -> Option<String> {
    component
        .resolved_surface_shortcuts(&component.current_keyboard_settings())
        .into_iter()
        .find(|shortcut| shortcut.keybind_id == id)
        .map(|shortcut| shortcut.key)
}

#[test]
fn auto_actions_take_priority_keys_in_declaration_order() {
    let mut component = two_auto_actions();
    component.settings = test_settings_store_with(
        "shell",
        serde_json::json!({ "keyboard": { "key_priority": "qwertasd" } }),
    );
    assert_eq!(resolved_key(&component, "find").as_deref(), Some("q"));
    assert_eq!(resolved_key(&component, "open").as_deref(), Some("w"));
}

#[test]
fn pressing_an_auto_key_runs_the_subscriber() {
    let mut component = two_auto_actions();
    // Default priority starts with `a`, then `s`.
    press(&mut component, "s", false);
    assert_eq!(runtime_number(&component, "count"), 1.0);
    press(&mut component, "q", false);
    assert_eq!(runtime_number(&component, "count"), 1.0, "q is not assigned");
}

#[test]
fn explicit_bindings_are_skipped_by_auto_assignment() {
    let mut component = two_auto_actions();
    declare(
        &mut component,
        "close",
        mesh_core_module::KeybindTriggerKind::Shortcut,
        Some("a"),
        mesh_core_module::KeybindScope::Surface,
    );
    assert_eq!(resolved_key(&component, "close").as_deref(), Some("a"));
    assert_eq!(resolved_key(&component, "find").as_deref(), Some("s"));
    assert_eq!(resolved_key(&component, "open").as_deref(), Some("d"));
}

#[test]
fn saved_assignments_stay_put_and_new_keys_are_queued_for_saving() {
    let mut component = two_auto_actions();
    let surface = component.surface_id().to_string();
    component.settings = test_settings_store_with(
        "shell",
        serde_json::json!({ "keyboard": { "assigned": { surface.clone(): { "open": "a" } } } }),
    );
    assert_eq!(resolved_key(&component, "open").as_deref(), Some("a"));
    assert_eq!(resolved_key(&component, "find").as_deref(), Some("s"));
    let Some(CoreRequest::SetKeyboardSetting { field, value }) = component.take_assigned_write()
    else {
        panic!("a new assignment should be queued");
    };
    assert_eq!(field, "assigned");
    assert_eq!(value[&surface]["find"], "s");
    assert_eq!(value[&surface]["open"], "a");
    assert!(component.take_assigned_write().is_none(), "queued once");
}

#[test]
fn overflow_leaves_an_action_unbound() {
    let mut component = two_auto_actions();
    component.settings = test_settings_store_with(
        "shell",
        serde_json::json!({ "keyboard": { "key_priority": "q" } }),
    );
    assert_eq!(resolved_key(&component, "find").as_deref(), Some("q"));
    assert_eq!(resolved_key(&component, "open"), None);
}

#[test]
fn focus_scoped_binding_fires_only_while_focus_is_inside_its_component() {
    let mut component = test_frontend_component(SCRIPT);
    declare(
        &mut component,
        "step",
        mesh_core_module::KeybindTriggerKind::Shortcut,
        Some("j"),
        mesh_core_module::KeybindScope::Focus,
    );
    let mut panel = event_node_with_attrs("column", "root/0", 0.0, 0.0, 100.0, 60.0, &[("keybind", "step")], &[("keybind", "onAction")]);
    panel.children = vec![event_node("button", "root/0/0", 0.0, 0.0, 40.0, 24.0, &[])].into();
    component.last_tree = Some(root_with(vec![
        panel,
        event_node("button", "root/1", 120.0, 0.0, 40.0, 24.0, &[]),
    ]));

    component.focused_key = Some("root/1".into());
    press(&mut component, "j", false);
    assert_eq!(runtime_number(&component, "count"), 0.0, "focus is outside the panel");

    component.focused_key = Some("root/0/0".into());
    press(&mut component, "j", false);
    assert_eq!(runtime_number(&component, "count"), 1.0, "focus is inside the panel");
}

#[test]
fn focus_scoped_binding_wins_over_a_surface_binding_on_the_same_key() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
surface_count = 0
focus_count = 0
function onSurface() surface_count = surface_count + 1 end
function onFocus() focus_count = focus_count + 1 end
</script>
"#,
    );
    declare(&mut component, "wide", mesh_core_module::KeybindTriggerKind::Shortcut, Some("j"), mesh_core_module::KeybindScope::Surface);
    declare(&mut component, "near", mesh_core_module::KeybindTriggerKind::Shortcut, Some("j"), mesh_core_module::KeybindScope::Focus);
    let mut panel = event_node_with_attrs("column", "root/0", 0.0, 0.0, 100.0, 60.0, &[("keybind", "near")], &[("keybind", "onFocus")]);
    panel.children = vec![event_node("button", "root/0/0", 0.0, 0.0, 40.0, 24.0, &[])].into();
    component.last_tree = Some(root_with(vec![
        panel,
        event_node_with_attrs("button", "root/1", 120.0, 0.0, 40.0, 24.0, &[("keybind", "wide")], &[("keybind", "onSurface")]),
    ]));

    component.focused_key = Some("root/0/0".into());
    press(&mut component, "j", false);
    assert_eq!(runtime_number(&component, "focus_count"), 1.0);
    assert_eq!(runtime_number(&component, "surface_count"), 0.0);

    component.focused_key = Some("root/1".into());
    press(&mut component, "j", false);
    assert_eq!(runtime_number(&component, "surface_count"), 1.0, "outside the panel the surface binding answers");
}

#[test]
fn a_quick_tap_of_the_hint_chord_keeps_hints_on_and_escape_clears_them() {
    let mut component = two_auto_actions();
    assert!(!component.key_hints_visible());
    press(&mut component, "h", true);
    assert!(component.key_hints_visible(), "held while the chord is down");
    release(&mut component, "h");
    assert!(component.key_hints_visible(), "a tap leaves hints on");
    press(&mut component, "Escape", false);
    assert!(!component.key_hints_visible());
}

#[test]
fn holding_the_hint_chord_shows_hints_only_until_release_in_hold_mode() {
    let mut component = two_auto_actions();
    component.settings = test_settings_store_with(
        "shell",
        serde_json::json!({ "keyboard": { "hint_mode": "hold" } }),
    );
    press(&mut component, "h", true);
    assert!(component.key_hints_visible());
    release(&mut component, "h");
    assert!(!component.key_hints_visible());
}

#[test]
fn toggle_mode_flips_hints_on_each_press() {
    let mut component = two_auto_actions();
    component.settings = test_settings_store_with(
        "shell",
        serde_json::json!({ "keyboard": { "hint_mode": "toggle" } }),
    );
    press(&mut component, "h", true);
    release(&mut component, "h");
    assert!(component.key_hints_visible());
    press(&mut component, "h", true);
    release(&mut component, "h");
    assert!(!component.key_hints_visible());
}

#[test]
fn hints_label_each_bound_control_with_its_key() {
    let mut component = two_auto_actions();
    let mut tree = component.last_tree.clone().unwrap();
    annotate_runtime_tree(
        &mut tree,
        "root".to_string(),
        &None,
        &None,
        &[],
        None,
        None,
        &HashMap::new(),
        &mut HashMap::new(),
        &mut HashMap::new(),
        &HashMap::new(),
        &mut HashMap::new(),
    );
    component.annotate_surface_shortcuts(&mut tree);
    let hints = component.collect_key_hints(&tree);
    let labels: Vec<_> = hints.iter().map(|hint| hint.label.as_str()).collect();
    assert_eq!(labels, ["A", "S"]);
    assert!(hints.iter().all(|hint| hint.width > 0.0));
}

#[test]
fn hint_overlay_paints_key_caps_over_the_surface_and_removes_them_again() {
    let mut component = test_frontend_component(
        r#"
<template><row class="bar">
    <button class="a" keybind="find" onkeybind={onAction}><text>Find</text></button>
    <button class="b" keybind="open" onkeybind={onAction}><text>Open</text></button>
</row></template>
<script lang="luau">
function onAction() end
</script>
<style>
.bar { width: 100%; height: 100%; gap: 12px; }
.a, .b { width: 90px; height: 40px; }
</style>
"#,
    );
    auto(&mut component, "find");
    auto(&mut component, "open");
    let theme = default_theme();
    let paint = |component: &mut FrontendSurfaceComponent| {
        let mut pixels = PixelBuffer::new(240, 160);
        component
            .paint_raster(&theme, SurfaceExtent::unpadded(240, 160), &mut pixels, 1.0)
            .unwrap();
        pixels
    };
    let plain = paint(&mut component);

    press(&mut component, "h", true);
    let hinted = paint(&mut component);
    assert!(!component.collect_key_hints(component.last_tree.as_ref().unwrap()).is_empty());
    assert_ne!(plain.data(), hinted.data(), "key caps change pixels");

    release(&mut component, "h");
    press(&mut component, "Escape", false);
    let cleared = paint(&mut component);
    assert_eq!(plain.data(), cleared.data(), "hints leave no trace once off");
}

fn ordinal_list() -> FrontendSurfaceComponent {
    let mut component = test_frontend_component(
        r#"
<template>
    <column>
        {#for item in items key={item}}
            <button disabled={item == 2} hidden={item == 3} keybind="select" onkeybind={onSelect(item)}><text>{tostring(item)}</text></button>
        {/for}
    </column>
</template>
<script lang="luau">
items = {1,2,3,4,5,6,7,8,9,10,11,12}
selected = 0
function onSelect(item) selected = item end
</script>
<style>
column { width: 240px; height: 160px; }
button { width: 100px; height: 14px; }
</style>
"#,
    );
    declare(
        &mut component,
        "select",
        mesh_core_module::KeybindTriggerKind::Ordinal,
        None,
        mesh_core_module::KeybindScope::Surface,
    );
    component
}

fn paint_keybind_surface(component: &mut FrontendSurfaceComponent) {
    component
        .paint_raster(
            &default_theme(),
            SurfaceExtent::unpadded(240, 160),
            &mut PixelBuffer::new(240, 160),
            1.0,
        )
        .unwrap();
}

#[test]
fn ordinal_subscribers_skip_disabled_and_hidden_rows_and_stop_after_nine() {
    let mut component = ordinal_list();
    paint_keybind_surface(&mut component);
    let hints = component.collect_key_hints(component.last_tree.as_ref().unwrap());
    assert_eq!(
        hints
            .iter()
            .map(|hint| hint.label.as_str())
            .collect::<Vec<_>>(),
        ["1", "2", "3", "4", "5", "6", "7", "8", "9"]
    );
    press(&mut component, "2", false);
    assert_eq!(runtime_number(&component, "selected"), 4.0);
    press(&mut component, "9", false);
    assert_eq!(runtime_number(&component, "selected"), 11.0);
    press(&mut component, "0", false);
    assert_eq!(runtime_number(&component, "selected"), 11.0);
}

#[test]
fn ordinals_skip_explicit_and_shell_chords_before_automatic_assignment() {
    let mut component = ordinal_list();
    declare(
        &mut component,
        "pin",
        mesh_core_module::KeybindTriggerKind::Shortcut,
        Some("2"),
        mesh_core_module::KeybindScope::Surface,
    );
    auto(&mut component, "filter");
    component.settings = test_settings_store_with(
        "shell",
        serde_json::json!({
            "keyboard": { "key_priority":"123456789q", "shell_shortcuts":{"help":{"key":"3"}} }
        }),
    );
    assert_eq!(
        resolved_key(&component, "select").as_deref(),
        Some("1456789")
    );
    assert_eq!(resolved_key(&component, "filter").as_deref(), Some("q"));
    paint_keybind_surface(&mut component);
    press(&mut component, "4", false);
    assert_eq!(runtime_number(&component, "selected"), 4.0);
}

#[test]
fn ordinal_override_changes_start_and_modifiers_on_every_row() {
    let mut component = ordinal_list();
    component.settings = test_settings_store_with(
        "shell",
        serde_json::json!({
            "keyboard": { "surface_shortcuts":{component.surface_id():{"select":{"key":"Ctrl+8"}}}}
        }),
    );
    paint_keybind_surface(&mut component);
    let entry = component.debug_surface_keybinds().pop().unwrap();
    assert_eq!(entry.trigger_kind, "ordinal");
    assert_eq!(entry.accessibility_shortcut, "Control+8 Control+9");
    let hints = component.collect_key_hints(component.last_tree.as_ref().unwrap());
    assert_eq!(
        hints
            .iter()
            .map(|hint| hint.label.as_str())
            .collect::<Vec<_>>(),
        ["Ctrl+8", "Ctrl+9"]
    );
    press(&mut component, "8", false);
    assert_eq!(runtime_number(&component, "selected"), 0.0);
    press(&mut component, "9", true);
    assert_eq!(runtime_number(&component, "selected"), 4.0);
}

#[test]
fn assignment_saved_on_first_paint_is_reused_and_can_be_reassigned_after_restart() {
    let mut first = two_auto_actions();
    first.settings = test_settings_store_with(
        "shell",
        serde_json::json!({"keyboard":{"key_priority":"qs"}}),
    );
    paint_keybind_surface(&mut first);
    let Some(CoreRequest::SetKeyboardSetting { field, value }) = first.take_paint_requests().pop()
    else {
        panic!("initial paint must persist automatic keys");
    };
    assert_eq!(field, "assigned");
    assert_eq!(value[first.surface_id()]["find"], "q");
    let mut restarted = two_auto_actions();
    restarted.settings = test_settings_store_with(
        "shell",
        serde_json::json!({"keyboard":{"key_priority":"sq", "assigned":value}}),
    );
    assert_eq!(resolved_key(&restarted, "find").as_deref(), Some("q"));
    assert!(restarted.take_assigned_write().is_none());
    restarted.settings = test_settings_store_with(
        "shell",
        serde_json::json!({"keyboard":{"key_priority":"sq"}}),
    );
    assert_eq!(resolved_key(&restarted, "find").as_deref(), Some("s"));
    assert!(restarted.take_assigned_write().is_some());
}

#[test]
fn a_pinned_auto_chord_uses_modifiers_and_an_unassigned_action_is_listed() {
    let mut component = two_auto_actions();
    component.settings = test_settings_store_with(
        "shell",
        serde_json::json!({
            "keyboard":{"key_priority":"", "surface_shortcuts":{component.surface_id():{"open":{"key":"Ctrl+ž"}}}}
        }),
    );
    let entries = component.debug_surface_keybinds();
    let unassigned = entries
        .iter()
        .find(|entry| entry.action_id == "find")
        .unwrap();
    assert_eq!(unassigned.key, "");
    assert!(!unassigned.active);
    let pinned = entries
        .iter()
        .find(|entry| entry.action_id == "open")
        .unwrap();
    assert_eq!(pinned.source, "user_override");
    assert_eq!(pinned.accessibility_shortcut, "Control+ž");
    press(&mut component, "ž", false);
    assert_eq!(runtime_number(&component, "count"), 0.0);
    press(&mut component, "Ž", true);
    assert_eq!(runtime_number(&component, "count"), 1.0);
}

#[test]
fn toggled_hints_ignore_repeat_and_ipc_show_and_hide_are_idempotent() {
    let mut component = two_auto_actions();
    component.settings = test_settings_store_with(
        "shell",
        serde_json::json!({"keyboard":{"hint_mode":"toggle"}}),
    );
    press(&mut component, "h", true);
    press(&mut component, "h", true);
    assert!(component.key_hints_visible());
    release(&mut component, "h");
    let generation = component.key_hints.generation;
    component.set_key_hints(Some(true));
    assert_eq!(component.key_hints.generation, generation);
    component.set_key_hints(None);
    assert!(!component.key_hints_visible());
    component.set_key_hints(Some(false));
    assert_eq!(component.key_hints.generation, generation + 1);
}

#[test]
fn promoted_popup_hints_are_painted_only_on_the_child_and_leave_no_stale_pixels() {
    use mesh_core_elements::Prop;
    let mut component = test_frontend_component(SCRIPT);
    auto(&mut component, "find");
    let key = "root/popup";
    let mut popup = event_node("box", key, 180.0, 90.0, 112.0, 56.0, &[]);
    popup.mark_promoted_popover();
    popup.attributes.insert(Prop::Hidden, "true".into());
    popup.children = vec![event_node_with_attrs(
        "button",
        "root/popup/0",
        8.0,
        8.0,
        90.0,
        38.0,
        &[("keybind", "find")],
        &[("keybind", "onAction")],
    )]
    .into();
    let mut tree = root_with(vec![popup]);
    component.annotate_surface_shortcuts(&mut tree);
    component.retained_tree.update(&tree);
    assert!(component.collect_key_hints(&tree).is_empty());
    component.last_tree = Some(tree);
    let mut pixels = PixelBuffer::new(140, 72);
    let paint = |component: &FrontendSurfaceComponent, pixels: &mut PixelBuffer| {
        component
            .paint_child_surface_raster(key, pixels, 1.0, (7, 5), false)
            .unwrap();
    };
    paint(&component, &mut pixels);
    let before = pixels.data().to_vec();
    let generation = component.child_surface_paint_generation(key).unwrap();
    component.set_key_hints(Some(true));
    assert_ne!(
        component.child_surface_paint_generation(key).unwrap(),
        generation
    );
    paint(&component, &mut pixels);
    assert!(
        before != pixels.data(),
        "child keycap changes the pixels despite the parent-relative origin"
    );
    assert!(component.child_surface_present_damage(key).is_none());
    component.set_key_hints(Some(false));
    paint(&component, &mut pixels);
    assert!(before == pixels.data(), "hiding clears the child overlay");
}
