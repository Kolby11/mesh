use super::super::*;
use super::common::*;
use crate::tree::NodeState;
use mesh_core_component::style::StyleValue;

#[test]
fn resolves_prop_reference_from_resolver_props() {
    use mesh_core_component::style::prop_variable_key;
    let theme = mesh_core_theme::default_theme();
    let mut props = std::collections::HashMap::default();
    props.insert(
        prop_variable_key("track_width"),
        StyleValue::Literal("20px".to_string()),
    );
    let resolver = StyleResolver::new(&theme).with_props(props);
    let rules = parse_fixture_style(
        r#"
<props>
{ track_width = { type = "size", default = "32px" }, }
</props>
<style>
.slider { width: prop(track_width); }
</style>
"#,
    );
    let (style, diagnostics) = resolve_class(&resolver, &rules, "slider");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.width, crate::Dimension::Px(20.0));
}

#[test]
fn unresolved_prop_reference_is_empty() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        r#"
<props>
{ track_width = { type = "size", default = "32px" }, }
</props>
<style>
.slider { width: prop(track_width); }
</style>
"#,
    );
    let (style, _) = resolve_class(&resolver, &rules, "slider");
    // No props attached → prop() resolves to empty → 0px (not the 20px above).
    // In practice every declared prop carries a default, so the resolver always
    // seeds a value; this only covers the unseeded edge.
    assert_eq!(style.width, crate::Dimension::Px(0.0));
}

#[test]
fn pack_qualified_font_family_uses_runtime_theme_binding() {
    let mut theme = mesh_core_theme::default_theme();
    theme.set_token(
        "mesh.font.default.body",
        mesh_core_theme::TokenValue::String("Inter".into()),
        mesh_core_theme::ThemeProvenance::BaseRecovery,
    );
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        r#"
<style>
.text { font-family: default/body; }
</style>
"#,
    );
    let (style, diagnostics) = resolve_class(&resolver, &rules, "text");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(&*style.font_family, "Inter");
}

#[test]
fn indexed_module_style_resolution_matches_non_indexed_resolution() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        r#"
<style>
box { width: 10px; }
.card { height: 20px; }
box.card { padding: 3px; }
</style>
"#,
    );
    let classes = vec!["card".to_string()];
    let index = StyleRuleIndex::new(&rules);

    let expected = resolver.resolve_node_style_for_module(
        &rules,
        "box",
        &classes,
        None,
        StyleContext::default(),
        NodeState::default(),
        Some("@mesh/test"),
    );
    let actual = resolver.resolve_node_style_for_module_indexed(
        &rules,
        &index,
        "box",
        &classes,
        None,
        StyleContext::default(),
        NodeState::default(),
        Some("@mesh/test"),
    );

    assert_eq!(actual.width, expected.width);
    assert_eq!(actual.height, expected.height);
    assert_eq!(actual.padding.left, expected.padding.left);
}

#[test]
fn resolves_surface_exclusive_zone_as_a_root_css_policy() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        r#"
<style>
.panel { exclusive-zone: none; }
</style>
"#,
    );

    let (style, diagnostics) = resolve_class(&resolver, &rules, "panel");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.surface_exclusive_zone, SurfaceExclusiveZone::None);
}

#[test]
fn parse_hex_colors() {
    assert_eq!(
        Color::from_hex("#fff"),
        Some(Color {
            r: 255,
            g: 255,
            b: 255,
            a: 255
        })
    );
    assert_eq!(
        Color::from_hex("#6750A4"),
        Some(Color {
            r: 103,
            g: 80,
            b: 164,
            a: 255
        })
    );
    assert_eq!(
        Color::from_hex("#00000080"),
        Some(Color {
            r: 0,
            g: 0,
            b: 0,
            a: 128
        })
    );
    assert_eq!(Color::from_hex("invalid"), None);
}

#[test]
fn parse_css_rgb_colors_used_by_runtime_props() {
    assert_eq!(
        Color::from_css("rgba(1, 2, 3, 0.5)"),
        Some(Color {
            r: 1,
            g: 2,
            b: 3,
            a: 128,
        })
    );
    assert_eq!(
        Color::from_css("rgb(100%, 0%, 50%)"),
        Some(Color {
            r: 255,
            g: 0,
            b: 128,
            a: 255,
        })
    );
}

#[test]
fn resolve_theme_var() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let value = StyleValue::Var("--color-primary".to_string());
    let resolved = resolver.resolve_value(&value);
    assert_eq!(Color::from_hex(&resolved), Color::from_hex("#E0AF68"));
}

#[test]
fn supported_css_properties_cover_phase_8_contract() {
    for property in [
        "background",
        "background-color",
        "color",
        "border",
        "border-color",
        "border-width",
        "border-radius",
        "display",
        "visibility",
        "opacity",
        "overflow",
        "overflow-x",
        "overflow-y",
        "width",
        "height",
        "min-width",
        "max-width",
        "min-height",
        "max-height",
        "padding",
        "padding-inline",
        "padding-block",
        "margin",
        "margin-inline",
        "margin-block",
        "font",
        "font-family",
        "font-size",
        "font-weight",
        "font-style",
        "line-height",
        "letter-spacing",
        "text-align",
        "text-overflow",
        "white-space",
        "direction",
        "flex",
        "flex-direction",
        "flex-wrap",
        "flex-grow",
        "flex-shrink",
        "flex-basis",
        "justify-content",
        "align-items",
        "align-self",
        "align-content",
        "gap",
        "row-gap",
        "column-gap",
        "position",
        "exclusive-zone",
        "z-index",
        "inset",
        "top",
        "right",
        "bottom",
        "left",
        "transition",
        "transition-property",
        "transition-duration",
        "transition-delay",
        "transition-timing-function",
        "background-image",
        "box-shadow",
        "filter",
        "backdrop-filter",
        "animation",
        "animation-name",
        "animation-duration",
        "animation-delay",
        "animation-timing-function",
        "animation-iteration-count",
        "animation-direction",
        "animation-fill-mode",
        "animation-play-state",
    ] {
        assert!(is_supported_css_property(property), "{property}");
    }
    assert!(is_supported_css_property("--local-token"));
    assert!(!is_supported_css_property("grid-template-columns"));
    assert!(is_supported_css_property("transform"));
}

#[test]
fn style_profile_matrix_classifies_supported_visual_properties() {
    for (property, expected_status) in [
        ("background-color", StyleProfileStatus::Implemented),
        ("width", StyleProfileStatus::Implemented),
        ("padding", StyleProfileStatus::Implemented),
        ("border-width", StyleProfileStatus::Implemented),
        ("border-radius", StyleProfileStatus::Implemented),
        ("opacity", StyleProfileStatus::Implemented),
        ("transform", StyleProfileStatus::Implemented),
        ("background-image", StyleProfileStatus::Implemented),
        ("box-shadow", StyleProfileStatus::Implemented),
        ("filter", StyleProfileStatus::Implemented),
        ("display", StyleProfileStatus::Implemented),
        ("font-size", StyleProfileStatus::Implemented),
        ("animation-duration", StyleProfileStatus::Implemented),
        ("transition-property", StyleProfileStatus::Implemented),
        ("exclusive-zone", StyleProfileStatus::Implemented),
        ("open-origin", StyleProfileStatus::Implemented),
    ] {
        assert_eq!(
            style_profile_status(property),
            Some(expected_status),
            "{property}"
        );
    }
}

