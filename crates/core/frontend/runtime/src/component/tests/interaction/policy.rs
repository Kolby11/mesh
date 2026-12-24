use super::*;
use mesh_core_elements::Prop;

#[test]
fn immediate_rerender_preserves_present_damage_from_first_pass() {
    let mut component = test_frontend_component_with_catalog(
        r#"
<template>
  <box>
    <text>{theme_label}</text>
  </box>
</template>
<script lang="luau">
theme_label = "dark"

local theme_ok, theme = pcall(function()
    return require("mesh.theme")
end)
if not theme_ok then theme = nil end

effect(function()
    if theme and theme.is_dark == false then
        theme_label = "light"
    else
        theme_label = "dark"
    end
end)
</script>
<style>
box {
  width: 140px;
  height: 40px;
  background-color: var(--color-surface-container);
}
text {
  width: 100px;
  height: 24px;
  color: var(--color-on-surface);
}
</style>
"#,
        audio_network_catalog(),
        &["theme.read"],
    );
    let dark = default_theme();
    let mut light = default_theme();
    light.id = "mesh-default-light".into();
    light.name = "mesh-default-light".into();
    light.tokens_mut().insert(
        "color.surface-container".into(),
        mesh_core_theme::TokenValue::String("#f0f0f0".into()),
    );
    light.tokens_mut().insert(
        "color.on-surface".into(),
        mesh_core_theme::TokenValue::String("#111111".into()),
    );
    let mut buffer = PixelBuffer::new(160, 48);

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.theme".into(),
            source_module: "@mesh/shell".into(),
            payload: serde_json::json!({
                "current": "mesh-default-dark",
                "theme_id": "mesh-default-dark",
                "is_dark": true
            }),
        })
        .unwrap();
    for _ in 0..2 {
        component
            .paint_raster(&dark, SurfaceExtent::unpadded(160, 48), &mut buffer, 1.0)
            .unwrap();
        if !component.wants_immediate_rerender() {
            break;
        }
    }
    component.take_present_damage();

    component.theme_changed().unwrap();
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.theme".into(),
            source_module: "@mesh/shell".into(),
            payload: serde_json::json!({
                "current": "mesh-default-light",
                "theme_id": "mesh-default-light",
                "is_dark": false
            }),
        })
        .unwrap();
    component
        .paint_raster(&light, SurfaceExtent::unpadded(160, 48), &mut buffer, 1.0)
        .unwrap();
    // The render hook now runs before the frame snapshots its dirty flags, so
    // the theme swap and the label it derives land in this one pass. If a
    // second pass is still requested it must not erase the first pass's damage.
    if component.wants_immediate_rerender() {
        component
            .paint_raster(&light, SurfaceExtent::unpadded(160, 48), &mut buffer, 1.0)
            .unwrap();
    }

    assert!(
        !component.take_present_damage().is_empty(),
        "the theme swap must leave present damage so the shell still presents"
    );
    assert!(
        rendered_text(&component).iter().any(|text| text == "light"),
        "the render hook's theme-derived label must be painted in the same frame"
    );
}

#[test]
fn navigation_volume_slider_repaints_after_consecutive_drag_paints() {
    let mut component = test_frontend_component_with_catalog(
        r#"
<template>
  <slider min="0" max="1" value="{slider_value}" onchange={onVolumeChange} />
</template>
<script lang="luau">
local audio_ok, audio = pcall(require, "mesh.audio@>=1.0")
if not audio_ok then audio = nil end

slider_value = 0.0

local function clamp_volume(value)
    local numeric = tonumber(value) or 0
    if numeric < 0 then return 0.0 end
    if numeric > 1 then return 1.0 end
    return numeric
end

function onVolumeChange(value)
    local normalized = clamp_volume(value)
    slider_value = normalized
    if audio_ok and audio then
        audio.set_volume("default", normalized * 100)
    end
end
</script>
<style>
slider {
  width: 220px;
  height: 40px;
  color: #ffffff;
}
</style>
"#,
        audio_network_catalog(),
        &["service.audio.read", "service.audio.control"],
    );
    let theme = default_theme();
    let mut buffer = PixelBuffer::new(240, 40);

    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    component
        .handle_input(
            &theme,
            240,
            40,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 200.0,
                y: 20.0,
                pressed: true,
            },
        )
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();
    let after_first_drag = buffer.data().to_vec();

    component
        .handle_input(
            &theme,
            240,
            40,
            ComponentInput::PointerMove { x: 60.0, y: 20.0 },
        )
        .unwrap();
    component
        .paint_raster(&theme, SurfaceExtent::unpadded(240, 40), &mut buffer, 1.0)
        .unwrap();

    assert_ne!(
        buffer.data(),
        after_first_drag,
        "subsequent drag paints should track the latest slider position"
    );
}

