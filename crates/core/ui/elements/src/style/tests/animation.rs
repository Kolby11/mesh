use super::super::parse::parse_transition_properties;
use super::super::*;
use crate::tree::NodeState;
use mesh_core_component::style::{Selector, StyleRule, StyleValue};

#[test]
fn shared_animation_defaults_detach_for_local_longhands() {
    use super::super::parse::first_animation_mut;
    use std::sync::Arc;

    let first = ComputedStyle::default();
    let mut second = ComputedStyle::default();
    assert!(Arc::ptr_eq(&first.animations, &second.animations));
    assert!(Arc::ptr_eq(&first.paint_parts, &second.paint_parts));
    assert!(Arc::ptr_eq(&first.font_family, &second.font_family));
    first_animation_mut(&mut second.animations).duration_ms = 80;
    assert_eq!(first.animations[0], AnimationStyle::default());
    assert_eq!(second.animations[0].duration_ms, 80);
    let mut copy = second.clone();
    assert!(Arc::ptr_eq(&copy.animations, &second.animations));
    first_animation_mut(&mut copy.animations).name = Some("pulse".into());
    assert_eq!(second.animations[0].name, None);
    copy.animations = Arc::default();
    assert_eq!(*first_animation_mut(&mut copy.animations), AnimationStyle::default());
}

#[test]
fn transition_shorthand_parses_comma_separated_items() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "transition".to_string(),
            value: StyleValue::Literal(
                "opacity 150ms ease-in 25ms, border-color 250ms ease-out".to_string(),
            ),
        }],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.transitions[0].duration_ms, 150);
    assert_eq!(style.transitions[0].delay_ms, 25);
    assert_eq!(style.transitions[0].easing, TransitionEasing::EaseIn);
    assert!(style.transitions[0].properties.animates_opacity());
    assert!(style.transitions[1].properties.animates_border_color());
}

fn resolve_single_decl(property: &str, value: &str) -> ComputedStyle {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: property.to_string(),
            value: StyleValue::Literal(value.to_string()),
        }],
        container_query: None,
        context: None,
    }];
    resolver.resolve_node_style(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    )
}

fn resolve_transition_declarations(
    declarations: Vec<mesh_core_component::style::Declaration>,
) -> ComputedStyle {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    resolver.resolve_node_style(
        &[StyleRule {
            selector: Selector::Class("panel".to_string()),
            declarations,
            container_query: None,
            context: None,
        }],
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    )
}

fn declaration(property: &str, value: &str) -> mesh_core_component::style::Declaration {
    mesh_core_component::style::Declaration {
        property: property.to_string(),
        value: StyleValue::Literal(value.to_string()),
    }
}

#[test]
fn cached_shorthand_survives_local_longhand_and_axis_changes() {
    use super::super::parse::{apply_transition_duration_longhand, apply_transition_shorthand};
    use std::sync::Arc;

    let value = "width 120ms, opacity 240ms";
    let mut first = ComputedStyle::default();
    let mut second = ComputedStyle::default();
    apply_transition_shorthand(&mut first, value);
    apply_transition_shorthand(&mut second, value);
    assert!(Arc::ptr_eq(&first.transitions, &second.transitions));
    assert!(Arc::ptr_eq(
        first.transition_longhands.as_ref().unwrap(),
        second.transition_longhands.as_ref().unwrap(),
    ));

    crate::control_parts::transpose_for_vertical(&mut first);
    assert!(first.transitions[0].properties.height);
    assert!(second.transitions[0].properties.width);
    apply_transition_duration_longhand(&mut first, "10ms");
    assert_eq!(first.transitions[1].duration_ms, 10);
    assert_eq!(second.transitions[1].duration_ms, 240);
    apply_transition_shorthand(&mut first, value);
    assert!(Arc::ptr_eq(&first.transitions, &second.transitions));
    assert_eq!(first.transitions[0].duration_ms, 120);
}