#[test]
fn style_profile_matrix_matches_supported_css_properties() {
    for property in supported_css_properties() {
        if property.starts_with("--") {
            continue;
        }

        assert!(
            style_profile_status(property).is_some(),
            "missing style profile row for {property}"
        );
    }
}

#[test]
fn style_profile_marks_browser_css_out_of_scope() {
    for property in [
        "grid-template-columns",
        "float",
        "container-type",
        "text-wrap",
    ] {
        assert_eq!(
            style_profile_status(property),
            Some(StyleProfileStatus::OutOfScope),
            "{property}"
        );
        assert!(
            !is_supported_css_property(property),
            "{property} must not be accepted as implemented shell CSS"
        );
    }
}

#[test]
fn keyframe_property_helper_accepts_transition_safe_properties() {
    for property in [
        "opacity",
        "transform",
        "border-radius",
        "padding",
        "font-size",
        "inset",
        "box-shadow",
        "filter",
        "backdrop-filter",
    ] {
        assert!(is_transition_safe_keyframe_property(property), "{property}");
    }
}

#[test]
fn keyframe_property_helper_rejects_unsupported_properties() {
    for property in ["grid-template-columns", "display"] {
        assert!(
            !is_transition_safe_keyframe_property(property),
            "{property}"
        );
    }
}

#[test]
fn backdrop_filter_parses_blur_refraction_and_dispersion() {
    let filter =
        parse::parse_backdrop_filter("blur(12px) refract(24px 18px) dispersion(2px) grain(0.12)");
    assert_eq!(filter.blur_radius, 12.0);
    assert_eq!(filter.grain, 0.12);
    assert!(filter.has_refraction());
    assert_eq!(
        (filter.refract_depth, filter.refract_edge, filter.dispersion),
        (24.0, 18.0, 2.0)
    );
    assert_eq!(filter.refract_curve, VisualFilter::SQUIRCLE);
    let round = parse::parse_backdrop_filter("refract(24px 18px circle)");
    assert_eq!(
        (round.refract_depth, round.refract_edge, round.refract_curve),
        (24.0, 18.0, VisualFilter::CIRCLE)
    );
    let single = parse::parse_backdrop_filter("refract(12px squircle)");
    assert_eq!(
        (single.refract_depth, single.refract_edge, single.refract_curve),
        (12.0, 12.0, VisualFilter::SQUIRCLE)
    );

    assert_eq!(
        parse::parse_backdrop_filter("refract(10px circle) reflection(0.7)").reflection,
        0.7
    );
    assert_eq!(parse::parse_backdrop_filter("reflection(3)").reflection, 1.0);
    assert!(parse::parse_backdrop_filter("reflection(2px)").is_none());

    let toned = parse::parse_backdrop_filter("blur(12px) saturate(1.8) brightness(90%)");
    assert_eq!(toned.blur_radius, 12.0);
    assert_eq!((toned.saturate, toned.brightness), (Some(1.8), Some(0.9)));
    assert_eq!(toned.declared_tone(), Some((1.8, 0.9)));
    assert_eq!(
        parse::parse_backdrop_filter("blur(4px) saturate(0)").declared_tone(),
        Some((0.0, 1.0))
    );
    assert_eq!(parse::parse_backdrop_filter("blur(4px)").declared_tone(), None);
    assert_eq!(
        parse::parse_backdrop_filter("blur(4px) saturate(4000%)").saturate,
        Some(8.0)
    );
    for rejected in ["blur(4px) saturate(-1)", "blur(4px) brightness(bright)", "blur(4px) saturate()"] {
        assert_eq!(parse::parse_backdrop_filter(rejected), VisualFilter::NONE, "{rejected}");
    }

    let plain = parse::parse_backdrop_filter("refract(0px 0px)");
    assert!(
        plain.has_refraction(),
        "refract(0 0) still samples the backdrop source"
    );
    assert!(!plain.is_none());

    assert!(!parse::parse_backdrop_filter("blur(8px)").has_refraction());
    assert_eq!(parse::parse_backdrop_filter("grain(2)").grain, 1.0);
    assert!(!parse::parse_backdrop_filter("grain(0.1)").is_none());
    assert!(parse::parse_backdrop_filter("grain(NaN)").is_none());
    assert!(parse::parse_backdrop_filter("grain(1px)").is_none());
    assert!(parse::parse_backdrop_filter("blur(8px) wobble(2px)").is_none());
    assert!(
        !parse::parse_filter("refract(20px)").has_refraction(),
        "`filter` has no backdrop to refract"
    );
}

#[test]
fn transform_functions_resolve_nested_motion_tokens() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        r#"
<style>
.press { transform: scale(var(--animation-scale-press)); }
.lift { --lift: -3px; transform: translateY(var(--lift)); }
</style>
"#,
    );
    let (press, diagnostics) = resolve_class(&resolver, &rules, "press");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert!(
        press.transform.scale_x > 0.5 && press.transform.scale_x < 1.0,
        "--animation-scale-press resolved inside scale(): {}",
        press.transform.scale_x
    );
    let (lift, _) = resolve_class(&resolver, &rules, "lift");
    assert_eq!(lift.transform.translate_y, -3.0);
}

#[test]
fn corner_shape_shorthand_and_longhands_resolve_per_corner() {
    let source = r#"
<template><box /></template>
<style>
.foot { corner-shape: scoop round; }
.foot.left { corner-bottom-right-shape: scoop; corner-top-right-shape: bevel; }
</style>
"#;
    let rules = mesh_core_component::parse_component(source)
        .unwrap()
        .style
        .unwrap()
        .rules;
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["foot".to_string(), "left".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(
        style.corner_shape,
        CornerShapes {
            top_left: CornerShape::Scoop,
            top_right: CornerShape::Round,
            bottom_right: CornerShape::Scoop,
            bottom_left: CornerShape::Round,
        },
        "two values expand like border-radius; unsupported keywords are round"
    );
    assert!(!style.corner_shape.scoops(Corners::zero()));
    assert_eq!(
        style.corner_shape.round_radii(Corners::all(8.0)),
        Corners {
            top_left: 0.0,
            top_right: 8.0,
            bottom_right: 0.0,
            bottom_left: 8.0,
        }
    );
}

#[test]
fn row_and_column_gaps_resolve_independently_and_shorthand_resets_them() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    for (css, expected) in [
        ("gap: 8px 12px", (8.0, None, Some(12.0))),
        (
            "--gaps: 8px 12px; gap: var(--gaps)",
            (8.0, None, Some(12.0)),
        ),
        (
            "gap: 4px; row-gap: 8px; column-gap: 12px",
            (4.0, Some(8.0), Some(12.0)),
        ),
        (
            "row-gap: 8px; column-gap: 12px; gap: 4px",
            (4.0, None, None),
        ),
        (
            "--row: 8px; --column: 12px; row-gap: var(--row); column-gap: var(--column)",
            (0.0, Some(8.0), Some(12.0)),
        ),
    ] {
        let rules = parse_fixture_style(&format!("<style>.proof {{ {css}; }}</style>"));
        let (style, diagnostics) = resolve_class(&resolver, &rules, "proof");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!((style.gap, style.row_gap, style.column_gap), expected);
    }
}