#[test]
fn audio_popover_keeps_drag_value_visible_until_backend_catches_up() {
    let mut component =
        real_frontend_module_component("@mesh/audio-popover", audio_network_catalog());
    let theme = default_theme();
    let width = 280;
    let height = 180;
    let mut buffer = PixelBuffer::new(width, height);

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({
                "available": true,
                "percent": 20,
                "muted": false
            }),
        })
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    // The audio popover slider is vertical: top = max (100%), bottom = 0%.
    // Grab high on the track (~80%) and hold so the drag stays active.
    let slider = first_node_by_tag(component.last_tree.as_ref().unwrap(), "slider")
        .expect("audio popover slider");
    let drag_x = slider.layout.x + slider.layout.width * 0.5;
    let drag_y = slider.layout.y + slider.layout.height * 0.2;
    component
        .handle_input(
            &theme,
            width,
            height,
            ComponentInput::PointerButton {
                button: 0x110,
                x: drag_x,
                y: drag_y,
                pressed: true,
            },
        )
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({
                "available": true,
                "percent": 20,
                "muted": false
            }),
        })
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    // Slider value is rendered in percent (0..100). The in-flight drag (~80)
    // must stay visible instead of snapping back to the stale backend (20).
    let rendered_value = first_node_by_tag(component.last_tree.as_ref().unwrap(), "slider")
        .and_then(|slider| slider.attributes.get(Prop::Value))
        .and_then(|value| value.parse::<f32>().ok())
        .expect("painted slider value");
    assert!(
        rendered_value > 50.0,
        "in-flight slider drag should stay visible instead of snapping back to stale backend value, got {rendered_value}"
    );
}

#[test]
fn audio_popover_first_slider_grab_dispatches_change() {
    let mut component =
        real_frontend_module_component("@mesh/audio-popover", audio_network_catalog());
    let theme = default_theme();
    let width = 280;
    let height = 180;
    let mut buffer = PixelBuffer::new(width, height);

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({
                "available": true,
                "percent": 20,
                "muted": false
            }),
        })
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    // Vertical slider: 70% is 30% down from the top.
    let slider = first_node_by_tag(component.last_tree.as_ref().unwrap(), "slider")
        .expect("audio popover slider");
    let drag_x = slider.layout.x + slider.layout.width * 0.5;
    let drag_y = slider.layout.y + slider.layout.height * 0.3;
    let requests = component
        .handle_input(
            &theme,
            width,
            height,
            ComponentInput::PointerButton {
                button: 0x110,
                x: drag_x,
                y: drag_y,
                pressed: true,
            },
        )
        .unwrap();

    match requests.as_slice() {
        [
            CoreRequest::ServiceCall {
                interface,
                command,
                payload,
                ..
            },
        ] => {
            assert_eq!(interface, "mesh.audio");
            assert_eq!(command, "set_volume");
            let percent = payload["percent"]
                .as_f64()
                .expect("numeric percent payload");
            assert!(
                (percent - 70.0).abs() < 3.0,
                "first slider grab should dispatch the grabbed value, got {percent}"
            );
        }
        other => panic!("expected one set_volume request on first grab, got {other:?}"),
    }
}