#[test]
fn cloned_transition_sources_detach_only_on_override() {
    use super::super::parse::{apply_transition_duration_longhand, apply_transition_property_longhand};

    let original = resolve_transition_declarations(vec![
        declaration("transition", "opacity 100ms, transform 200ms"),
        declaration("transition-property", "opacity"),
    ]);
    let mut expanded = original.clone();
    assert!(std::sync::Arc::ptr_eq(&original.transitions, &expanded.transitions));
    assert!(std::sync::Arc::ptr_eq(
        original.transition_longhands.as_ref().unwrap(),
        expanded.transition_longhands.as_ref().unwrap(),
    ));
    apply_transition_property_longhand(&mut expanded, "width, height");
    assert!(!std::sync::Arc::ptr_eq(&original.transitions, &expanded.transitions));
    assert_eq!(expanded.transitions[1].duration_ms, 200);
    apply_transition_duration_longhand(&mut expanded, "50ms");
    assert_eq!(expanded.transitions[0].duration_ms, 50);
    assert_eq!(original.transitions.len(), 1);
    let mut restored = original;
    apply_transition_property_longhand(&mut restored, "opacity, transform");
    assert_eq!(restored.transitions[0].duration_ms, 100);
    assert_eq!(restored.transitions[1].duration_ms, 200);
}

#[test]
fn transition_longhands_build_independent_entries() {
    let style = resolve_transition_declarations(vec![
        declaration("transition-property", "opacity, transform"),
        declaration("transition-duration", "100ms, 250ms"),
        declaration("transition-delay", "10ms, 20ms"),
        declaration("transition-timing-function", "ease-in, ease-out"),
    ]);

    assert_eq!(style.transitions.len(), 2);
    assert_eq!(style.transitions[0].duration_ms, 100);
    assert_eq!(style.transitions[1].duration_ms, 250);
    assert_eq!(style.transitions[0].delay_ms, 10);
    assert_eq!(style.transitions[1].delay_ms, 20);
    assert_eq!(style.transitions[0].easing, TransitionEasing::EaseIn);
    assert_eq!(style.transitions[1].easing, TransitionEasing::EaseOut);
    assert!(style.transitions[0].properties.animates_opacity());
    assert!(style.transitions[1].properties.animates_transform());
}

#[test]
fn transition_longhands_repeat_short_lists_and_preserve_values_across_property_changes() {
    let style = resolve_transition_declarations(vec![
        declaration("transition-property", "opacity"),
        declaration("transition-duration", "100ms, 200ms"),
        declaration("transition-delay", "5ms"),
        declaration("transition-timing-function", "linear, ease-in, ease-out"),
        declaration("transition-property", "opacity, transform, width"),
    ]);

    assert_eq!(style.transitions.len(), 3);
    assert_eq!(
        style
            .transitions
            .iter()
            .map(|entry| entry.duration_ms)
            .collect::<Vec<_>>(),
        vec![100, 200, 100]
    );
    assert!(style.transitions.iter().all(|entry| entry.delay_ms == 5));
    assert_eq!(style.transitions[0].easing, TransitionEasing::Linear);
    assert_eq!(style.transitions[1].easing, TransitionEasing::EaseIn);
    assert_eq!(style.transitions[2].easing, TransitionEasing::EaseOut);
    assert!(style.transitions[0].properties.animates_opacity());
    assert!(style.transitions[1].properties.animates_transform());
    assert!(style.transitions[2].properties.animates_width());
}

#[test]
fn transition_shorthand_parses_steps_with_position() {
    let style = resolve_single_decl("transition", "opacity 200ms steps(4, jump-end)");
    assert_eq!(
        style.transitions[0].easing,
        TransitionEasing::Steps(4, StepPosition::JumpEnd)
    );
    assert!(style.transitions[0].properties.animates_opacity());
}

#[test]
fn transition_shorthand_parses_a_spring_among_other_items() {
    let transitions = resolve_single_decl(
        "transition",
        "transform 280ms spring(170, 20), opacity 120ms ease-in",
    )
    .transitions;
    assert_eq!(transitions.len(), 2);
    assert_eq!(transitions[0].duration_ms, 280);
    assert_eq!(transitions[0].easing, TransitionEasing::Spring(170.0, 20.0, 1.0));
    assert_eq!(transitions[1].easing, TransitionEasing::EaseIn);
}