#[test]
fn em_gaps_resolve_against_the_final_font_size() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    for (css, expected) in [
        ("font-size: 20px; gap: 0.5em", (Some(10.0), Some(10.0))),
        ("gap: 0.5em; font-size: 20px", (Some(10.0), Some(10.0))),
        ("font-size: 20px; gap: 1em 4px", (Some(20.0), Some(4.0))),
        ("font-size: 20px; gap: 4px 1em", (None, Some(20.0))),
        ("font-size: 10px; column-gap: 1.5em", (None, Some(15.0))),
        ("font-size: 10px; row-gap: 2em", (Some(20.0), None)),
        (
            "font-size: 10px; --space: 0.5em; column-gap: var(--space)",
            (None, Some(5.0)),
        ),
        ("font-size: 10px; column-gap: 2em; column-gap: 3px", (None, Some(3.0))),
        ("font-size: 10px; gap: 2em; gap: 3px", (None, None)),
    ] {
        let rules = parse_fixture_style(&format!("<style>.proof {{ {css}; }}</style>"));
        let (style, diagnostics) = resolve_class(&resolver, &rules, "proof");
        assert!(diagnostics.is_empty(), "{css}: {diagnostics:?}");
        assert_eq!((style.row_gap, style.column_gap), expected, "{css}");
    }
}

#[test]
fn font_relative_lengths_resolve_against_the_final_font() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let px = Dimension::Px;
    for (css, max_width, height, letter_spacing) in [
        (
            "max-width: 60ch; font-size: 20px",
            px(600.0),
            Dimension::Fit,
            0.0,
        ),
        (
            "font-size: 20px; max-width: 60ch; max-width: 80px",
            px(80.0),
            Dimension::Fit,
            0.0,
        ),
        (
            "font-size: 20px; max-width: 80px; max-width: 60ch",
            px(600.0),
            Dimension::Fit,
            0.0,
        ),
        (
            "font-size: 20px; --measure: 30ch; max-width: var(--measure)",
            px(300.0),
            Dimension::Fit,
            0.0,
        ),
        (
            "font-size: 20px; height: 3ex; max-width: 2em",
            px(40.0),
            px(30.0),
            0.0,
        ),
        (
            "letter-spacing: 0.1em; font-size: 20px",
            Dimension::Auto,
            Dimension::Fit,
            2.0,
        ),
        (
            "font-size: 20px; letter-spacing: 0.1em; letter-spacing: 3px",
            Dimension::Auto,
            Dimension::Fit,
            3.0,
        ),
        (
            "font-size: 20px; letter-spacing: 0.1em; letter-spacing: normal",
            Dimension::Auto,
            Dimension::Fit,
            0.0,
        ),
        // Without a font to ask, the x-height is taken as half the size.
        (
            "font-size: 20px; font-size-adjust: 0.6; max-width: 10ch; height: 1ex",
            px(120.0),
            px(12.0),
            0.0,
        ),
    ] {
        let rules = parse_fixture_style(&format!("<style>.proof {{ {css}; }}</style>"));
        let (style, diagnostics) = resolve_class(&resolver, &rules, "proof");
        assert!(diagnostics.is_empty(), "{css}: {diagnostics:?}");
        assert_eq!(
            (style.max_width, style.height),
            (max_width, height),
            "{css}"
        );
        assert!(
            (style.letter_spacing - letter_spacing).abs() < 0.001,
            "{css}"
        );
    }
}

#[test]
fn font_relative_lengths_follow_scale_and_inherit_as_css_does() {
    let mut theme = mesh_core_theme::default_theme();
    theme.set_ui_scale(1.5);
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.parent { font-size: 20px; letter-spacing: 0.1em; font-size-adjust: 0.6; } .child { max-width: 10ch; } .big { font-size: 40px; }</style>",
    );
    let node = |id, class: &str| {
        let mut node = crate::tree::WidgetNode::new("text");
        node.id = id;
        node.attributes.insert(crate::Prop::Class, class.into());
        node
    };
    let mut root = node(1, "parent");
    root.children.push(node(2, "child"));
    root.children.push(node(3, "child big"));
    resolver.restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
    let [child, big] = &root.children[..] else {
        unreachable!()
    };
    assert_eq!(child.computed_style.max_width, Dimension::Px(180.0));
    assert_eq!(big.computed_style.max_width, Dimension::Px(360.0));
    for child in [child, big] {
        assert_eq!(child.computed_style.font_size_adjust, Some(0.6));
        assert!(
            (child.computed_style.letter_spacing - 3.0).abs() < 0.001,
            "children inherit the computed length, not the em"
        );
    }

    let mut rescaled = child.computed_style.clone();
    rescaled.rescale_text(2.0);
    assert_eq!(rescaled.max_width, Dimension::Px(360.0));
}

#[test]
fn em_gaps_follow_shell_and_text_scale_through_the_font_size() {
    let mut theme = mesh_core_theme::default_theme();
    theme.set_ui_scale(1.5);
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style("<style>.proof { font-size: 20px; gap: 0.5em; }</style>");
    let (style, _) = resolve_class(&resolver, &rules, "proof");
    assert_eq!(style.font_size, 30.0);
    assert_eq!((style.row_gap, style.column_gap), (Some(15.0), Some(15.0)));
    let mut rescaled = style.clone();
    rescaled.rescale_text(2.0);
    assert_eq!(rescaled.column_gap, Some(rescaled.font_size * 0.5));
}

#[test]
fn em_gaps_use_the_inherited_font_size_and_follow_its_changes() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.parent { font-size: 20px; } .parent:hover { font-size: 30px; } .child { column-gap: 0.5em; }</style>",
    );
    let mut root = crate::tree::WidgetNode::new("row");
    root.id = 1;
    root.attributes.insert(crate::Prop::Class, "parent".into());
    let mut child = crate::tree::WidgetNode::new("row");
    child.id = 2;
    child.attributes.insert(crate::Prop::Class, "child".into());
    root.children.push(child);

    resolver.restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
    assert_eq!(root.children[0].computed_style.font_size, 20.0);
    assert_eq!(root.children[0].computed_style.column_gap, Some(10.0));

    root.state.set(NodeState::HOVERED, true);
    resolver.restyle_subtree_for_ids(
        &mut root,
        &rules,
        StyleContext::default(),
        &std::collections::HashSet::from([1]),
    );
    assert_eq!(root.children[0].computed_style.column_gap, Some(15.0));
}