#[test]
fn audio_popover_drag_keeps_fractional_slider_value_visible() {
    let mut component =
        real_frontend_module_component("@mesh/audio-popover", audio_network_catalog());
    let theme = default_theme();
    let width = 280;
    let height = 180;
    let mut buffer = PixelBuffer::new(width, height);

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({
                "available": true,
                "percent": 20,
                "muted": false
            }),
        })
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    // Vertical slider: drag to ~73% (27% down from the top).
    let slider = first_node_by_tag(component.last_tree.as_ref().unwrap(), "slider")
        .expect("audio popover slider");
    let drag_x = slider.layout.x + slider.layout.width * 0.5;
    let drag_y = slider.layout.y + slider.layout.height * 0.27;
    component
        .handle_input(
            &theme,
            width,
            height,
            ComponentInput::PointerButton {
                button: 0x110,
                x: drag_x,
                y: drag_y,
                pressed: true,
            },
        )
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    // Slider value is rendered in percent (0..100); the drag position must stay
    // visible at the grabbed point.
    let rendered_value = first_node_by_tag(component.last_tree.as_ref().unwrap(), "slider")
        .and_then(|slider| slider.attributes.get(Prop::Value))
        .and_then(|value| value.parse::<f32>().ok())
        .expect("painted slider value");
    assert!(
        (rendered_value - 73.0).abs() < 2.0,
        "drag should keep the slider position visible, got {rendered_value}"
    );
}

#[test]
fn audio_popover_backend_update_moves_slider_after_preserved_value_clears() {
    let mut component =
        real_frontend_module_component("@mesh/audio-popover", audio_network_catalog());
    let theme = default_theme();
    let width = 280;
    let height = 180;
    let mut buffer = PixelBuffer::new(width, height);

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({
                "available": true,
                "percent": 50,
                "muted": false
            }),
        })
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    let slider = first_node_by_tag(component.last_tree.as_ref().unwrap(), "slider")
        .expect("audio popover slider");
    // Vertical slider: ~80% is 20% down from the top.
    let drag_x = slider.layout.x + slider.layout.width * 0.5;
    let drag_y = slider.layout.y + slider.layout.height * 0.2;
    component
        .handle_input(
            &theme,
            width,
            height,
            ComponentInput::PointerButton {
                button: 0x110,
                x: drag_x,
                y: drag_y,
                pressed: true,
            },
        )
        .unwrap();
    component
        .handle_input(
            &theme,
            width,
            height,
            ComponentInput::PointerButton {
                button: 0x110,
                x: drag_x,
                y: drag_y,
                pressed: false,
            },
        )
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({
                "available": true,
                "percent": 80,
                "muted": false
            }),
        })
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();
    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({
                "available": true,
                "percent": 35,
                "muted": false
            }),
        })
        .unwrap();
    // The slider `value` binding trails the script var by a render frame, and
    // the shell's preserved drag value only clears once the bound value differs
    // from the drag baseline. Settle a couple of frames so render() converges
    // on the backend value and the preserved override is released.
    for _ in 0..3 {
        component
            .paint_raster(
                &theme,
                SurfaceExtent::unpadded(width, height),
                &mut buffer,
                1.0,
            )
            .unwrap();
    }

    let rendered_value = first_node_by_tag(component.last_tree.as_ref().unwrap(), "slider")
        .and_then(|slider| slider.attributes.get(Prop::Value))
        .and_then(|value| value.parse::<f32>().ok())
        .expect("painted slider value");
    assert!(
        (rendered_value - 35.0).abs() < 2.0,
        "backend update should move visible slider after preserved state clears, got {rendered_value}"
    );
}