#[test]
fn transition_shorthand_parses_step_end_keyword() {
    let style = resolve_single_decl("transition", "transform 100ms step-start");
    assert_eq!(
        style.transitions[0].easing,
        TransitionEasing::Steps(1, StepPosition::JumpStart)
    );
}

#[test]
fn transition_shorthand_selects_the_same_properties_as_the_longhand() {
    for name in ["padding-left", "row-gap", "margin-top", "border-top-width", "font"] {
        let shorthand = resolve_single_decl("transition", &format!("{name} 120ms linear"));
        assert_eq!(
            shorthand.transitions[0].properties,
            parse_transition_properties(name),
            "{name}"
        );
        assert!(!shorthand.transitions[0].properties.is_empty(), "{name}");
    }
}

#[test]
fn transition_lists_keep_icon_axes_independent_and_paint_only() {
    let axes = [
        "--icon-fill",
        "--icon-weight",
        "--icon-grade",
        "--icon-optical-size",
    ];
    let mut seen = TransitionProperties::none();
    let longhand = resolve_single_decl("transition-property", &axes.join(", "));
    assert_eq!(longhand.transitions.len(), axes.len());
    for (index, axis) in axes.into_iter().enumerate() {
        let shorthand = resolve_single_decl("transition", &format!("{axis} 120ms linear"));
        let properties = shorthand.transitions[0].properties;
        assert_eq!(properties, longhand.transitions[index].properties);
        assert_eq!(
            properties.animation_bucket(),
            AnimationPropertyBucket::PaintOnly
        );
        assert!(seen.intersection(properties).is_empty());
        assert_eq!(
            TransitionProperties::all().intersection(properties),
            properties
        );
        seen = seen.union(properties);
    }
}

#[test]
fn animation_shorthand_parses_steps_with_inner_space() {
    let style = resolve_single_decl("animation", "pulse 1s steps(3, jump-none) infinite");
    assert_eq!(
        style.animations[0].easing,
        TransitionEasing::Steps(3, StepPosition::JumpNone)
    );
    assert_eq!(style.animations[0].name.as_deref(), Some("pulse"));
    assert_eq!(style.animations[0].duration_ms, 1000);
}

#[test]
fn animation_shorthand_reads_unitless_duration_tokens_as_times() {
    let mut theme = mesh_core_theme::default_theme();
    theme.tokens_mut().insert(
        "animation.duration.extra-long".into(),
        mesh_core_theme::TokenValue::Number(500.0),
    );
    let resolver = StyleResolver::new(&theme);
    let resolve = |declarations: &[(&str, &str)]| {
        let rules = [StyleRule {
            selector: Selector::Class("panel".to_string()),
            declarations: declarations
                .iter()
                .map(|(property, value)| declaration(property, value))
                .collect(),
            container_query: None,
            context: None,
        }];
        let style = resolver.resolve_node_style(
            &rules,
            "box",
            &["panel".to_string()],
            None,
            StyleContext::default(),
            NodeState::default(),
        );
        let animation = &style.animations[0];
        (
            animation.duration_ms,
            animation.delay_ms,
            animation.iteration_count,
        )
    };
    let once = AnimationIterationCount::Number(1);
    let token = "var(--animation-duration-extra-long)";
    assert_eq!(
        resolve(&[("animation", &format!("pulse {token} ease-out 40ms both"))]),
        (500, 40, once)
    );
    assert_eq!(
        resolve(&[("--enter", token), ("animation", "pulse var(--enter) both")]),
        (500, 0, once),
        "through another variable"
    );
    assert_eq!(
        resolve(&[
            ("--animation-duration-extra-long", "80"),
            ("animation", &format!("pulse {token} both")),
        ]),
        (80, 0, once),
        "overridden on the node"
    );
    assert_eq!(
        resolve(&[("--pulses", "3"), ("animation", "pulse 1s var(--pulses)")]),
        (1000, 0, AnimationIterationCount::Number(3)),
        "other numbers stay iteration counts"
    );
}