#[test]
fn current_color_resolves_against_the_final_color() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.proof { background-color: currentColor; \
         border: 2px solid currentcolor; border-left-color: #0000ff; outline: 1px solid; \
         color: #ff0000; }
         .mixed { --ring: currentColor; color: #00ff00; border-color: currentColor #000000; outline-color: var(--ring); }
         .fixed { border: 1px solid currentColor; outline: 1px solid currentColor; \
         border-color: #000000; outline-color: #000000; background: currentColor; \
         background-color: #000000; color: #ff0000; }</style>",
    );
    let red = Color::from_hex("#ff0000").unwrap();
    let green = Color::from_hex("#00ff00").unwrap();
    let blue = Color::from_hex("#0000ff").unwrap();

    let (style, diagnostics) = resolve_class(&resolver, &rules, "proof");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.background_color, red);
    assert_eq!(style.border_color.sides(), [red, red, red, blue]);
    assert_eq!(style.outline.color, red);

    let (style, _) = resolve_class(&resolver, &rules, "mixed");
    assert_eq!(style.border_color.sides(), [green, Color::BLACK, green, Color::BLACK]);
    assert_eq!(style.outline.color, green);

    let (style, _) = resolve_class(&resolver, &rules, "fixed");
    assert_eq!(style.border_color.sides(), [Color::BLACK; 4]);
    assert_eq!(style.outline.color, Color::BLACK);
    assert_eq!(style.background_color, Color::BLACK);
    assert_eq!(style.current_color, crate::style::CurrentColorUses::default());
}

#[test]
fn current_color_uses_the_inherited_color_and_follows_its_changes() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.parent { color: #ff0000; } .parent:hover { color: #0000ff; } \
         .child { border: 1px solid currentColor; }</style>",
    );
    let mut root = crate::tree::WidgetNode::new("row");
    root.id = 1;
    root.attributes.insert(crate::Prop::Class, "parent".into());
    let mut child = crate::tree::WidgetNode::new("row");
    child.id = 2;
    child.attributes.insert(crate::Prop::Class, "child".into());
    root.children.push(child);

    resolver.restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
    let red = Color::from_hex("#ff0000").unwrap();
    assert_eq!(root.children[0].computed_style.border_color.sides(), [red; 4]);

    root.state.set(NodeState::HOVERED, true);
    resolver.restyle_subtree_for_ids(
        &mut root,
        &rules,
        StyleContext::default(),
        &std::collections::HashSet::from([1]),
    );
    let blue = Color::from_hex("#0000ff").unwrap();
    assert_eq!(root.children[0].computed_style.border_color.sides(), [blue; 4]);
}

fn current_color_tree(rules: &str, child_class: &str) -> (crate::tree::WidgetNode, Vec<mesh_core_component::style::StyleRule>) {
    let rules = parse_fixture_style(rules);
    let mut root = crate::tree::WidgetNode::new("row");
    root.id = 1;
    root.attributes.insert(crate::Prop::Class, "parent".into());
    let mut child = crate::tree::WidgetNode::new("row");
    child.id = 2;
    child.attributes.insert(crate::Prop::Class, child_class.into());
    root.children.push(child);
    (root, rules)
}

fn hover_parent(resolver: &StyleResolver, root: &mut crate::tree::WidgetNode, rules: &[mesh_core_component::style::StyleRule]) {
    root.state.set(NodeState::HOVERED, true);
    resolver.restyle_subtree_for_ids(
        root,
        rules,
        StyleContext::default(),
        &std::collections::HashSet::from([1]),
    );
}

#[test]
fn box_shadow_layers_follow_current_color() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.proof { --glow: currentColor; color: #ff0000; \
         box-shadow: 0 1px 2px currentColor, 0 0 4px #000000, inset 0 0 3px var(--glow); }
         .reset { box-shadow: 0 0 2px currentColor; box-shadow: 0 0 2px #00ff00; color: #ff0000; }
         .omitted { color: #ff0000; box-shadow: 0 0 2px, 1px 1px currentColor; }</style>",
    );
    let red = Color::from_hex("#ff0000").unwrap();
    let (style, diagnostics) = resolve_class(&resolver, &rules, "proof");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.box_shadow.color, red);
    assert_eq!(style.box_shadow.blur_radius, 2.0);
    assert_eq!(style.additional_box_shadows[0].color, Color::BLACK);
    assert_eq!(style.additional_box_shadows[1].color, red);
    assert!(style.additional_box_shadows[1].inset);
    assert_eq!(style.current_color.box_shadows, 0b101);

    let (style, diagnostics) = resolve_class(&resolver, &rules, "omitted");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.box_shadow.color, red, "an omitted color is currentColor");
    assert_eq!(style.additional_box_shadows[0].color, red);

    let (style, _) = resolve_class(&resolver, &rules, "reset");
    assert_eq!(style.box_shadow.color, Color::from_hex("#00ff00").unwrap());
    assert_eq!(style.current_color.box_shadows, 0);
}