#[test]
fn audio_popover_slider_keyboard_still_steps_after_mouse_drag() {
    let mut component =
        real_frontend_module_component("@mesh/audio-popover", audio_network_catalog());
    let theme = default_theme();
    let width = 280;
    let height = 180;
    let mut buffer = PixelBuffer::new(width, height);

    component
        .handle_service_event(&ServiceEvent::Updated {
            service: "mesh.audio".into(),
            source_module: "@mesh/pipewire-audio".into(),
            payload: serde_json::json!({
                "available": true,
                "percent": 50,
                "muted": false
            }),
        })
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    let slider = first_node_by_tag(component.last_tree.as_ref().unwrap(), "slider")
        .expect("audio popover slider");
    // Vertical slider: ~80% is 20% down from the top.
    let drag_x = slider.layout.x + slider.layout.width * 0.5;
    let drag_y = slider.layout.y + slider.layout.height * 0.2;
    component
        .handle_input(
            &theme,
            width,
            height,
            ComponentInput::PointerButton {
                button: 0x110,
                x: drag_x,
                y: drag_y,
                pressed: true,
            },
        )
        .unwrap();
    component
        .handle_input(
            &theme,
            width,
            height,
            ComponentInput::PointerButton {
                button: 0x110,
                x: drag_x,
                y: drag_y,
                pressed: false,
            },
        )
        .unwrap();
    component
        .paint_raster(
            &theme,
            SurfaceExtent::unpadded(width, height),
            &mut buffer,
            1.0,
        )
        .unwrap();

    let requests = component
        .handle_input(
            &theme,
            width,
            height,
            ComponentInput::KeyPressed {
                key: "ArrowDown".into(),
                modifiers: KeyModifiers::default(),
            },
        )
        .unwrap();

    match requests.as_slice() {
        [
            CoreRequest::ServiceCall {
                interface,
                command,
                payload,
                ..
            },
        ] => {
            assert_eq!(interface, "mesh.audio");
            assert_eq!(command, "set_volume");
            let percent = payload["percent"]
                .as_f64()
                .expect("numeric percent payload");
            assert!(
                (percent - 75.0).abs() < 0.001,
                "keyboard step after mouse drag should decrement from the drag value, got {percent}"
            );
        }
        other => panic!("expected one audio set_volume request, got {other:?}"),
    }
}

#[test]
fn text_input_change_handler_receives_current_string() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
text_seen = ""
function onTextChange(value)
    text_seen = value
end
</script>
"#,
    );
    component.last_tree = Some(root_with(vec![event_node(
        "input",
        "root/0",
        0.0,
        0.0,
        100.0,
        24.0,
        &[("change", "onTextChange")],
    )]));

    let theme = default_theme();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 4.0,
                y: 4.0,
                pressed: true,
            },
        )
        .unwrap();
    component
        .handle_input(&theme, 240, 160, ComponentInput::Char { ch: 'A' })
        .unwrap();

    assert_eq!(
        runtime_value(&component, "text_seen"),
        Some(serde_json::json!("A"))
    );
}

#[test]
fn a_readonly_input_ignores_typing_ime_commits_and_deletion() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
change_count = 0
function onTextChange(value)
    change_count = change_count + 1
end
</script>
"#,
    );
    let mut input = event_node(
        "input",
        "root/0",
        0.0,
        0.0,
        100.0,
        24.0,
        &[("change", "onTextChange")],
    );
    input.attributes.insert(Prop::Readonly, "true".into());
    component.last_tree = Some(root_with(vec![input]));

    let theme = default_theme();
    for event in [
        ComponentInput::PointerButton {
            button: 0x110,
            x: 4.0,
            y: 4.0,
            pressed: true,
        },
        ComponentInput::Char { ch: 'A' },
        ComponentInput::TextInput { text: "bc".into() },
        ComponentInput::TextDelete {
            before_bytes: 1,
            after_bytes: 0,
        },
    ] {
        component.handle_input(&theme, 240, 160, event).unwrap();
    }

    assert_eq!(
        runtime_value(&component, "change_count"),
        Some(serde_json::json!(0))
    );
}

#[test]
fn committed_text_preserves_multiple_scalars_and_one_change_boundary() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
text_seen = ""
change_count = 0
function onTextChange(value)
    text_seen = value
    change_count = change_count + 1
end
</script>
"#,
    );
    component.last_tree = Some(root_with(vec![event_node(
        "input",
        "root/0",
        0.0,
        0.0,
        100.0,
        24.0,
        &[("change", "onTextChange")],
    )]));

    let theme = default_theme();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 4.0,
                y: 4.0,
                pressed: true,
            },
        )
        .unwrap();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::TextInput {
                text: "A🙂B".into(),
            },
        )
        .unwrap();

    assert_eq!(
        runtime_value(&component, "text_seen"),
        Some(serde_json::json!("A🙂B"))
    );
    assert_eq!(
        runtime_value(&component, "change_count"),
        Some(serde_json::json!(1))
    );
}