#[test]
fn transition_property_supports_phase_8_visual_properties() {
    let properties = parse_transition_properties(
        "all, opacity, background, background-color, color, border-color, border-radius",
    );

    assert!(properties.animates_opacity());
    assert!(properties.animates_background_color());
    assert!(properties.animates_border_color());
    assert!(properties.animates_color());
    assert!(properties.animates_border_radius());
}

#[test]
fn animation_property_bucket_classifies_paint_only_properties() {
    for (name, properties) in [
        (
            "opacity",
            TransitionProperties {
                opacity: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "background-color",
            TransitionProperties {
                background_color: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "border-color",
            TransitionProperties {
                border_color: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "color",
            TransitionProperties {
                color: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "border-radius",
            TransitionProperties {
                border_radius: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "transform",
            TransitionProperties {
                transform: true,
                ..TransitionProperties::none()
            },
        ),
    ] {
        assert_eq!(
            properties.animation_bucket(),
            AnimationPropertyBucket::PaintOnly,
            "{name}"
        );
        assert!(properties.has_paint_only_animation(), "{name}");
    }
}

#[test]
fn animation_property_bucket_classifies_layer_effect_properties() {
    for (name, properties) in [
        (
            "box-shadow",
            TransitionProperties {
                box_shadow: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "filter",
            TransitionProperties {
                filter: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "backdrop-filter",
            TransitionProperties {
                backdrop_filter: true,
                ..TransitionProperties::none()
            },
        ),
    ] {
        assert_eq!(
            properties.animation_bucket(),
            AnimationPropertyBucket::LayerEffect,
            "{name}"
        );
        assert!(properties.has_layer_effect_animation(), "{name}");
    }
}

#[test]
fn animation_property_bucket_classifies_layout_affecting_properties() {
    for (name, properties) in [
        (
            "border-width",
            TransitionProperties {
                border_width: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "width",
            TransitionProperties {
                width: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "height",
            TransitionProperties {
                height: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "padding",
            TransitionProperties {
                padding: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "font-size",
            TransitionProperties {
                font_size: true,
                ..TransitionProperties::none()
            },
        ),
        (
            "inset-left",
            TransitionProperties {
                inset_left: true,
                ..TransitionProperties::none()
            },
        ),
    ] {
        assert_eq!(
            properties.animation_bucket(),
            AnimationPropertyBucket::LayoutAffecting,
            "{name}"
        );
        assert!(properties.has_layout_affecting_animation(), "{name}");
    }
}

#[test]
fn animation_property_bucket_treats_all_as_layout_affecting() {
    let properties = TransitionProperties::all();

    assert_eq!(
        properties.animation_bucket(),
        AnimationPropertyBucket::LayoutAffecting
    );
    assert!(properties.has_layout_affecting_animation());
}

#[test]
fn animation_longhands_store_metadata_only() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![
            mesh_core_component::style::Declaration {
                property: "animation-name".to_string(),
                value: StyleValue::Literal("pulse".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "animation-duration".to_string(),
                value: StyleValue::Literal("320ms".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "animation-delay".to_string(),
                value: StyleValue::Literal("40ms".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "animation-timing-function".to_string(),
                value: StyleValue::Literal("ease-in-out".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "animation-iteration-count".to_string(),
                value: StyleValue::Literal("infinite".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "animation-direction".to_string(),
                value: StyleValue::Literal("alternate".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "animation-fill-mode".to_string(),
                value: StyleValue::Literal("both".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "animation-play-state".to_string(),
                value: StyleValue::Literal("paused".to_string()),
            },
        ],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.animations[0].name.as_deref(), Some("pulse"));
    assert_eq!(style.animations[0].duration_ms, 320);
    assert_eq!(style.animations[0].delay_ms, 40);
    assert_eq!(style.animations[0].easing, TransitionEasing::EaseInOut);
    assert_eq!(
        style.animations[0].iteration_count,
        AnimationIterationCount::Infinite
    );
    assert_eq!(style.animations[0].direction, AnimationDirection::Alternate);
    assert_eq!(style.animations[0].fill_mode, AnimationFillMode::Both);
    assert_eq!(style.animations[0].play_state, AnimationPlayState::Paused);
}

#[test]
fn animation_shorthand_stores_metadata_only() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "animation".to_string(),
            value: StyleValue::Literal(
                "pulse 250ms ease-in-out 50ms 2 alternate both paused".to_string(),
            ),
        }],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.animations[0].name.as_deref(), Some("pulse"));
    assert_eq!(style.animations[0].duration_ms, 250);
    assert_eq!(style.animations[0].delay_ms, 50);
    assert_eq!(style.animations[0].easing, TransitionEasing::EaseInOut);
    assert_eq!(
        style.animations[0].iteration_count,
        AnimationIterationCount::Number(2)
    );
    assert_eq!(style.animations[0].direction, AnimationDirection::Alternate);
    assert_eq!(style.animations[0].fill_mode, AnimationFillMode::Both);
    assert_eq!(style.animations[0].play_state, AnimationPlayState::Paused);
}

#[test]
fn shell_card_css_subset_resolves_for_layout() {
    use mesh_core_component::parser::parse_component;

    let source = r#"
<template><box /></template>
<style>
.shell-card {
--pad: var(--spacing-md);
padding: var(--pad);
margin: 4px 8px;
border: 1px solid var(--color-outline);
display: flex;
flex-direction: column;
gap: 6px;
position: relative;
overflow: hidden;
mix-blend-mode: multiply;
}
</style>
"#;
    let file = parse_component(source).unwrap();
    let rules = file.style.unwrap().rules;

    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["shell-card".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.padding, Edges::all(16.0));
    assert_eq!(style.margin.top, 4.0);
    assert_eq!(style.margin.right, 8.0);
    assert_eq!(style.margin.bottom, 4.0);
    assert_eq!(style.margin.left, 8.0);
    assert_eq!(style.border_width, Edges::all(1.0));
    assert_eq!(style.border_color.top.a, 255);
    assert_eq!(style.direction, FlexDirection::Column);
    assert_eq!(style.gap, 6.0);
    assert_eq!(style.position, Position::Relative);
    assert_eq!(style.overflow_x, Overflow::Hidden);
    assert_eq!(style.overflow_y, Overflow::Hidden);
    assert_eq!(style.mix_blend_mode, BlendMode::Multiply);
}

#[test]
fn transition_property_set_operations_expand_the_all_shorthand() {
    let colour = TransitionProperties {
        color: true,
        ..TransitionProperties::none()
    };
    let transform = TransitionProperties {
        transform: true,
        ..TransitionProperties::none()
    };

    assert!(TransitionProperties::none().is_empty());
    assert!(!colour.is_empty());
    assert!(!TransitionProperties::all().is_empty());

    let both = colour.union(transform);
    assert!(both.animates_color());
    assert!(both.animates_transform());
    assert!(!both.animates_opacity());

    // An entry that shares its only property with a later one runs nothing.
    assert!(colour.difference(colour).is_empty());

    // `all` is expanded before the subtraction, so removing one property leaves
    // the rest rather than the shorthand re-enabling it.
    let all_but_colour = TransitionProperties::all().difference(colour);
    assert!(!all_but_colour.animates_color());
    assert!(all_but_colour.animates_opacity());
    assert!(all_but_colour.animates_transform());

    // A later `all` claims everything, leaving nothing for earlier entries.
    assert!(both.difference(TransitionProperties::all()).is_empty());
}

#[test]
fn border_radius_shorthand_mixes_variables_and_literals() {
    use mesh_core_component::parser::parse_component;

    let source = r#"
<template><box /></template>
<style>
.sidebar { border-radius: var(--radius-lg) 0 0 var(--radius-lg); }
</style>
"#;
    let rules = parse_component(source).unwrap().style.unwrap().rules;
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["sidebar".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert!(style.border_radius.top_left > 0.0);
    assert_eq!(style.border_radius.top_right, 0.0);
    assert_eq!(style.border_radius.bottom_right, 0.0);
    assert_eq!(style.border_radius.bottom_left, style.border_radius.top_left);
}