#[test]
fn gradient_stops_follow_current_color() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.legacy { color: #ff0000; background-image: linear-gradient(currentColor, #000000); }
         .multi { color: #ff0000; background: linear-gradient(#000000, currentColor, #000000); }
         .angled { color: #ff0000; background-image: linear-gradient(90deg, currentColor 20%, transparent); }
         .radial { color: #ff0000; background-image: radial-gradient(circle, #000000, currentColor); }
         .cleared { color: #ff0000; background-image: linear-gradient(currentColor, #000000); background: #000000; }</style>",
    );
    let red = Color::from_hex("#ff0000").unwrap();
    let (style, diagnostics) = resolve_class(&resolver, &rules, "legacy");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(
        style.background_paint,
        BackgroundPaint::LinearGradient(crate::style::StyleLinearGradient { from: red, to: Color::BLACK })
    );
    let (style, _) = resolve_class(&resolver, &rules, "multi");
    assert_eq!(
        style.background_paint,
        BackgroundPaint::MultiStopLinearGradient(vec![Color::BLACK, red, Color::BLACK])
    );
    let (style, diagnostics) = resolve_class(&resolver, &rules, "angled");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let BackgroundPaint::Gradient(gradient) = &style.background_paint else {
        panic!("{:?}", style.background_paint);
    };
    assert_eq!(gradient.stops[0].color, red);
    assert_eq!(gradient.stops[0].position, 0.2);
    let (style, _) = resolve_class(&resolver, &rules, "radial");
    let BackgroundPaint::Gradient(gradient) = &style.background_paint else {
        panic!("{:?}", style.background_paint);
    };
    assert_eq!(gradient.stops[1].color, red);
    let (style, _) = resolve_class(&resolver, &rules, "cleared");
    assert_eq!(style.background_paint, BackgroundPaint::None);
    assert_eq!(style.current_color.gradient_stops, 0);
}

#[test]
fn current_color_shadows_and_stops_follow_inherited_color_changes() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let (mut root, rules) = current_color_tree(
        "<style>.parent { color: #ff0000; } .parent:hover { color: #0000ff; } \
         .child { box-shadow: 0 0 2px currentColor; background-image: linear-gradient(currentColor, #000000); }</style>",
        "child",
    );
    resolver.restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
    let red = Color::from_hex("#ff0000").unwrap();
    let child = &root.children[0].computed_style;
    assert_eq!(child.box_shadow.color, red);
    assert!(matches!(&child.background_paint, BackgroundPaint::LinearGradient(g) if g.from == red));

    hover_parent(&resolver, &mut root, &rules);
    let blue = Color::from_hex("#0000ff").unwrap();
    let child = &root.children[0].computed_style;
    assert_eq!(child.box_shadow.color, blue);
    assert!(matches!(&child.background_paint, BackgroundPaint::LinearGradient(g) if g.from == blue));
}

#[test]
fn theme_token_current_color_resolves_against_the_using_element() {
    let mut theme = mesh_core_theme::default_theme();
    theme.set_token(
        "color.ring",
        mesh_core_theme::TokenValue::String("currentColor".into()),
        mesh_core_theme::ThemeProvenance::BaseRecovery,
    );
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.red { color: #ff0000; border: 1px solid var(--color-ring); outline-color: var(--color-ring); \
         background-color: var(--color-ring); box-shadow: 0 0 2px var(--color-ring); }
         .blue { color: #0000ff; border-color: var(--color-ring); \
         background-image: linear-gradient(var(--color-ring), #000000); }</style>",
    );
    let red = Color::from_hex("#ff0000").unwrap();
    let blue = Color::from_hex("#0000ff").unwrap();
    let (style, diagnostics) = resolve_class(&resolver, &rules, "red");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.border_color.sides(), [red; 4]);
    assert_eq!(style.outline.color, red);
    assert_eq!(style.background_color, red);
    assert_eq!(style.box_shadow.color, red);
    let (style, diagnostics) = resolve_class(&resolver, &rules, "blue");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.border_color.sides(), [blue; 4]);
    assert!(matches!(&style.background_paint, BackgroundPaint::LinearGradient(g) if g.from == blue));
}

#[test]
fn inherited_custom_property_current_color_uses_the_child_color() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let (mut root, rules) = current_color_tree(
        "<style>.parent { --ring: currentColor; color: #ff0000; } \
         .child { color: #0000ff; border: 1px solid var(--ring); box-shadow: 0 0 1px var(--ring); }</style>",
        "child",
    );
    resolver.restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
    let blue = Color::from_hex("#0000ff").unwrap();
    let child = &root.children[0].computed_style;
    assert_eq!(child.border_color.sides(), [blue; 4]);
    assert_eq!(child.box_shadow.color, blue);
}

#[test]
fn color_current_color_and_inherit_take_the_parent_color() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    for value in ["currentColor", "inherit", "var(--self)"] {
        let (mut root, rules) = current_color_tree(
            &format!(
                "<style>.parent {{ color: #ff0000; }} .parent:hover {{ color: #0000ff; }} \
                 .child {{ --self: currentColor; color: #00ff00; border: 1px solid; }} \
                 .child {{ color: {value}; }}</style>"
            ),
            "child",
        );
        resolver.restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
        let red = Color::from_hex("#ff0000").unwrap();
        let child = &root.children[0].computed_style;
        assert_eq!(child.color, red, "{value}");
        assert_eq!(child.border_color.sides(), [red; 4], "{value}");

        hover_parent(&resolver, &mut root, &rules);
        let blue = Color::from_hex("#0000ff").unwrap();
        let child = &root.children[0].computed_style;
        assert_eq!(child.color, blue, "{value}");
        assert_eq!(child.border_color.sides(), [blue; 4], "{value}");
    }
}

#[test]
fn a_later_color_replaces_current_color_in_color() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let (mut root, rules) = current_color_tree(
        "<style>.parent { color: #ff0000; } .child { color: currentColor; } .child { color: #00ff00; }</style>",
        "child",
    );
    resolver.restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
    assert_eq!(root.children[0].computed_style.color, Color::from_hex("#00ff00").unwrap());
}

#[test]
fn background_size_and_repeat_parse_like_css() {
    use crate::style::{BackgroundLength, BackgroundRepeat, BackgroundRepeatMode, BackgroundSize};
    assert_eq!(BackgroundSize::from_css("cover"), Some(BackgroundSize::Cover));
    assert_eq!(BackgroundSize::from_css("contain"), Some(BackgroundSize::Contain));
    assert_eq!(BackgroundSize::from_css("auto"), Some(BackgroundSize::default()));
    assert_eq!(
        BackgroundSize::from_css("12px"),
        Some(BackgroundSize::Explicit {
            width: BackgroundLength::Px(12.0),
            height: BackgroundLength::Auto
        })
    );
    assert_eq!(
        BackgroundSize::from_css(" 50%  auto "),
        Some(BackgroundSize::Explicit {
            width: BackgroundLength::Percent(50.0),
            height: BackgroundLength::Auto
        })
    );
    for invalid in ["", "cover contain", "-4px", "1px 2px 3px", "big", "10em"] {
        assert_eq!(BackgroundSize::from_css(invalid), None, "{invalid}");
    }

    use BackgroundRepeatMode::*;
    let repeat = |x, y| Some(BackgroundRepeat { x, y });
    assert_eq!(BackgroundRepeat::from_css("repeat-x"), repeat(Repeat, NoRepeat));
    assert_eq!(BackgroundRepeat::from_css("repeat-y"), repeat(NoRepeat, Repeat));
    assert_eq!(BackgroundRepeat::from_css("space"), repeat(Space, Space));
    assert_eq!(BackgroundRepeat::from_css("round no-repeat"), repeat(Round, NoRepeat));
    assert_eq!(BackgroundRepeat::default(), BackgroundRepeat { x: Repeat, y: Repeat });
    for invalid in ["", "repeat-x repeat", "tile", "repeat repeat repeat"] {
        assert_eq!(BackgroundRepeat::from_css(invalid), None, "{invalid}");
    }
}