#[test]
fn text_input_v3_commit_and_delete_invalidate_handlerless_input() {
    for source in [
        r#"<template><box><input /></box></template>"#,
        r#"<template><box><input on:change="onChange" /></box></template>
<script lang="luau">function onChange(value) end</script>"#,
    ] {
        let mut component = test_frontend_component(source);
        let theme = default_theme();
        let extent = SurfaceExtent::unpadded(240, 160);
        let mut buffer = PixelBuffer::new(240, 160);
        component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        component.focused_key = Some("root/0/0".into());
        component.dirty = false;
        assert!(!component.wants_render());
        let edit = |commit, before_bytes| ComponentInput::TextInputEdit {
            preedit_present: false,
            preedit: None,
            preedit_cursor_begin: 0,
            preedit_cursor_end: 0,
            commit,
            before_bytes,
            after_bytes: 0,
        };
        component.handle_input(&theme, 240, 160, edit(Some("é🙂".into()), 0)).unwrap();
        assert!(component.wants_render(), "commit must invalidate text");
        component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        let input = node_by_mesh_key(component.last_tree.as_ref().unwrap(), "root/0/0");
        assert_eq!(input.attributes.get(Prop::Value).map(String::as_str), Some("é🙂"));

        component.dirty = false;
        component.handle_input(&theme, 240, 160, edit(None, "🙂".len())).unwrap();
        assert!(component.wants_render(), "deletion must invalidate text");
        component.paint_raster(&theme, extent, &mut buffer, 1.0).unwrap();
        let input = node_by_mesh_key(component.last_tree.as_ref().unwrap(), "root/0/0");
        assert_eq!(input.attributes.get(Prop::Value).map(String::as_str), Some("é"));

        component.dirty = false;
        component.handle_input(&theme, 240, 160, edit(None, 0)).unwrap();
        assert!(!component.wants_render(), "unchanged transaction should stay clean");
    }
}

#[test]
fn text_input_v3_transaction_applies_delete_and_commit_once() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
text_seen = ""
change_count = 0
function onTextChange(value)
    text_seen = value
    change_count = change_count + 1
end
</script>
"#,
    );
    component.last_tree = Some(root_with(vec![event_node(
        "input",
        "root/0",
        0.0,
        0.0,
        100.0,
        24.0,
        &[("change", "onTextChange")],
    )]));
    component.focused_key = Some("root/0".into());
    let input_id = find_node_by_key(component.last_tree.as_ref().unwrap(), "root/0")
        .unwrap()
        .id;
    component.input_values.insert(input_id, "A🙂B".into());
    component.input_cursors.insert(input_id, "A🙂".len());

    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::TextInputEdit {
                preedit_present: true,
                preedit: Some("候".into()),
                preedit_cursor_begin: 0,
                preedit_cursor_end: "候".len() as i32,
                commit: Some("é🙂".into()),
                before_bytes: "🙂".len(),
                after_bytes: "B".len(),
            },
        )
        .unwrap();

    assert_eq!(
        component.input_values.get(&input_id).map(String::as_str),
        Some("Aé🙂")
    );
    assert_eq!(component.input_cursors.get(&input_id), Some(&"Aé🙂".len()));
    assert_eq!(
        component.input_preedits.get(&input_id),
        Some(&TextPreeditState {
            text: "候".into(),
            cursor_begin: 0,
            cursor_end: "候".len() as i32,
            insert_at: "Aé🙂".len(),
        })
    );
    assert_eq!(
        runtime_value(&component, "text_seen"),
        Some(serde_json::json!("Aé🙂"))
    );
    assert_eq!(
        runtime_value(&component, "change_count"),
        Some(serde_json::json!(1))
    );

    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::TextInputEdit {
                preedit_present: true,
                preedit: None,
                preedit_cursor_begin: 0,
                preedit_cursor_end: 0,
                commit: None,
                before_bytes: 0,
                after_bytes: 0,
            },
        )
        .unwrap();

    assert!(!component.input_preedits.contains_key(&input_id));
    assert_eq!(
        component.input_values.get(&input_id).map(String::as_str),
        Some("Aé🙂")
    );
    assert_eq!(
        runtime_value(&component, "change_count"),
        Some(serde_json::json!(1))
    );
}

#[test]
fn text_input_state_uses_utf8_byte_cursor() {
    let mut component = test_frontend_component(r#"<template><box /></template>"#);
    component.last_tree = Some(root_with(vec![event_node(
        "input",
        "root/0",
        0.0,
        0.0,
        100.0,
        24.0,
        &[],
    )]));
    component.focused_key = Some("root/0".into());
    let input_id = find_node_by_key(component.last_tree.as_ref().unwrap(), "root/0")
        .unwrap()
        .id;
    component.input_values.insert(input_id, "A🙂B".into());
    component.input_cursors.insert(input_id, "A🙂".len());

    let state = component.text_input_state().expect("focused input state");
    assert!(!state.masked);
    assert_eq!(state.surrounding_text, "A🙂B");
    assert_eq!(state.cursor, "A🙂".len());
    assert_eq!(state.anchor, "A🙂".len());
}

#[test]
fn password_input_publishes_no_surrounding_text() {
    let mut component = test_frontend_component(r#"<template><box /></template>"#);
    let mut field = event_node("input", "root/0", 0.0, 0.0, 100.0, 24.0, &[]);
    field
        .attributes
        .insert(mesh_core_elements::Prop::Type, "password".into());
    component.last_tree = Some(root_with(vec![field]));
    component.focused_key = Some("root/0".into());
    let input_id = find_node_by_key(component.last_tree.as_ref().unwrap(), "root/0")
        .unwrap()
        .id;
    component.input_values.insert(input_id, "hunter2".into());
    component.input_cursors.insert(input_id, "hunter2".len());

    let state = component.text_input_state().expect("focused input state");
    assert!(state.masked, "no input method may be offered a password");
    assert_eq!(state.surrounding_text, "");
    assert_eq!((state.cursor, state.anchor), (0, 0));
}

#[test]
fn switch_change_handler_receives_boolean_on_click() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
switch_seen = false
function onSwitchChange(value)
    switch_seen = value
end
</script>
"#,
    );
    component.last_tree = Some(root_with(vec![event_node(
        "switch",
        "root/0",
        0.0,
        0.0,
        48.0,
        24.0,
        &[("change", "onSwitchChange")],
    )]));

    let theme = default_theme();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 8.0,
                y: 8.0,
                pressed: true,
            },
        )
        .unwrap();

    assert_eq!(
        runtime_value(&component, "switch_seen"),
        Some(serde_json::json!(true))
    );
}

#[test]
fn slider_release_handler_fires_once_with_current_number() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
release_count = 0
released_value = -1
function onSliderRelease(value)
    release_count = release_count + 1
    released_value = value
end
</script>
"#,
    );
    let mut slider = event_node(
        "slider",
        "root/0",
        0.0,
        0.0,
        100.0,
        20.0,
        &[("release", "onSliderRelease")],
    );
    slider.attributes.insert(Prop::Min, "0".into());
    slider.attributes.insert(Prop::Max, "1".into());
    slider.attributes.insert(Prop::Value, "0".into());
    component.last_tree = Some(root_with(vec![slider]));

    let theme = default_theme();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 10.0,
                y: 10.0,
                pressed: true,
            },
        )
        .unwrap();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerMove { x: 60.0, y: 10.0 },
        )
        .unwrap();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 60.0,
                y: 10.0,
                pressed: false,
            },
        )
        .unwrap();

    assert_eq!(runtime_number(&component, "release_count"), 1.0);
    assert!((runtime_number(&component, "released_value") - 0.6).abs() < 0.001);
}

#[test]
fn slider_keyboard_step_commits_after_change() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
changed = -1
released = -1
function onChange(value) changed = value end
function onRelease(value) released = value end
</script>
"#,
    );
    let mut slider = event_node(
        "slider",
        "root/0",
        0.0,
        0.0,
        100.0,
        20.0,
        &[("change", "onChange"), ("release", "onRelease")],
    );
    slider.attributes.insert(Prop::Min, "0".into());
    slider.attributes.insert(Prop::Max, "10".into());
    slider.attributes.insert(Prop::Step, "1".into());
    slider.attributes.insert(Prop::Value, "3".into());
    component.last_tree = Some(root_with(vec![slider]));
    component.focused_key = Some("root/0".into());
    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::KeyPressed {
                key: "ArrowRight".into(),
                modifiers: KeyModifiers::default(),
            },
        )
        .unwrap();
    assert_eq!(runtime_number(&component, "changed"), 4.0);
    assert_eq!(runtime_number(&component, "released"), 4.0);
}