#[test]
fn background_size_and_repeat_resolve_scale_and_reset_with_the_shorthand() {
    use crate::style::{BackgroundLength, BackgroundRepeat, BackgroundRepeatMode, BackgroundSize};
    let mut theme = mesh_core_theme::default_theme();
    theme.set_ui_scale(2.0);
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.tiles { --tile: 8px 25%; background-image: linear-gradient(red, blue); \
         background-size: var(--tile); background-repeat: space round; }
         .kept { background-size: 4px; background-size: bogus; background-repeat: repeat-y; }
         .reset { background-size: 4px; background-repeat: no-repeat; background: linear-gradient(red, blue); }</style>",
    );
    let (style, diagnostics) = resolve_class(&resolver, &rules, "tiles");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(
        style.background_size,
        BackgroundSize::Explicit {
            width: BackgroundLength::Px(16.0),
            height: BackgroundLength::Percent(25.0)
        }
    );
    assert_eq!(
        style.background_repeat,
        BackgroundRepeat { x: BackgroundRepeatMode::Space, y: BackgroundRepeatMode::Round }
    );

    let (style, _) = resolve_class(&resolver, &rules, "kept");
    assert_eq!(
        style.background_size,
        BackgroundSize::Explicit {
            width: BackgroundLength::Px(8.0),
            height: BackgroundLength::Auto
        }
    );
    assert_eq!(style.background_repeat.x, BackgroundRepeatMode::NoRepeat);

    let (style, _) = resolve_class(&resolver, &rules, "reset");
    assert_eq!(style.background_size, BackgroundSize::default());
    assert_eq!(style.background_repeat, BackgroundRepeat::default());
}

#[test]
fn shell_scale_scales_absolute_lengths_and_keeps_percentages() {
    let mut theme = mesh_core_theme::default_theme();
    theme.set_ui_scale(1.5);
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.proof { width: 40px; height: 50%; font-size: 20px; padding: 8px; gap: 4px; }</style>",
    );
    let (style, diagnostics) = resolve_class(&resolver, &rules, "proof");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.width, crate::Dimension::Px(60.0));
    assert_eq!(style.height, crate::Dimension::Percent(50.0));
    assert_eq!(style.font_size, 30.0);
    assert_eq!(style.padding.left, 12.0);
    assert_eq!(style.gap, 6.0);
    let mut again = style.clone();
    again.rescale_lengths(1.5);
    assert_eq!(again, style);
    again.rescale_lengths(1.0);
    assert_eq!(again.width, crate::Dimension::Px(40.0));
}

#[test]
fn shell_scale_preserves_inheritance_and_uses_design_units_for_queries() {
    let mut theme = mesh_core_theme::default_theme();
    theme.set_ui_scale(1.5);
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(r#"<style>
        .parent { font-size: 20px; width: 100px; }
        @container (max-width: 700px) { .parent { width: 80px; } }
    </style>"#);
    let mut root = crate::WidgetNode::new("box");
    root.attributes.insert(crate::Prop::Class, "parent".into());
    root.children.push(crate::WidgetNode::new("text"));
    resolver.restyle_subtree_cached(&mut root, &rules, StyleContext { container_width: 900.0, container_height: 600.0 }, &mut None);
    assert_eq!(root.computed_style.width, crate::Dimension::Px(120.0));
    assert_eq!(root.computed_style.font_size, 30.0);
    assert_eq!(root.children[0].computed_style.font_size, 30.0);
}

#[test]
fn text_and_shell_scales_are_independent_and_compose() {
    let mut theme = mesh_core_theme::default_theme();
    theme.set_text_scale(1.5);
    let rules = parse_fixture_style("<style>.parent { width: 100px; font-size: 20px; }</style>");
    let mut root = crate::WidgetNode::new("box");
    root.attributes.insert(crate::Prop::Class, "parent".into());
    root.children.push(crate::WidgetNode::new("text"));
    StyleResolver::new(&theme).restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
    assert_eq!(root.computed_style.width, crate::Dimension::Px(100.0));
    assert_eq!(root.computed_style.font_size, 30.0);
    assert_eq!(root.children[0].computed_style.font_size, 30.0);
    theme.set_ui_scale(2.0);
    StyleResolver::new(&theme).restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
    assert_eq!(root.computed_style.width, crate::Dimension::Px(200.0));
    assert_eq!(root.computed_style.font_size, 60.0);
    assert_eq!(root.children[0].computed_style.font_size, 60.0);
}

#[test]
fn pointer_events_and_cursor_resolve_and_leave_unset_values_inherited() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        r#"
<style>
.overlay { pointer-events: none; cursor: move; }
.grip { pointer-events: auto; cursor: nwse-resize; }
.typo { pointer-events: maybe; cursor: hand; }
</style>
"#,
    );
    let (overlay, diagnostics) = resolve_class(&resolver, &rules, "overlay");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(overlay.pointer_events, Some(PointerEvents::None));
    assert_eq!(overlay.cursor, Some(Cursor::Move));
    let (grip, _) = resolve_class(&resolver, &rules, "grip");
    assert_eq!(grip.pointer_events, Some(PointerEvents::Auto));
    assert_eq!(grip.cursor.map(Cursor::css_name), Some("nwse-resize"));
    let (typo, _) = resolve_class(&resolver, &rules, "typo");
    assert_eq!((typo.pointer_events, typo.cursor), (None, None));
    assert!(supported_css_properties().contains(&"pointer-events"));
    assert!(supported_css_properties().contains(&"cursor"));
}

#[test]
fn color_prop_holding_a_var_reference_resolves_through_the_theme() {
    use mesh_core_component::style::prop_variable_key;
    let theme = mesh_core_theme::default_theme();
    let primary = Color::from_css(&theme.token("color.primary").unwrap().to_string()).unwrap();
    for property in ["background", "background-color", "color"] {
        let resolver = StyleResolver::new(&theme).with_props(std::collections::HashMap::from_iter([(
            prop_variable_key("tint"),
            StyleValue::Literal("var(--color-primary)".to_string()),
        )]));
        let rules = parse_fixture_style(&format!(
            r#"
<props>
{{ tint = {{ type = "color", default = "var(--color-primary)" }}, }}
</props>
<style>
.glyph {{ {property}: prop(tint); }}
.wrapped {{ {property}: var(--unset-override, prop(tint)); }}
</style>
"#
        ));
        for class in ["glyph", "wrapped"] {
            let (style, diagnostics) = resolve_class(&resolver, &rules, class);
            let color = if property == "color" {
                style.color
            } else {
                style.background_color
            };
            assert_eq!(color, primary, "{property} on .{class}: {diagnostics:?}");
        }
    }
}

fn text_shadow(offset_x: f32, offset_y: f32, blur_radius: f32, color: Color) -> TextShadow {
    TextShadow {
        offset_x,
        offset_y,
        blur_radius,
        color,
        follows_color: false,
    }
}

#[test]
fn text_shadow_parses_layers_colors_and_rejects_malformed_lists() {
    let red = Color::from_hex("#ff0000").unwrap();
    assert_eq!(
        super::super::parse::parse_text_shadows("1px 2px 3px #ff0000, rgba(0, 0, 255, 0.5) -1 0"),
        vec![
            text_shadow(1.0, 2.0, 3.0, red),
            text_shadow(-1.0, 0.0, 0.0, Color::from_css("rgba(0, 0, 255, 0.5)").unwrap()),
        ]
    );
    let [current] = super::super::parse::parse_text_shadows("0 1px")[..] else {
        panic!("one shadow");
    };
    assert!(current.follows_color);
    assert!(super::super::parse::parse_text_shadows("0 1px currentColor")[0].follows_color);
    assert!(super::super::parse::parse_text_shadows("none").is_empty());
    for malformed in [
        "1px",
        "1px 2px 3px 4px red",
        "1px red 2px",
        "1px 2px red 3px",
        "1px 2px -3px red",
        "1px 2px red blue",
        "1px 2px red,",
        "1px 2px red, 1px",
        "1px 2px nope",
    ] {
        assert!(super::super::parse::parse_text_shadows(malformed).is_empty(), "{malformed}");
    }
}

#[test]
fn text_shadow_resolves_variables_tokens_and_current_color() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.local { --glow: #00ff00; text-shadow: 0 0 4px var(--glow), 1px 1px currentColor; color: #ff0000; }
         .token { text-shadow: 2px 2px var(--color-primary); }
         .cleared { text-shadow: 1px 1px red; text-shadow: none; }
         .primary { color: var(--color-primary); }</style>",
    );
    let (style, diagnostics) = resolve_class(&resolver, &rules, "local");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let green = Color::from_hex("#00ff00").unwrap();
    let red = Color::from_hex("#ff0000").unwrap();
    assert_eq!(style.text_shadows[0], text_shadow(0.0, 0.0, 4.0, green));
    assert_eq!(style.text_shadows[1].color, red);
    assert!(style.text_shadows[1].follows_color);

    let (token, diagnostics) = resolve_class(&resolver, &rules, "token");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let (primary, _) = resolve_class(&resolver, &rules, "primary");
    assert_eq!(token.text_shadows[0].color, primary.color);
    assert!(token.text_shadows[0].color.a > 0);

    let (cleared, _) = resolve_class(&resolver, &rules, "cleared");
    assert!(cleared.text_shadows.is_empty());
}

#[test]
fn text_shadow_inherits_and_inherited_current_color_follows_the_child() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.parent { color: #ff0000; text-shadow: 1px 2px 3px; } \
         .parent:hover { text-shadow: 4px 4px #000000; } \
         .child { color: #0000ff; } .plain { text-shadow: none; }</style>",
    );
    let mut root = crate::tree::WidgetNode::new("row");
    root.id = 1;
    root.attributes.insert(crate::Prop::Class, "parent".into());
    let mut child = crate::tree::WidgetNode::new("text");
    child.id = 2;
    child.attributes.insert(crate::Prop::Class, "child".into());
    let mut plain = crate::tree::WidgetNode::new("text");
    plain.id = 3;
    plain.attributes.insert(crate::Prop::Class, "plain".into());
    root.children.push(child);
    root.children.push(plain);

    resolver.restyle_subtree_cached(&mut root, &rules, StyleContext::default(), &mut None);
    let blue = Color::from_hex("#0000ff").unwrap();
    let red = Color::from_hex("#ff0000").unwrap();
    assert_eq!(root.computed_style.text_shadows[0].color, red);
    let inherited = &root.children[0].computed_style;
    assert_eq!(inherited.text_shadows.len(), 1);
    assert_eq!((inherited.text_shadows[0].offset_x, inherited.text_shadows[0].offset_y), (1.0, 2.0));
    assert_eq!(inherited.text_shadows[0].color, blue);
    assert!(inherited.inherited_properties.text_shadow);
    assert!(root.children[1].computed_style.text_shadows.is_empty());
    assert!(root.children[1].computed_style.explicit_properties.text_shadow);

    root.state.set(NodeState::HOVERED, true);
    resolver.restyle_subtree_for_ids(
        &mut root,
        &rules,
        StyleContext::default(),
        &std::collections::HashSet::from([1]),
    );
    assert_eq!(
        root.children[0].computed_style.text_shadows[..],
        [text_shadow(4.0, 4.0, 0.0, Color::BLACK)]
    );
    assert!(root.children[1].computed_style.text_shadows.is_empty());
}

#[test]
fn text_shadow_is_paint_only_scaled_and_transitionable() {
    let mut theme = mesh_core_theme::default_theme();
    theme.set_ui_scale(2.0);
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style("<style>.proof { text-shadow: 1px 2px 3px #000000; }</style>");
    let (style, _) = resolve_class(&resolver, &rules, "proof");
    assert_eq!(style.text_shadows[..], [text_shadow(2.0, 4.0, 6.0, Color::BLACK)]);
    let mut unshadowed = style.clone();
    unshadowed.text_shadows = TextShadow::empty_list();
    assert!(unshadowed.same_layout_inputs(&style));

    let properties = TransitionProperties::of_property("text-shadow");
    assert!(properties.animates_text_shadow());
    assert_eq!(properties.animation_bucket(), AnimationPropertyBucket::PaintOnly);
    assert!(supported_css_properties().contains(&"text-shadow"));
}

#[test]
fn line_clamp_and_its_webkit_alias_resolve_to_a_line_limit() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    for (css, clamp, limit) in [
        ("line-clamp: 2", Some(2), Some(2)),
        ("-webkit-line-clamp: 3", Some(3), Some(3)),
        ("--lines: 2; line-clamp: var(--lines)", Some(2), Some(2)),
        ("line-clamp: none", None, None),
        ("line-clamp: 0", None, None),
        ("text-overflow: ellipsis", None, Some(1)),
        ("text-overflow: ellipsis; line-clamp: 2", Some(2), Some(2)),
    ] {
        let rules = parse_fixture_style(&format!("<style>.proof {{ {css}; }}</style>"));
        let (style, diagnostics) = resolve_class(&resolver, &rules, "proof");
        assert!(diagnostics.is_empty(), "{css}: {diagnostics:?}");
        assert_eq!(style.line_clamp, clamp, "{css}");
        assert_eq!(style.text_line_limit(), limit, "{css}");
    }
}