#[test]
fn click_handler_keeps_current_target_position_payload() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
click_left = -1
click_bottom = -1
function onButtonClick(event)
    click_left = event.current_target.position.margin_left
    click_bottom = event.current_target.position.margin_bottom
end
</script>
"#,
    );
    component.last_tree = Some(root_with(vec![event_node(
        "button",
        "root/0",
        32.0,
        4.0,
        80.0,
        24.0,
        &[("click", "onButtonClick")],
    )]));

    let theme = default_theme();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 40.0,
                y: 10.0,
                pressed: true,
            },
        )
        .unwrap();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 40.0,
                y: 10.0,
                pressed: false,
            },
        )
        .unwrap();

    assert_eq!(runtime_number(&component, "click_left"), 32.0);
    assert_eq!(runtime_number(&component, "click_bottom"), 28.0);
}

#[test]
fn pointer_release_without_requests_still_clears_active_state() {
    let mut component =
        test_frontend_component("<template><button class=\"pressable\" /></template>");
    component.last_tree = Some(root_with(vec![event_node(
        "button",
        "root/0",
        0.0,
        0.0,
        48.0,
        24.0,
        &[],
    )]));

    let theme = default_theme();
    component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 8.0,
                y: 8.0,
                pressed: true,
            },
        )
        .unwrap();

    assert!(component.wants_render(), "press should dirty the component");
    component.dirty = false;

    let release_requests = component
        .handle_input(
            &theme,
            240,
            160,
            ComponentInput::PointerButton {
                button: 0x110,
                x: 8.0,
                y: 8.0,
                pressed: false,
            },
        )
        .unwrap();

    assert!(
        release_requests.is_empty(),
        "plain button release should not synthesize service requests"
    );
    assert!(
        component.wants_render(),
        "release must dirty the component so :active styling is cleared"
    );
    assert!(component.pointer_down_id.is_none());
    assert!(component.active_slider_id.is_none());
}

#[test]
fn handlerless_slider_drag_uses_interaction_restyle_not_script_rebuild() {
    let mut component = test_frontend_component("<template><slider /></template>");
    component.last_tree = Some(root_with(vec![event_node(
        "slider",
        "root/0",
        0.0,
        0.0,
        100.0,
        20.0,
        &[],
    )]));
    // A hand-built tree carries freshly minted node ids, not the key-derived
    // ones the retained tree assigns, so track the drag by the node's own id.
    let slider_id = component.last_tree.as_ref().unwrap().children[0].id;
    component.active_slider_id = Some(slider_id);
    component.dirty = false;
    component.dirty_types = ComponentDirtyFlags::empty();

    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::PointerMove { x: 75.0, y: 10.0 },
        )
        .unwrap();

    assert!(component.slider_values.contains_key(&slider_id));
    assert!(
        component
            .dirty_types
            .contains(ComponentDirtyFlags::INTERACTION_RESTYLE)
    );
    assert!(!component.dirty_types.contains(ComponentDirtyFlags::SCRIPT));
}

#[test]
fn slider_drag_with_change_handler_uses_narrow_script_invalidation() {
    let mut component = test_frontend_component(
        r#"
<template><slider onchange={onChange} /></template>
<script lang="luau">
value = 0
function onChange(next_value)
    value = next_value
end
</script>
"#,
    );
    component.last_tree = Some(root_with(vec![event_node(
        "slider",
        "root/0",
        0.0,
        0.0,
        100.0,
        20.0,
        &[("change", "onChange")],
    )]));
    component.active_slider_id = Some(component.last_tree.as_ref().unwrap().children[0].id);
    component.dirty = false;
    component.dirty_types = ComponentDirtyFlags::empty();

    component
        .handle_input(
            &default_theme(),
            240,
            160,
            ComponentInput::PointerMove { x: 75.0, y: 10.0 },
        )
        .unwrap();

    assert!(
        component
            .dirty_types
            .contains(ComponentDirtyFlags::SCRIPT_NARROW)
    );
    assert!(!component.dirty_types.contains(ComponentDirtyFlags::SCRIPT));
    assert_eq!(runtime_number(&component, "value"), 75.0);
}