#[test]
fn mask_image_parses_linear_gradients_with_length_and_calc_stops() {
    let mask = parse_mask_image(
        "linear-gradient(to bottom, transparent, black 24px, black calc(100% - 24px), transparent)",
    )
    .expect("valid")
    .expect("not none");
    assert_eq!(mask.geometry, GradientGeometry::Linear { angle_degrees: 180.0 });
    let positions = mask
        .stops
        .iter()
        .map(|stop| stop.position.map(|p| (p.fraction, p.px)))
        .collect::<Vec<_>>();
    assert_eq!(
        positions,
        [None, Some((0.0, 24.0)), Some((1.0, -24.0)), None]
    );
    let resolved = mask.resolved_stops(240.0);
    assert_eq!(
        resolved,
        [(0.0, 0.0), (1.0, 0.1), (1.0, 0.9), (0.0, 1.0)],
        "lengths resolve against the gradient line; unpinned ends take 0 and 1"
    );
    // A box shorter than both fades clamps the later stop up to the earlier.
    assert_eq!(mask.resolved_stops(40.0)[2], (1.0, 0.6));

    let mask = parse_mask_image("linear-gradient(90deg, #000 calc(10px + 50%), #0000)")
        .unwrap()
        .unwrap();
    assert_eq!(mask.geometry, GradientGeometry::Linear { angle_degrees: 90.0 });
    assert_eq!(mask.resolved_stops(100.0), [(1.0, 0.6), (0.0, 1.0)]);

    // The stylesheet lowering writes adjacent equal stops as one color with
    // two positions.
    let lowered = parse_mask_image("linear-gradient(#0000, #000 24px calc(100% - 24px), #0000)")
        .unwrap()
        .unwrap();
    assert_eq!(lowered.resolved_stops(240.0), resolved);

    let radial = parse_mask_image(
        "radial-gradient(circle closest-side at 25% 60%, black 2px, transparent 80%)",
    ).unwrap().unwrap();
    assert_eq!(radial.geometry, GradientGeometry::Radial {
        shape: RadialShape::Circle,
        extent: RadialExtent::ClosestSide,
        center: (0.25, 0.6),
    });
    assert_eq!(radial.resolved_stops(20.0), [(1.0, 0.1), (0.0, 0.8)]);
    assert_eq!(parse_mask_image("none"), Some(None));
    for invalid in [
        "url(mask.png)",
        "radial-gradient(circle at NaN% 50%, black, transparent)",
        "linear-gradient(black)",
        "linear-gradient(black 2em, transparent)",
        "linear-gradient(black calc(100% * 2), transparent)",
    ] {
        assert_eq!(parse_mask_image(invalid), None, "{invalid}");
    }
}

#[test]
fn mask_image_and_scroll_fade_resolve_paint_only_and_scale_their_lengths() {
    let mut theme = mesh_core_theme::default_theme();
    theme.set_ui_scale(2.0);
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.proof { mask-image: linear-gradient(to bottom, transparent, black 24px, black calc(100% - 24px), transparent); scroll-fade: 16px; }
        .bad { mask-image: url(mask.png); }</style>",
    );
    let (style, diagnostics) = resolve_class(&resolver, &rules, "proof");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let mask = style.mask_image.as_deref().expect("mask resolves");
    assert_eq!(mask.stops[1].position.unwrap().px, 48.0);
    assert_eq!(mask.stops[2].position.unwrap().px, -48.0);
    assert_eq!(style.scroll_fade, 32.0);
    let mut unmasked = style.clone();
    unmasked.mask_image = None;
    unmasked.scroll_fade = 0.0;
    assert!(unmasked.same_layout_inputs(&style));
    let mut again = style.clone();
    again.rescale_lengths(1.0);
    assert_eq!(again.mask_image.as_deref().unwrap().stops[1].position.unwrap().px, 24.0);
    assert_eq!(again.scroll_fade, 16.0);
    for property in ["mask-image", "scroll-fade"] {
        assert!(supported_css_properties().contains(&property));
        assert_eq!(style_profile_status(property), Some(StyleProfileStatus::Implemented));
    }

    let (style, diagnostics) = resolve_class(&resolver, &rules, "bad");
    assert!(style.mask_image.is_none());
    assert!(
        diagnostics
            .iter()
            .any(|d| d.property == "mask-image" && d.message.contains("unsupported mask-image")),
        "{diagnostics:?}"
    );
}

#[test]
fn color_interpolation_method_resolves_and_reports_unknown_values() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.proof { --mix: in oklch longer hue; color-interpolation-method: var(--mix); }
        .bad { color-interpolation-method: in oklab; color-interpolation-method: oklch; }</style>",
    );
    let (style, diagnostics) = resolve_class(&resolver, &rules, "proof");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(
        style.color_interpolation,
        ColorInterpolation::Oklch(HueInterpolation::Longer)
    );
    assert!(ComputedStyle { color_interpolation: ColorInterpolation::Auto, ..style.clone() }
        .same_layout_inputs(&style));

    let (style, diagnostics) = resolve_class(&resolver, &rules, "bad");
    assert_eq!(style.color_interpolation, ColorInterpolation::Oklab);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert!(diagnostics[0].message.contains("unsupported color-interpolation-method 'oklch'"));
}

#[test]
fn gradient_interpolation_methods_lower_to_srgb_stops() {
    let gradient = |value: &str| match parse_background_image(value) {
        BackgroundPaint::Gradient(gradient) => gradient,
        other => panic!("{value} lowered to {other:?}"),
    };
    let expected = gradient("linear-gradient(in oklch longer hue to right, red, blue 60%)");
    assert_eq!(expected.geometry, GradientGeometry::Linear { angle_degrees: 90.0 });
    assert!(expected.stops.len() > 16);
    assert_eq!(expected.stops.last().unwrap().color, Color::from_css("blue").unwrap());
    assert_eq!(
        gradient("linear-gradient(to right in oklch longer hue, red, blue 60%)"),
        expected
    );
    let radial = gradient("radial-gradient(circle at top in oklab, red, blue)");
    assert_eq!(radial.interpolation.unwrap().method, ColorInterpolation::Oklab);
    assert_eq!(
        gradient("linear-gradient(in oklab, red, blue)").geometry,
        GradientGeometry::Linear { angle_degrees: 180.0 }
    );
    for invalid in [
        "linear-gradient(in hsl, red, blue)",
        "linear-gradient(in oklch longer, red, blue)",
        "linear-gradient(to right in oklab to left, red, blue)",
        "linear-gradient(in oklab, red)",
    ] {
        assert_eq!(parse_background_image(invalid), BackgroundPaint::None, "{invalid}");
    }
}

#[test]
fn a_perceptual_gradient_follows_current_color() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = parse_fixture_style(
        "<style>.proof { color: #ff0000; background-image: linear-gradient(in oklch, currentColor, blue); }</style>",
    );
    let (mut style, diagnostics) = resolve_class(&resolver, &rules, "proof");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let image = |css: &str| match parse_background_image(css) {
        BackgroundPaint::Gradient(gradient) => gradient.stops,
        other => panic!("{other:?}"),
    };
    let stops = |style: &ComputedStyle| match &style.background_paint {
        BackgroundPaint::Gradient(gradient) => gradient.stops.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(stops(&style), image("linear-gradient(in oklch, #ff0000, blue)"));
    style.color = Color::from_css("#00ff00").unwrap();
    style.resolve_current_color();
    assert_eq!(stops(&style), image("linear-gradient(in oklch, #00ff00, blue)"));
}