// cargo test -p mesh-core-frontend-runtime --release -- slider_drag_handler_narrow_script_beats_full_rebuild --ignored --nocapture
#[test]
#[ignore = "release-only slider handler invalidation microbenchmark"]
fn slider_drag_handler_narrow_script_beats_full_rebuild() {
    fn slider_surface_source(rows: usize) -> String {
        let mut source = String::from(r#"<template><box><slider onchange={on_change} />"#);
        for index in 0..rows {
            source.push_str("<row><text>row ");
            source.push_str(&index.to_string());
            source.push_str("</text><box /></row>");
        }
        source.push_str(
            r#"</box></template>
<script lang="luau">
function on_change(value)
    last_value = value
end
</script>"#,
        );
        source
    }

    fn run_drag_frame(
        component: &mut FrontendSurfaceComponent,
        theme: &Theme,
        buffer: &mut PixelBuffer,
        x: f32,
        force_old_script_rebuild: bool,
    ) {
        component.active_slider_id = Some(runtime_node_id_for_key("root/0/0"));
        component
            .handle_input(theme, 640, 480, ComponentInput::PointerMove { x, y: 10.0 })
            .unwrap();
        if force_old_script_rebuild {
            component.dirty = false;
            component.dirty_types = ComponentDirtyFlags::empty();
            component.invalidate_script_state();
        }
        component
            .paint_raster(theme, SurfaceExtent::unpadded(640, 480), buffer, 1.0)
            .unwrap();
    }

    let source = slider_surface_source(96);
    let theme = default_theme();
    let mut old = test_frontend_component(&source);
    let mut new = test_frontend_component(&source);
    let mut old_buffer = PixelBuffer::new(640, 480);
    let mut new_buffer = PixelBuffer::new(640, 480);
    old.paint_raster(
        &theme,
        SurfaceExtent::unpadded(640, 480),
        &mut old_buffer,
        1.0,
    )
    .unwrap();
    new.paint_raster(
        &theme,
        SurfaceExtent::unpadded(640, 480),
        &mut new_buffer,
        1.0,
    )
    .unwrap();

    let iterations = 200;
    let old_started = std::time::Instant::now();
    for index in 0..iterations {
        run_drag_frame(
            std::hint::black_box(&mut old),
            &theme,
            &mut old_buffer,
            20.0 + (index % 100) as f32,
            true,
        );
    }
    let old_time = old_started.elapsed();

    let new_started = std::time::Instant::now();
    for index in 0..iterations {
        run_drag_frame(
            std::hint::black_box(&mut new),
            &theme,
            &mut new_buffer,
            20.0 + (index % 100) as f32,
            false,
        );
    }
    let new_time = new_started.elapsed();

    eprintln!(
        "slider handler drag repaint: script rebuild {old_time:?}; narrow script {new_time:?}; ratio {:.1}x",
        old_time.as_secs_f64() / new_time.as_secs_f64()
    );
    assert!(new_time < old_time);
}

#[test]
fn focus_handler_fires_when_node_becomes_focused() {
    let mut component = test_frontend_component(
        r#"
<template><box /></template>
<script lang="luau">
focus_count = 0
function onInputFocus()
    focus_count = focus_count + 1
end
</script>
"#,
    );
    component.last_tree = Some(root_with(vec![event_node(
        "input",
        "root/0",
        0.0,
        0.0,
        100.0,
        24.0,
        &[("focus", "onInputFocus")],
    )]));

    let theme = default_theme();
    for _ in 0..2 {
        component
            .handle_input(
                &theme,
                240,
                160,
                ComponentInput::PointerButton {
                    button: 0x110,
                    x: 8.0,
                    y: 8.0,
                    pressed: true,
                },
            )
            .unwrap();
        component
            .handle_input(
                &theme,
                240,
                160,
                ComponentInput::PointerButton {
                    button: 0x110,
                    x: 8.0,
                    y: 8.0,
                    pressed: false,
                },
            )
            .unwrap();
    }

    assert_eq!(runtime_number(&component, "focus_count"), 1.0);
}
